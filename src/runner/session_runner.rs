//! 会话式进程执行内核：长驻 CLI 进程 + 双向流，按「轮」驱动。
//!
//! 与 [`super::process_runner`]（一次性执行）并列：这里的进程在一轮结束后**保持存活**，
//! 可以继续 [`Session::run_turn`] 开启下一轮，也可以在轮进行中 [`Session::steer`] 追加输入。
//! 协议细节（写什么、怎么解析）全部交给 [`SessionCodec`]，本模块只管进程与超时。

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot, Mutex};

use super::adapter::{AgentEvent, SessionCodec, TurnEnd};
use super::process_runner::{terminate_tree, CancelToken, SpawnError, TOTAL_TIMEOUT_MULTIPLIER};

/// 请求中断后等待本轮自行结束的宽限，超时则杀掉整个进程。
pub const INTERRUPT_GRACE: Duration = Duration::from_secs(15);
const IDLE_CHECK_INTERVAL: Duration = Duration::from_secs(1);

pub type EventSink = Arc<dyn Fn(AgentEvent) + Send + Sync>;

#[derive(Debug, Clone)]
pub struct SessionSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
}

/// 一轮的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnOutcome {
    /// 轮正常结束（完成 / 被打断 / 失败，由 codec 判定）。
    Ended(TurnEnd),
    /// 用户取消：已中断本轮（会话仍存活）或宽限后杀掉了进程。
    Cancelled {
        session_alive: bool,
    },
    IdleTimeout,
    TotalTimeout,
    /// 进程在轮进行中退出。
    ProcessExited(String),
}

struct Inner {
    codec: Box<dyn SessionCodec>,
    sink: Option<EventSink>,
    turn_tx: Option<oneshot::Sender<TurnEnd>>,
    session_id: Option<String>,
    alive: bool,
    exit_detail: String,
}

pub struct Session {
    inner: Arc<StdMutex<Inner>>,
    stdin_tx: mpsc::UnboundedSender<String>,
    child: Arc<Mutex<Child>>,
    pid: Option<u32>,
    last_output_ms: Arc<AtomicU64>,
    killed: AtomicBool,
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|v| v.as_millis() as u64)
        .unwrap_or(0)
}

