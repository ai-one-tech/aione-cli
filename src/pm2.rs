use std::path::PathBuf;
use std::process::Stdio;

use anyhow::{anyhow, Context};
use async_stream::stream;
use axum::response::sse::Event;
use futures_util::Stream;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

use crate::shell;

const PM2_STDOUT_BEGIN: &str = "__AIONE_PM2_STDOUT_BEGIN__";
const PM2_STDOUT_END: &str = "__AIONE_PM2_STDOUT_END__";

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Pm2Process {
    pub id: i64,
    pub name: String,
    pub namespace: String,
    pub status: String,
    pub cpu: f64,
    pub memory: u64,
    pub restarts: u64,
    pub uptime: Option<i64>,
    pub cwd: Option<String>,
    pub script: Option<String>,
    pub interpreter: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Pm2StartRequest {
    pub name: String,
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    pub command: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Pm2CommandResponse {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Pm2LogEvent {
    pub stream: String,
    pub data: String,
}

pub async fn list_processes() -> anyhow::Result<Vec<Pm2Process>> {
    let args = vec!["jlist".to_string()];
    let output = pm2_command(&args)
        .output()
        .await
        .context("running pm2 jlist")?;
    ensure_success("pm2 jlist", &output)?;
    parse_jlist(&clean_pm2_stdout(&String::from_utf8_lossy(&output.stdout)))
}

pub async fn start_process(req: Pm2StartRequest) -> anyhow::Result<Pm2CommandResponse> {
    let args = build_start_args(&req)?;
    run_pm2(args).await
}

pub async fn process_action(
    id: i64,
    action: Pm2ProcessAction,
) -> anyhow::Result<Pm2CommandResponse> {
    run_pm2(vec![action.as_arg().to_string(), id.to_string()]).await
}

pub async fn flush_logs() -> anyhow::Result<Pm2CommandResponse> {
    run_pm2(vec!["flush".to_string()]).await
}

pub async fn flush_process_logs(id: i64) -> anyhow::Result<Pm2CommandResponse> {
    run_pm2(vec!["flush".to_string(), id.to_string()]).await
}

pub async fn save() -> anyhow::Result<Pm2CommandResponse> {
    run_pm2(vec!["save".to_string()]).await
}

pub async fn log_stream(id: i64) -> anyhow::Result<impl Stream<Item = Result<Event, axum::Error>>> {
    let args = vec![
        "logs".to_string(),
        id.to_string(),
        "--raw".to_string(),
        "--lines".to_string(),
        "200".to_string(),
    ];
    let mut child = pm2_command(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("starting pm2 logs")?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("pm2 logs stdout unavailable"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| anyhow!("pm2 logs stderr unavailable"))?;
    let (tx, mut rx) = mpsc::channel::<Pm2LogEvent>(512);
    spawn_log_reader(tx.clone(), "stdout", stdout);
    spawn_log_reader(tx, "stderr", stderr);

    Ok(stream! {
        let mut child = child;
        loop {
            tokio::select! {
                event = rx.recv() => {
                    match event {
                        Some(event) => {
                            let sse_event = Event::default()
                                .json_data(event)
                                .unwrap_or_else(|_| Event::default().data("{}"));
                            yield Ok::<_, axum::Error>(sse_event);
                        }
                        None => break,
                    }
                }
                status = child.wait() => {
                    if let Ok(status) = status {
                        let event = Pm2LogEvent {
                            stream: "status".to_string(),
                            data: format!("pm2 logs exited with {}", status.code().unwrap_or(-1)),
                        };
                        let sse_event = Event::default()
                            .json_data(event)
                            .unwrap_or_else(|_| Event::default().data("{}"));
                        yield Ok::<_, axum::Error>(sse_event);
                    }
                    break;
                }
            }
        }
    })
}

#[derive(Debug, Clone, Copy)]
pub enum Pm2ProcessAction {
    Start,
    Stop,
    Restart,
    Reload,
    Delete,
}

impl Pm2ProcessAction {
    fn as_arg(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
            Self::Reload => "reload",
            Self::Delete => "delete",
        }
    }
}

fn spawn_log_reader<R>(tx: mpsc::Sender<Pm2LogEvent>, stream_name: &'static str, reader: R)
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if stream_name == "stderr" && shell::filter_interactive_shell_stderr(&line).is_none() {
                continue;
            }
            if tx
                .send(Pm2LogEvent {
                    stream: stream_name.to_string(),
                    data: line,
                })
                .await
                .is_err()
            {
                break;
            }
        }
    });
}