impl Session {
    /// 启动 CLI 进程并发送握手行。
    pub fn spawn(
        spec: SessionSpec,
        mut codec: Box<dyn SessionCodec>,
    ) -> Result<Arc<Self>, SpawnError> {
        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .envs(spec.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(dir) = &spec.cwd {
            command.current_dir(dir);
        }
        #[cfg(unix)]
        {
            command.process_group(0);
        }
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn().map_err(|error| {
            SpawnError(format!(
                "启动 CLI 会话进程失败：{}，工作目录：{}，错误：{error}",
                spec.program.display(),
                spec.cwd
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "（默认）".to_string())
            ))
        })?;
        let pid = child.id();
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let (stdin_tx, mut stdin_rx) = mpsc::unbounded_channel::<String>();
        let opening = codec.open();
        let inner = Arc::new(StdMutex::new(Inner {
            codec,
            sink: None,
            turn_tx: None,
            session_id: None,
            alive: true,
            exit_detail: String::new(),
        }));
        let last_output_ms = Arc::new(AtomicU64::new(now_millis()));
        let child = Arc::new(Mutex::new(child));

        if let Some(mut stdin) = stdin {
            tokio::spawn(async move {
                while let Some(line) = stdin_rx.recv().await {
                    if stdin.write_all(line.as_bytes()).await.is_err()
                        || stdin.write_all(b"\n").await.is_err()
                        || stdin.flush().await.is_err()
                    {
                        break;
                    }
                }
            });
        }
        for line in opening {
            let _ = stdin_tx.send(line);
        }

        if let Some(stdout) = stdout {
            let inner = inner.clone();
            let stdin_tx = stdin_tx.clone();
            let last = last_output_ms.clone();
            let child = child.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    last.store(now_millis(), Ordering::Relaxed);
                    if line.trim().is_empty() {
                        continue;
                    }
                    dispatch_line(&inner, &stdin_tx, &line);
                }
                // stdout 关闭：进程已退出（或即将退出）。
                let detail = match child.lock().await.wait().await {
                    Ok(status) => format!("退出码：{status}"),
                    Err(error) => format!("等待进程退出失败：{error}"),
                };
                let (sink, tx) = {
                    let mut guard = inner.lock().unwrap_or_else(|p| p.into_inner());
                    guard.alive = false;
                    guard.exit_detail = detail.clone();
                    (guard.sink.clone(), guard.turn_tx.take())
                };
                if let Some(tx) = tx {
                    if let Some(sink) = sink {
                        sink(AgentEvent::Error(format!("CLI 会话进程已退出（{detail}）")));
                    }
                    // 发送失败说明接收端已放弃等待，无需处理。
                    let _ = tx.send(TurnEnd::Failed(format!("进程已退出（{detail}）")));
                }
            });
        }
        if let Some(stderr) = stderr {
            let inner = inner.clone();
            let last = last_output_ms.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    last.store(now_millis(), Ordering::Relaxed);
                    let sink = inner.lock().unwrap_or_else(|p| p.into_inner()).sink.clone();
                    if let Some(sink) = sink {
                        if !line.trim().is_empty() {
                            sink(AgentEvent::Raw(line));
                        }
                    }
                }
            });
        }

        Ok(Arc::new(Self {
            inner,
            stdin_tx,
            child,
            pid,
            last_output_ms,
            killed: AtomicBool::new(false),
        }))
    }

    pub fn is_alive(&self) -> bool {
        !self.killed.load(Ordering::SeqCst)
            && self.inner.lock().unwrap_or_else(|p| p.into_inner()).alive
    }

    pub fn session_id(&self) -> Option<String> {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .session_id
            .clone()
    }

    /// 本轮是否正在进行（可追加输入）。
    pub fn turn_active(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .turn_tx
            .is_some()
    }

    /// 轮进行中追加输入；没有进行中的轮时返回 false（调用方应改走新一轮）。
    pub fn steer(&self, text: &str) -> bool {
        let writes = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if guard.turn_tx.is_none() || !guard.alive {
                return false;
            }
            guard.codec.send_input(text)
        };
        for line in writes {
            let _ = self.stdin_tx.send(line);
        }
        true
    }

    /// 终止整个进程树；会话不可再用。
    pub async fn close(&self) {
        if self.killed.swap(true, Ordering::SeqCst) {
            return;
        }
        terminate_tree(&self.child, self.pid).await;
    }

    /// 发送输入开启一轮并等待其结束；事件经 `sink` 流出。
    pub async fn run_turn(
        &self,
        text: &str,
        sink: EventSink,
        cancel: CancelToken,
        idle_timeout_seconds: u64,
    ) -> TurnOutcome {
        let (tx, mut rx) = oneshot::channel::<TurnEnd>();
        let writes = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if !guard.alive || self.killed.load(Ordering::SeqCst) {
                return TurnOutcome::ProcessExited(if guard.exit_detail.is_empty() {
                    "会话进程已不存在".to_string()
                } else {
                    guard.exit_detail.clone()
                });
            }
            guard.sink = Some(sink);
            guard.turn_tx = Some(tx);
            guard.codec.send_input(text)
        };
        self.last_output_ms.store(now_millis(), Ordering::Relaxed);
        for line in writes {
            let _ = self.stdin_tx.send(line);
        }

        let idle_ms = idle_timeout_seconds.saturating_mul(1000);
        let total = tokio::time::sleep(Duration::from_secs(
            idle_timeout_seconds.saturating_mul(TOTAL_TIMEOUT_MULTIPLIER),
        ));
        tokio::pin!(total);
        let mut tick = tokio::time::interval(IDLE_CHECK_INTERVAL);
        let mut interrupt_deadline: Option<tokio::time::Instant> = None;

        let outcome = loop {
            tokio::select! {
                ended = &mut rx => {
                    break match ended {
                        Ok(TurnEnd::Interrupted) if interrupt_deadline.is_some() => {
                            TurnOutcome::Cancelled { session_alive: self.is_alive() }
                        }
                        Ok(TurnEnd::Failed(detail)) if !self.is_alive() => {
                            TurnOutcome::ProcessExited(detail)
                        }
                        Ok(end) => TurnOutcome::Ended(end),
                        Err(_) => TurnOutcome::ProcessExited("轮结束通知丢失".to_string()),
                    };
                }
                _ = cancel.cancelled(), if interrupt_deadline.is_none() => {
                    let writes = self
                        .inner
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .codec
                        .interrupt();
                    if writes.is_empty() {
                        // 无法中断（协议未就绪等）：直接结束进程。
                        self.close().await;
                        break TurnOutcome::Cancelled { session_alive: false };
                    }
                    for line in writes {
                        let _ = self.stdin_tx.send(line);
                    }
                    interrupt_deadline = Some(tokio::time::Instant::now() + INTERRUPT_GRACE);
                }
                _ = tick.tick() => {
                    if let Some(deadline) = interrupt_deadline {
                        if tokio::time::Instant::now() >= deadline {
                            self.close().await;
                            break TurnOutcome::Cancelled { session_alive: false };
                        }
                    }
                    let idle = now_millis()
                        .saturating_sub(self.last_output_ms.load(Ordering::Relaxed));
                    if idle > idle_ms {
                        self.close().await;
                        break TurnOutcome::IdleTimeout;
                    }
                }
                _ = &mut total => {
                    self.close().await;
                    break TurnOutcome::TotalTimeout;
                }
            }
        };
        {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard.sink = None;
            guard.turn_tx = None;
        }
        outcome
    }
}

/// 解析一行 stdout：写回行 → stdin，事件 → 当前轮 sink，结束 → 通知等待方。
fn dispatch_line(
    inner: &Arc<StdMutex<Inner>>,
    stdin_tx: &mpsc::UnboundedSender<String>,
    line: &str,
) {
    let (step, sink, turn_tx) = {
        let mut guard = inner.lock().unwrap_or_else(|p| p.into_inner());
        let step = guard.codec.on_line(line);
        if let Some(id) = &step.session_id {
            guard.session_id = Some(id.clone());
        }
        let turn_tx = if step.turn_end.is_some() {
            guard.turn_tx.take()
        } else {
            None
        };
        (step, guard.sink.clone(), turn_tx)
    };
    for write in &step.writes {
        let _ = stdin_tx.send(write.clone());
    }
    if let Some(sink) = sink {
        for event in step.events {
            sink(event);
        }
    }
    if let (Some(end), Some(tx)) = (step.turn_end, turn_tx) {
        let _ = tx.send(end);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::adapter::CodecStep;

    /// 用 shell 脚本充当 CLI：每读到一行输入就回显一个事件，遇到 `end` 结束一轮。
    struct EchoCodec {
        interrupted: bool,
    }

    impl SessionCodec for EchoCodec {
        fn open(&mut self) -> Vec<String> {
            Vec::new()
        }
        fn send_input(&mut self, text: &str) -> Vec<String> {
            vec![text.to_string()]
        }
        fn interrupt(&mut self) -> Vec<String> {
            self.interrupted = true;
            vec!["INTERRUPT".to_string()]
        }
        fn on_line(&mut self, line: &str) -> CodecStep {
            let mut step = CodecStep::default();
            match line {
                "interrupted" => {
                    step.events.push(AgentEvent::Done(None));
                    step.turn_end = Some(TurnEnd::Interrupted);
                }
                "end" => {
                    step.events.push(AgentEvent::Done(Some("ok".to_string())));
                    step.turn_end = Some(TurnEnd::Completed);
                }
                other => {
                    step.session_id = Some("sess-1".to_string());
                    step.events.push(AgentEvent::Text(other.to_string()));
                }
            }
            step
        }
    }

    fn sh(script: &str) -> SessionSpec {
        SessionSpec {
            program: PathBuf::from("/bin/sh"),
            args: vec!["-c".to_string(), script.to_string()],
            cwd: None,
            env: Vec::new(),
        }
    }

    fn collector() -> (EventSink, Arc<StdMutex<Vec<AgentEvent>>>) {
        let store = Arc::new(StdMutex::new(Vec::new()));
        let s = store.clone();
        (Arc::new(move |e| s.lock().unwrap().push(e)), store)
    }

    // 读一行回显一行；收到 go 后追加输出 end；收到 INTERRUPT 输出 interrupted。
    const LOOP_SCRIPT: &str = r#"while IFS= read -r l; do
  case "$l" in
    INTERRUPT) echo interrupted;;
    go) echo working; sleep 0.3; echo end;;
    *) echo "$l";;
  esac