async fn run_pm2(args: Vec<String>) -> anyhow::Result<Pm2CommandResponse> {
    let output = pm2_command(&args)
        .output()
        .await
        .with_context(|| format!("running pm2 {}", args.join(" ")))?;
    ensure_success(&format!("pm2 {}", args.join(" ")), &output)?;
    Ok(Pm2CommandResponse {
        ok: true,
        stdout: clean_pm2_stdout(&String::from_utf8_lossy(&output.stdout)),
        stderr: clean_pm2_stderr(&String::from_utf8_lossy(&output.stderr)),
    })
}

fn pm2_command(args: &[String]) -> Command {
    shell::command(&pm2_shell_script(args))
}

fn pm2_shell_script(args: &[String]) -> String {
    let command_line = shell::shell_command_line("pm2", args);
    format!(
        "printf '%s\\n' {}\n{}\naione_pm2_exit_code=$?\nprintf '\\n%s\\n' {}\nexit $aione_pm2_exit_code",
        shell::shell_quote(PM2_STDOUT_BEGIN),
        command_line,
        shell::shell_quote(PM2_STDOUT_END)
    )
}

fn clean_pm2_stdout(stdout: &str) -> String {
    let Some((_, after_begin)) = stdout.split_once(PM2_STDOUT_BEGIN) else {
        return stdout.to_string();
    };
    let after_begin = after_begin.strip_prefix('\n').unwrap_or(after_begin);
    let Some((pm2_stdout, _)) = after_begin.split_once(PM2_STDOUT_END) else {
        return after_begin.to_string();
    };
    pm2_stdout.to_string()
}

fn clean_pm2_stderr(stderr: &str) -> String {
    stderr
        .lines()
        .filter_map(shell::filter_interactive_shell_stderr)
        .collect::<Vec<_>>()
        .join("\n")
}

fn ensure_success(command: &str, output: &std::process::Output) -> anyhow::Result<()> {
    if output.status.success() {
        return Ok(());
    }
    let stderr = clean_pm2_stderr(&String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8_lossy(&output.stdout);
    Err(anyhow!(
        "{command} failed: {}",
        if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        }
    ))
}

fn build_start_args(req: &Pm2StartRequest) -> anyhow::Result<Vec<String>> {
    let name = req.name.trim();
    if name.is_empty() {
        return Err(anyhow!("PM2 task name is required"));
    }
    let command = req.command.trim();
    if command.is_empty() {
        return Err(anyhow!("shell command is required"));
    }

    let mut args = vec![
        "start".to_string(),
        shell::script_shell_program().to_string_lossy().into_owned(),
        "--name".to_string(),
        name.to_string(),
    ];
    if let Some(namespace) = req
        .namespace
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        args.push("--namespace".to_string());
        args.push(namespace.to_string());
    }
    if let Some(cwd) = &req.cwd {
        args.push("--cwd".to_string());
        args.push(cwd.display().to_string());
    }
    args.push("--".to_string());
    args.extend(shell::script_args(command));
    Ok(args)
}

fn parse_jlist(stdout: &str) -> anyhow::Result<Vec<Pm2Process>> {
    let items: Vec<Value> = serde_json::from_str(stdout).context("parsing pm2 jlist json")?;
    Ok(items.iter().map(parse_process).collect())
}