done"#;

    #[tokio::test]
    async fn session_survives_across_turns() {
        let session =
            Session::spawn(sh(LOOP_SCRIPT), Box::new(EchoCodec { interrupted: false })).unwrap();
        for _ in 0..2 {
            let (sink, events) = collector();
            let outcome = session.run_turn("go", sink, CancelToken::new(), 5).await;
            assert_eq!(outcome, TurnOutcome::Ended(TurnEnd::Completed));
            let events = events.lock().unwrap();
            assert!(events.contains(&AgentEvent::Text("working".into())));
            assert!(events.contains(&AgentEvent::Done(Some("ok".into()))));
            assert!(session.is_alive(), "一轮结束后进程应保持存活");
        }
        assert_eq!(session.session_id().as_deref(), Some("sess-1"));
        session.close().await;
        assert!(!session.is_alive());
    }

    #[tokio::test]
    async fn steer_only_while_turn_active() {
        let session =
            Session::spawn(sh(LOOP_SCRIPT), Box::new(EchoCodec { interrupted: false })).unwrap();
        assert!(!session.steer("x"), "没有进行中的轮不能追加");
        let (sink, events) = collector();
        let s2 = session.clone();
        let turn =
            tokio::spawn(async move { s2.run_turn("go", sink, CancelToken::new(), 5).await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(session.steer("extra-input"), "轮进行中应可追加");
        assert_eq!(turn.await.unwrap(), TurnOutcome::Ended(TurnEnd::Completed));
        assert!(events
            .lock()
            .unwrap()
            .contains(&AgentEvent::Text("extra-input".into())));
        session.close().await;
    }

    #[tokio::test]
    async fn cancel_interrupts_turn_but_keeps_session() {
        // 一个永不自行结束的轮：收到 go 后只输出 working，等待 INTERRUPT。
        let script = r#"while IFS= read -r l; do
  case "$l" in
    INTERRUPT) echo interrupted;;
    go) echo working;;
    *) echo "$l";;
  esac