fn parse_process(value: &Value) -> Pm2Process {
    let env = value.get("pm2_env").unwrap_or(&Value::Null);
    let monit = value.get("monit").unwrap_or(&Value::Null);
    Pm2Process {
        id: value.get("pm_id").and_then(Value::as_i64).unwrap_or(-1),
        name: value
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string(),
        status: env
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string(),
        namespace: env
            .get("namespace")
            .or_else(|| value.get("namespace"))
            .and_then(Value::as_str)
            .filter(|namespace| !namespace.trim().is_empty())
            .unwrap_or("default")
            .to_string(),
        cpu: monit.get("cpu").and_then(Value::as_f64).unwrap_or(0.0),
        memory: monit.get("memory").and_then(Value::as_u64).unwrap_or(0),
        restarts: env.get("restart_time").and_then(Value::as_u64).unwrap_or(0),
        uptime: env.get("pm_uptime").and_then(Value::as_i64),
        cwd: env
            .get("pm_cwd")
            .and_then(Value::as_str)
            .map(str::to_string),
        script: env
            .get("pm_exec_path")
            .and_then(Value::as_str)
            .map(str::to_string),
        interpreter: env
            .get("exec_interpreter")
            .and_then(Value::as_str)
            .map(str::to_string),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn parses_pm2_jlist_json() {
        let parsed = parse_jlist(
            r#"[
              {
                "pm_id": 3,
                "name": "api",
                "monit": { "cpu": 1.5, "memory": 1048576 },
                "pm2_env": {
                  "status": "online",
                  "namespace": "backend",
                  "restart_time": 2,
                  "pm_uptime": 1710000000000,
                  "pm_cwd": "/srv/app",
                  "pm_exec_path": "/bin/sh",
                  "exec_interpreter": "none"
                }
              }
            ]"#,
        )
        .unwrap();

        assert_eq!(
            parsed[0],
            Pm2Process {
                id: 3,
                name: "api".into(),
                namespace: "backend".into(),
                status: "online".into(),
                cpu: 1.5,
                memory: 1048576,
                restarts: 2,
                uptime: Some(1710000000000),
                cwd: Some("/srv/app".into()),
                script: Some("/bin/sh".into()),
                interpreter: Some("none".into()),
            }
        );
    }

    #[test]
    fn builds_start_args_with_shell_startup_prelude() {
        let args = build_start_args(&Pm2StartRequest {
            name: "web api".into(),
            namespace: Some("frontend".into()),
            cwd: Some(PathBuf::from("/srv/web")),
            command: "npm run dev -- --port 3000".into(),
        })
        .unwrap();

        assert_eq!(
            &args[..9],
            vec![
                "start".to_string(),
                shell::script_shell_program().to_string_lossy().into_owned(),
                "--name".to_string(),
                "web api".to_string(),
                "--namespace".to_string(),
                "frontend".to_string(),
                "--cwd".to_string(),
                "/srv/web".to_string(),
                "--".to_string(),
            ]
        );
        assert!(args[9..].contains(&"-i".to_string()));
        assert!(args[9..].contains(&"-c".to_string()));
        let script = args.last().unwrap();
        assert_eq!(script, "npm run dev -- --port 3000");
    }

    #[test]
    fn builds_quoted_pm2_shell_command() {
        let args = vec![
            "start".to_string(),
            "sh".to_string(),
            "--name".to_string(),
            "web api".to_string(),
            "--".to_string(),
            "-lc".to_string(),
            "npm run dev -- --port 3000".to_string(),
        ];

        assert_eq!(
            shell::shell_command_line("pm2", &args),
            "pm2 start sh --name 'web api' -- -lc 'npm run dev -- --port 3000'"
        );
    }

    #[test]
    fn extracts_pm2_stdout_from_login_shell_noise() {
        let stdout = "-> load ~/.zprofile\n__AIONE_PM2_STDOUT_BEGIN__\n[{\"pm_id\":1,\"pm2_env\":{\"status\":\"online\"}}]\n__AIONE_PM2_STDOUT_END__\n";

        assert_eq!(
            clean_pm2_stdout(stdout),
            "[{\"pm_id\":1,\"pm2_env\":{\"status\":\"online\"}}]\n"
        );
        assert_eq!(parse_jlist(&clean_pm2_stdout(stdout)).unwrap()[0].id, 1);
    }

    #[test]
    fn filters_interactive_shell_noise_from_pm2_stderr() {
        let stderr = "bash: cannot set terminal process group (-1): Inappropriate ioctl for device\nbash: no job control in this shell\nreal error\n";

        assert_eq!(clean_pm2_stderr(stderr), "real error");
    }

    #[test]
    fn pm2_shell_script_avoids_zsh_readonly_status_variable() {
        let script = pm2_shell_script(&["jlist".to_string()]);

        assert!(!script.contains("status=$?"));
        assert!(!script.contains("exit $status"));
        assert!(script.contains("aione_pm2_exit_code=$?"));
        assert!(script.contains("exit $aione_pm2_exit_code"));
    }

    #[test]
    fn validates_start_request() {
        let err = build_start_args(&Pm2StartRequest {
            name: " ".into(),
            namespace: None,
            cwd: None,
            command: "npm start".into(),
        })
        .unwrap_err();
        assert!(err.to_string().contains("name is required"));

        let err = build_start_args(&Pm2StartRequest {
            name: "api".into(),
            namespace: None,
            cwd: None,
            command: " ".into(),
        })
        .unwrap_err();
        assert!(err.to_string().contains("shell command is required"));
    }

    #[tokio::test]
    async fn log_stream_reads_process_output() {
        let mut rx = log_receiver_for_test("sh", &["-c", "printf 'hello\\n'"])
            .await
            .unwrap();
        let event = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap();

        assert_eq!(event.stream, "stdout");
        assert_eq!(event.data, "hello");
    }

    async fn log_receiver_for_test(
        program: &str,
        args: &[&str],
    ) -> anyhow::Result<mpsc::Receiver<Pm2LogEvent>> {
        let mut child = Command::new(program)
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("starting test log command")?;
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let (tx, rx) = mpsc::channel::<Pm2LogEvent>(16);
        spawn_log_reader(tx.clone(), "stdout", stdout);
        spawn_log_reader(tx, "stderr", stderr);
        tokio::spawn(async move {
            let _ = child.wait().await;
        });
        Ok(rx)
    }
}