done"#;
        let session =
            Session::spawn(sh(script), Box::new(EchoCodec { interrupted: false })).unwrap();
        let cancel = CancelToken::new();
        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            c2.cancel();
        });
        let (sink, _events) = collector();
        let outcome = session.run_turn("go", sink, cancel, 10).await;
        assert_eq!(
            outcome,
            TurnOutcome::Cancelled {
                session_alive: true
            }
        );
        assert!(session.is_alive(), "中断后会话应保持存活");
        session.close().await;
    }

    #[tokio::test]
    async fn idle_timeout_kills_session() {
        // 收到 go 后沉默，不回应。
        let session = Session::spawn(
            sh("while IFS= read -r l; do sleep 30; done"),
            Box::new(EchoCodec { interrupted: false }),
        )
        .unwrap();
        let (sink, _e) = collector();
        let outcome = session.run_turn("go", sink, CancelToken::new(), 1).await;
        assert_eq!(outcome, TurnOutcome::IdleTimeout);
        assert!(!session.is_alive());
    }

    #[tokio::test]
    async fn process_exit_during_turn_is_reported() {
        let session = Session::spawn(
            sh("read l; echo hello; exit 3"),
            Box::new(EchoCodec { interrupted: false }),
        )
        .unwrap();
        let (sink, _e) = collector();
        let outcome = session.run_turn("go", sink, CancelToken::new(), 5).await;
        assert!(
            matches!(outcome, TurnOutcome::ProcessExited(_)),
            "{outcome:?}"
        );
        assert!(!session.is_alive());
        // 进程已退出后再开一轮：明确报告，不挂起。
        let (sink, _e) = collector();
        let again = session.run_turn("go", sink, CancelToken::new(), 5).await;
        assert!(matches!(again, TurnOutcome::ProcessExited(_)));
    }

    // ---- 真实 CLI 的端到端验证（需本机已安装并登录，默认忽略：cargo test e2e -- --ignored） ----

    use crate::runner::adapter::{self, AgentAdapter, ExecContext};

    fn open_real(
        adapter: &'static dyn AgentAdapter,
        resume: Option<&str>,
        dir: &std::path::Path,
    ) -> Arc<Session> {
        let ctx = ExecContext {
            work_dir: Some(dir.to_path_buf()),
            ..ExecContext::default()
        };
        let launch = adapter.session(&ctx, resume).expect("适配器应支持会话");
        Session::spawn(
            SessionSpec {
                program: PathBuf::from(adapter.binary()),
                args: launch.args,
                cwd: Some(dir.to_path_buf()),
                env: Vec::new(),
            },
            launch.codec,
        )
        .expect("启动 CLI 会话失败")
    }

    fn joined_text(events: &Arc<StdMutex<Vec<AgentEvent>>>) -> String {
        events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Text(t) => Some(t.clone()),
                AgentEvent::Done(Some(t)) => Some(t.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    async fn e2e_scenario(provider: &str) {
        let adapter = adapter::find(provider).expect("适配器");
        let dir = std::env::temp_dir().join(format!("aione-e2e-{provider}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        // 1) 第一轮：记住暗号，进程保持存活
        let session = open_real(adapter, None, &dir);
        let (sink, events) = collector();
        let outcome = session
            .run_turn(
                "记住暗号 BANANA42。只回复“收到”，不要执行任何命令。",
                sink,
                CancelToken::new(),
                120,
            )
            .await;
        assert_eq!(
            outcome,
            TurnOutcome::Ended(TurnEnd::Completed),
            "{provider}: {:?}",
            events.lock().unwrap()
        );
        assert!(session.is_alive(), "{provider}: 一轮结束后进程应保持存活");
        let sid = session.session_id();
        assert!(sid.is_some(), "{provider}: 应拿到会话 id");

        // 2) 第二轮（同一进程）：能回忆第一轮的暗号 → 证明是同一会话的续聊
        let (sink, events) = collector();
        let outcome = session
            .run_turn(
                "刚才的暗号是什么？只回复暗号本身。",
                sink,
                CancelToken::new(),
                120,
            )
            .await;
        assert_eq!(outcome, TurnOutcome::Ended(TurnEnd::Completed));
        assert!(
            joined_text(&events).contains("BANANA42"),
            "{provider}: 第二轮应记得暗号，实际：{}",
            joined_text(&events)
        );

        // 3) 中断：长任务被打断，会话仍存活，并且还能继续对话
        let cancel = CancelToken::new();
        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(6)).await;
            c2.cancel();
        });
        let (sink, _e) = collector();
        let outcome = session
            .run_turn(
                "请写一篇不少于 5000 字的长文，主题自选，不要使用任何工具。",
                sink,
                cancel,
                120,
            )
            .await;
        assert_eq!(
            outcome,
            TurnOutcome::Cancelled {
                session_alive: true
            },
            "{provider}"
        );
        assert!(session.is_alive(), "{provider}: 中断后会话应存活");
        let (sink, events) = collector();
        let outcome = session
            .run_turn(
                "再说一次暗号，只回复暗号本身。",
                sink,
                CancelToken::new(),
                120,
            )
            .await;
        assert_eq!(
            outcome,
            TurnOutcome::Ended(TurnEnd::Completed),
            "{provider}"
        );
        assert!(
            joined_text(&events).contains("BANANA42"),
            "{provider}: 中断后仍应记得上下文"
        );

        // 4) 追加（steer）：执行中途追加一条要求，最终答复应体现追加的内容
        let s2 = session.clone();
        let (sink, events) = collector();
        let turn = tokio::spawn(async move {
            s2.run_turn(
                "请写一篇约 2000 字的短文，主题自选，不要使用任何工具。",
                sink,
                CancelToken::new(),
                120,
            )
            .await
        });
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert!(
            session.steer("补充要求：最后的回复里必须包含单词 PINEAPPLE77。"),
            "{provider}: 轮进行中应可追加"
        );
        assert_eq!(
            turn.await.unwrap(),
            TurnOutcome::Ended(TurnEnd::Completed),
            "{provider}"
        );
        assert!(
            joined_text(&events).contains("PINEAPPLE77"),
            "{provider}: 追加的要求应被遵循，实际：{}",
            joined_text(&events)
        );

        // 5) 进程丢失后用 CLI 续接：新进程仍记得暗号
        session.close().await;
        assert!(!session.is_alive());
        let resumed = open_real(adapter, sid.as_deref(), &dir);
        let (sink, events) = collector();
        let outcome = resumed
            .run_turn(
                "暗号是什么？只回复暗号本身。",
                sink,
                CancelToken::new(),
                120,
            )
            .await;
        assert_eq!(
            outcome,
            TurnOutcome::Ended(TurnEnd::Completed),
            "{provider}"
        );
        assert!(
            joined_text(&events).contains("BANANA42"),
            "{provider}: 续接后应记得暗号，实际：{}",
            joined_text(&events)
        );
        resumed.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    #[ignore = "需要本机 claude 已安装并登录；会产生少量 token 消耗"]
    async fn e2e_claude_code_session() {
        e2e_scenario("claude-code").await;
    }

    #[tokio::test]
    #[ignore = "需要本机 codex 已安装并登录；会产生少量 token 消耗"]
    async fn e2e_codex_session() {
        e2e_scenario("codex").await;
    }
}
