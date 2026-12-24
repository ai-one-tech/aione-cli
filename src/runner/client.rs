//! Runner WebSocket 客户端本体：连接 `/runner_ws`、完成 Register 握手、
//! 周期心跳、监听并响应下行指令（目前只有立即扫描）。
//!
//! 架构：一条 `tokio::select!` 主循环同时处理三件事——心跳定时器 tick、
//! 后台扫描任务通过内部 mpsc channel 送回来的待发送消息、以及 WS 读半边
//! 收到的服务端消息。断线后外层 [`run`] 以指数退避重连，每次重连都重新
//! 走 Register（服务端不维护跨连接的会话状态，`machine_id` 不变即可拿回
//! 同一个 `runner_id`，design.md D4）。

use std::time::Duration;

use anyhow::{anyhow, bail, Context};
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::handshake::client::Response;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::config::{Paths, RunnerIdentity};
use crate::db::Database;

use super::control::{RunnerControl, STATE_CONNECTING, STATE_OFFLINE, STATE_ONLINE, STATE_PAUSED};
use super::protocol::{
    AgentExecutionLogAckPayload, AgentTaskCancelPayload, AgentTaskDispatchPayload,
    AgentTaskInputPayload, FsListRequestPayload, FsReadRequestPayload, ModelTestDispatchPayload,
    PrepareCodeRequestPayload, RunnerAgentScanPayload, RunnerEnvelope, RunnerHeartbeatPayload,
    RunnerRegisterPayload, ACK, AGENT_SCAN_RESULT, HEARTBEAT, MODEL_TEST_DISPATCH, NACK, PING,
    PONG, REGISTER, REGISTER_ACK, REGISTER_NACK, SCAN_AGENTS_REQUEST,
};
use super::{
    agent_scan, cli_invoker::CliInvoker, model_test_executor::ModelTestExecutor, signature,
    sysinfo_collector, task_executor::TaskExecutor, HEARTBEAT_INTERVAL,
};

const REGISTER_ACK_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const INITIAL_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

/// 服务端明确拒绝了 Register（区别于网络/超时类错误）。
#[derive(Debug)]
struct RegisterRejected(String);

impl std::fmt::Display for RegisterRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Register rejected by server: {}", self.0)
    }
}

impl std::error::Error for RegisterRejected {}

/// 安装令牌的使用策略。
///
/// 已有 `runner_id` 时默认走签名重连、不带令牌（`service install` 会把令牌永久写进
/// 服务启动参数，每次重启都带令牌必被"已使用"拒绝）。只有签名注册被服务端拒绝
/// （例如服务端已轮换密钥而本地没来得及保存）时，才回退使用传入的令牌重新注册；
/// 令牌也被拒绝则丢弃，之后只走签名路径。
struct TokenFallback {
    pending: Option<String>,
    use_token: bool,
}

impl TokenFallback {
    fn new(install_token: Option<String>, has_runner_id: bool) -> Self {
        let use_token = install_token.is_some() && !has_runner_id;
        Self {
            pending: install_token,
            use_token,
        }
    }

    fn token_for_attempt(&self) -> Option<String> {
        if self.use_token {
            self.pending.clone()
        } else {
            None
        }
    }

    /// 一次连接尝试结束后更新状态；返回 true 表示应立刻用令牌重试。
    fn on_attempt_finished(
        &mut self,
        used_token: bool,
        token_consumed: bool,
        rejected: bool,
    ) -> bool {
        if used_token && (token_consumed || rejected) {
            self.pending = None;
            self.use_token = false;
            return false;
        }
        if rejected && !used_token && self.pending.is_some() {
            self.use_token = true;
            return true;
        }
        false
    }
}

/// Runner 客户端常驻主循环：一机一 workspace 预检 → 加载/生成身份 →
/// 不断重连直到进程被终止。供 `aione-cli runner start` 调用，不会自己返回
/// （除非预检失败）。
pub async fn run(
    paths: Paths,
    workspace_id: String,
    server_url: String,
    install_token: Option<String>,
    force_rebind: bool,
) -> anyhow::Result<()> {
    if force_rebind {
        if let Some(old_workspace_id) =
            super::identity::rebind_workspace_if_mismatch(&paths, &workspace_id)
                .context("runner force rebind failed")?
        {
            tracing::warn!(
                old_workspace_id = %old_workspace_id,
                new_workspace_id = %workspace_id,
                "--runner-force-rebind: cleared local runner identity bound to another workspace; registering as a new runner"
            );
        }
    }
    super::identity::precheck_workspace(&paths, &workspace_id)
        .context("runner workspace precheck failed")?;
    let mut identity = super::identity::load_or_init_identity(&paths, &workspace_id, &server_url)
        .context("loading runner identity")?;

    let http_client = reqwest::Client::new();
    // cli_invoker 的历史落库指向与主程序相同的 sqlite 文件（WAL 模式下多个
    // Database/连接池实例访问同一文件是项目已验证的安全模式，见
    // docs/superpowers/specs/2026-10-09-cli-invoker-design.md）。
    let cli_db = Database::open(&paths.database).context("opening runner cli_invoker database")?;
    let control = RunnerControl::new(cli_db.clone());
    control.spawn_command_poller();
    let cli_invoker = CliInvoker::new(cli_db);
    cli_invoker.cleanup_old_history();
    control.event("info", format!("Runner 启动，服务器：{server_url}"));

    // 公网 IP 在进程生命周期内基本不变，只在启动时探测一次并缓存在内存里，
    // 避免每次 Register/Heartbeat（每 15s 一次）都重新请求公网回显服务。
    let public_ip = sysinfo_collector::probe_public_ip(&http_client).await;
    tracing::info!(public_ip = ?public_ip, "probed public ip once at startup");

    // 任务执行器跨 WS 重连共享：本地 execution_id 状态与待重传结果保存在
    // 进程内存中，只有 Runner 进程本身重启才会丢失（已接受的已知局限）。
    // 执行器持有 server_url（结果回传用），UI 修改服务器地址后在下方重建。
    let mut executor_server_url = identity.server_url.clone();
    let mut task_executor = TaskExecutor::new(
        http_client.clone(),
        &executor_server_url,
        cli_invoker.clone(),
    );
    let mut model_test_executor = ModelTestExecutor::new(
        http_client.clone(),
        &executor_server_url,
        cli_invoker.clone(),
    );
    let mut backoff = INITIAL_BACKOFF;
    let mut token_fallback = TokenFallback::new(install_token, identity.runner_id.is_some());
    let mut first_round = true;

    loop {
        if control.is_paused() {
            control.update(|s| s.state = STATE_PAUSED.to_string());
            control.wait_resumed().await;
            backoff = INITIAL_BACKOFF;
        }
        // 每轮重连前从配置文件重新加载身份：UI 修改 worker_id / token / 服务器
        // 地址后，通过 restart 命令触发重连即可生效。
        if !first_round {
            match reload_identity(&paths, &workspace_id) {
                Ok(reloaded) => identity = reloaded,
                Err(error) => {
                    tracing::warn!(%error, "reloading runner identity failed; keeping previous one");
                }
            }
        }
        first_round = false;
        if identity.server_url != executor_server_url {
            executor_server_url = identity.server_url.clone();
            task_executor = TaskExecutor::new(
                http_client.clone(),
                &executor_server_url,
                cli_invoker.clone(),
            );
            model_test_executor = ModelTestExecutor::new(
                http_client.clone(),
                &executor_server_url,
                cli_invoker.clone(),
            );
            control.event("info", format!("服务器地址已变更为 {executor_server_url}"));
        }
        let ws_endpoint = match ws_url(&identity.server_url) {
            Ok(endpoint) => endpoint,
            Err(error) => {
                control.update(|s| {
                    s.state = STATE_OFFLINE.to_string();
                    s.last_error = Some(error.to_string());
                });
                control.event("error", error.to_string());
                tokio::time::sleep(MAX_BACKOFF).await;
                continue;
            }
        };
        control.update(|s| {
            s.state = STATE_CONNECTING.to_string();
            s.server_url = identity.server_url.clone();
            s.ws_endpoint = ws_endpoint.clone();
        });

        let connected_at = std::time::Instant::now();
        let mut attempt_token = token_fallback.token_for_attempt();
        let used_token = attempt_token.is_some();
        let result = run_single_connection(
            &paths,
            &ws_endpoint,
            &mut identity,
            public_ip.as_deref(),
            &task_executor,
            &model_test_executor,
            &cli_invoker,
            &mut attempt_token,
            &control,
        )
        .await;
        let rejected = matches!(&result, Err(e) if e.downcast_ref::<RegisterRejected>().is_some());
        let retry_with_token =
            token_fallback.on_attempt_finished(used_token, attempt_token.is_none(), rejected);
        let mut interrupted = false;
        match result {
            Ok(end) => {
                tracing::info!(
                    connection_alive_secs = connected_at.elapsed().as_secs(),
                    "runner connection closed cleanly; reconnecting"
                );
                interrupted = end == ConnectionEnd::Interrupted;
                control.update(|s| {
                    s.state = STATE_OFFLINE.to_string();
                    s.connected_at = None;
                    s.reconnect_count += 1;
                });
                control.event(
                    "info",
                    if interrupted {
                        "连接已按控制命令断开"
                    } else {
                        "连接被服务端关闭，准备重连"
                    },
                );
                backoff = INITIAL_BACKOFF;
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    connection_alive_secs = connected_at.elapsed().as_secs(),
                    "runner connection failed; retrying with backoff"
                );
                control.update(|s| {
                    s.state = STATE_OFFLINE.to_string();
                    s.connected_at = None;
                    s.reconnect_count += 1;
                    s.last_error = Some(format!("{error:#}"));
                });
                control.event("error", format!("连接失败：{error:#}"));
            }
        }
        if interrupted {
            // restart / pause / resume：不退避，立刻进入下一轮（暂停由循环顶部处理）。
            continue;
        }
        if retry_with_token {
            tracing::warn!("signature register rejected; retrying with the provided install token");
            continue;
        }
        if used_token && rejected {
            tracing::warn!("install token was rejected by server; falling back to signature only");
        }
        tracing::debug!(backoff_secs = backoff.as_secs(), "waiting before reconnect");
        tokio::time::sleep(backoff).await;
        backoff = std::cmp::min(backoff * 2, MAX_BACKOFF);
    }
}

/// 一次连接的结束原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConnectionEnd {
    /// 服务端关闭连接。
    Closed,
    /// 被 restart / pause / resume 控制命令打断。
    Interrupted,
}

/// 从配置文件重新读取 Runner 身份（不会用启动参数覆盖 UI 的修改）。
fn reload_identity(paths: &Paths, workspace_id: &str) -> anyhow::Result<RunnerIdentity> {
    let (_, config) = crate::config::load_config(Some(paths.config.clone()))
        .context("reloading aione-cli config")?;
    let runner = config
        .runner
        .ok_or_else(|| anyhow!("runner identity missing from config"))?;
    if runner.workspace_id != workspace_id {
        bail!(
            "runner workspace changed in config ({} -> {})",
            workspace_id,
            runner.workspace_id
        );
    }
    Ok(runner)
}

fn ws_url(server_url: &str) -> anyhow::Result<String> {
    let trimmed = server_url.trim().trim_end_matches('/');
    if let Some(rest) = trimmed.strip_prefix("https://") {
        Ok(format!("wss://{rest}/runner_ws"))
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        Ok(format!("ws://{rest}/runner_ws"))
    } else {
        bail!("invalid server_url (expected http:// or https:// prefix): {server_url}")
    }
}

async fn connect_websocket(
    ws_endpoint: String,
) -> anyhow::Result<(WebSocketStream<MaybeTlsStream<TcpStream>>, Response)> {
    tracing::info!(endpoint = %ws_endpoint, "connecting runner websocket");
    let connection = tokio::time::timeout(
        CONNECT_TIMEOUT,
        tokio_tungstenite::connect_async(ws_endpoint.as_str()),
    )
    .await
    .map_err(|_| anyhow!("timed out connecting to {ws_endpoint} after {CONNECT_TIMEOUT:?}"))?;
    let (ws_stream, response) =
        connection.with_context(|| format!("connecting to {ws_endpoint}"))?;
    tracing::info!(endpoint = %ws_endpoint, "runner websocket connected");
    Ok((ws_stream, response))
}

async fn run_single_connection(
    paths: &Paths,
    ws_endpoint: &str,
    identity: &mut RunnerIdentity,
    public_ip: Option<&str>,
    task_executor: &TaskExecutor,
    model_test_executor: &ModelTestExecutor,
    cli_invoker: &CliInvoker,
    install_token: &mut Option<String>,
    control: &RunnerControl,
) -> anyhow::Result<ConnectionEnd> {
    // 先订阅打断信号：建连/握手期间到达的 restart / pause 也会在主循环里被立刻处理。
    let mut interrupt_rx = control.subscribe_interrupt();
    // 建连在本任务中异步进行，本地系统信息采集可并行完成（公网 IP 已在
    // 启动时探测一次并缓存，这里直接复用，不再重复请求）。
    let connect_task = tokio::spawn(connect_websocket(ws_endpoint.to_string()));
    let register_envelope = build_register_envelope(identity, public_ip, install_token.clone());
    let (ws_stream, _response) = connect_task
        .await
        .context("runner websocket connect task failed")??;
    let (mut ws_write, mut ws_read) = ws_stream.split();

    // ---- Register 握手 ----
    let register_msg_id = register_envelope.msg_id.clone();
    ws_write
        .send(Message::Text(register_envelope.to_json()?))
        .await
        .context("sending Register envelope")?;

    let ack_envelope = tokio::time::timeout(REGISTER_ACK_TIMEOUT, async {
        loop {
            match ws_read.next().await {
                Some(Ok(Message::Text(text))) => {
                    if let Ok(envelope) = RunnerEnvelope::from_json(&text) {
                        if envelope.msg_type == REGISTER_ACK || envelope.msg_type == REGISTER_NACK {
                            return Ok(envelope);
                        }
                    }
                }
                Some(Ok(_)) => continue,
                Some(Err(error)) => return Err(anyhow!(error)),
                None => return Err(anyhow!("connection closed before RegisterAck")),
            }
        }
    })
    .await
    .map_err(|_| anyhow!("timed out waiting for RegisterAck"))??;

    if ack_envelope.msg_type == REGISTER_NACK {
        let message = ack_envelope
            .payload
            .as_ref()
            .and_then(|p| p.get("error_message"))
            .and_then(|v| v.as_str())
            .unwrap_or("Register rejected");
        return Err(RegisterRejected(message.to_string()).into());
    }
    let payload = ack_envelope
        .payload
        .ok_or_else(|| anyhow!("RegisterAck missing payload"))?;
    let runner_id = payload
        .get("runner_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("RegisterAck missing runner_id"))?
        .to_string();
    let runner_secret = payload
        .get("runner_secret")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("RegisterAck missing runner_secret"))?
        .to_string();

    super::identity::persist_registration(paths, &runner_id, &runner_secret)
        .context("persisting runner registration")?;
    identity.runner_id = Some(runner_id.clone());
    identity.runner_secret = Some(runner_secret.clone());
    task_executor.set_identity(&runner_id, &runner_secret).await;
    model_test_executor
        .set_identity(&runner_id, &runner_secret)
        .await;
    *install_token = None;
    tracing::info!(runner_id = %runner_id, msg_id = %register_msg_id, "runner registered");
    control.update(|s| {
        s.state = STATE_ONLINE.to_string();
        s.connected_at = Some(chrono::Utc::now().to_rfc3339());
        s.last_error = None;
    });
    control.event("info", format!("注册成功，worker_id = {runner_id}"));

    // ---- 主循环：心跳 + 下行指令 + 后台扫描结果回传 ----
    let (outbound_tx, mut outbound_rx) = mpsc::unbounded_channel::<Message>();
    // 日志分片经同一条 WS 上报；换上新连接的通道并补发上次连接遗留的未确认分片。
    task_executor.set_outbound(outbound_tx.clone()).await;
    tracing::info!("registration complete; triggering initial agent scan");
    spawn_scan(outbound_tx.clone(), identity.clone());
    control.update(|s| s.last_scan_at = Some(chrono::Utc::now().to_rfc3339()));

    let mut heartbeat_timer = tokio::time::interval(HEARTBEAT_INTERVAL);
    heartbeat_timer.tick().await; // 首个 tick 立即触发，跳过避免重复首帧心跳
                                  // git 状态扫描器：每个连接一份，监控清单由服务端经 GitWatchSet 下发。
    let git_scanner =
        std::sync::Arc::new(tokio::sync::Mutex::new(super::git_report::GitScanner::new()));
    let mut git_scan_timer = tokio::time::interval(super::git_report::GIT_SCAN_INTERVAL);
    git_scan_timer.tick().await;

    loop {
        tokio::select! {
            _ = heartbeat_timer.tick() => {
                let envelope = build_heartbeat_envelope(identity, public_ip);
                tracing::debug!(msg_id = %envelope.msg_id, "sending heartbeat");
                ws_write
                    .send(Message::Text(envelope.to_json()?))
                    .await
                    .context("sending Heartbeat envelope")?;
                control.update(|s| {
                    s.last_heartbeat_at = Some(chrono::Utc::now().to_rfc3339());
                    s.heartbeat_count += 1;
                });
            }
            _ = git_scan_timer.tick() => {
                spawn_git_scan(outbound_tx.clone(), identity.clone(), git_scanner.clone());
            }
            changed = interrupt_rx.changed() => {
                if changed.is_ok() {
                    let _ = ws_write.send(Message::Close(None)).await;
                }
                return Ok(ConnectionEnd::Interrupted);
            }
            outbound = outbound_rx.recv() => {
                match outbound {
                    Some(message) => {
                        ws_write.send(message).await.context("sending queued message")?;
                    }
                    None => unreachable!("outbound_tx kept alive by this function"),
                }
            }
            incoming = ws_read.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        handle_incoming(
                            &text,
                            identity,
                            &outbound_tx,
                            task_executor,
                            model_test_executor,
                            cli_invoker,
                            &git_scanner,
                            &mut ws_write,
                            control,
                        )
                        .await?;
                    }
                    Some(Ok(Message::Ping(bytes))) => {
                        let _ = ws_write.send(Message::Pong(bytes)).await;
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        return Ok(ConnectionEnd::Closed);
                    }
                    Some(Ok(_)) => {}
                    Some(Err(error)) => return Err(anyhow!(error)),
                }
            }
        }
    }
}

async fn handle_incoming(
    text: &str,
    identity: &RunnerIdentity,
    outbound_tx: &mpsc::UnboundedSender<Message>,
    task_executor: &TaskExecutor,
    model_test_executor: &ModelTestExecutor,
    cli_invoker: &CliInvoker,
    git_scanner: &GitScannerHandle,
    ws_write: &mut (impl SinkExt<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin),
    control: &RunnerControl,
) -> anyhow::Result<()> {
    let Ok(envelope) = RunnerEnvelope::from_json(text) else {
        tracing::warn!(
            raw_len = text.len(),
            "failed to parse incoming runner envelope; dropping message"
        );
        return Ok(());
    };
    tracing::debug!(
        msg_type = %envelope.msg_type,
        msg_id = %envelope.msg_id,
        "received runner envelope"
    );
    match envelope.msg_type.as_str() {
        PING => {
            let pong = RunnerEnvelope::new(PONG, None);
            ws_write
                .send(Message::Text(pong.to_json()?))
                .await
                .context("sending Pong")?;
        }
        SCAN_AGENTS_REQUEST => {
            tracing::info!(msg_id = %envelope.msg_id, "received scan agents request");
            control.event("info", "收到服务端的智能体扫描请求");
            control.update(|s| s.last_scan_at = Some(chrono::Utc::now().to_rfc3339()));
            spawn_scan(outbound_tx.clone(), identity.clone());
        }
        super::protocol::AGENT_TASK_DISPATCH => {
            match envelope
                .payload
                .as_ref()
                .map(|value| serde_json::from_value::<AgentTaskDispatchPayload>(value.clone()))
            {
                Some(Ok(payload)) => {
                    tracing::info!(
                        execution_id = %payload.execution_id,
                        cli_provider = %payload.cli_provider,
                        "received agent task dispatch"
                    );
                    control.event(
                        "info",
                        format!(
                            "收到智能体任务下发：execution_id={} provider={}",
                            payload.execution_id, payload.cli_provider
                        ),
                    );
                    task_executor.handle_dispatch(payload)
                }
                _ => {
                    tracing::warn!(
                        msg_id = %envelope.msg_id,
                        "AgentTaskDispatch payload missing or invalid"
                    );
                }
            }
        }
        super::protocol::AGENT_TASK_CANCEL => {
            match envelope
                .payload
                .as_ref()
                .map(|value| serde_json::from_value::<AgentTaskCancelPayload>(value.clone()))
            {
                Some(Ok(payload)) => {
                    tracing::info!(execution_id = %payload.execution_id, "received agent task cancel");
                    control.event(
                        "warn",
                        format!("收到任务取消：execution_id={}", payload.execution_id),
                    );
                    task_executor.handle_cancel(payload)
                }
                _ => {
                    tracing::warn!(msg_id = %envelope.msg_id, "AgentTaskCancel payload missing or invalid");
                }
            }
        }
        super::protocol::AGENT_TASK_INPUT => {
            match envelope
                .payload
                .as_ref()
                .map(|value| serde_json::from_value::<AgentTaskInputPayload>(value.clone()))
            {
                Some(Ok(payload)) => {
                    tracing::info!(execution_id = %payload.execution_id, "received agent task input");
                    control.event(
                        "info",
                        format!("收到追加输入：execution_id={}", payload.execution_id),
                    );
                    task_executor.handle_input(payload)
                }
                _ => {
                    tracing::warn!(msg_id = %envelope.msg_id, "AgentTaskInput payload missing or invalid");
                }
            }
        }
        super::protocol::FS_LIST_REQUEST => {
            match envelope
                .payload
                .as_ref()
                .map(|value| serde_json::from_value::<FsListRequestPayload>(value.clone()))
            {
                Some(Ok(payload)) => spawn_fs_list(outbound_tx.clone(), identity.clone(), payload),
                _ => {
                    tracing::warn!(msg_id = %envelope.msg_id, "FsListRequest payload missing or invalid");
                }
            }
        }
        super::protocol::FS_READ_REQUEST => {
            match envelope
                .payload
                .as_ref()
                .map(|value| serde_json::from_value::<FsReadRequestPayload>(value.clone()))
            {
                Some(Ok(payload)) => spawn_fs_read(outbound_tx.clone(), identity.clone(), payload),
                _ => {
                    tracing::warn!(msg_id = %envelope.msg_id, "FsReadRequest payload missing or invalid");
                }
            }
        }
        super::protocol::PREPARE_CODE_REQUEST => {
            match envelope
                .payload
                .as_ref()
                .map(|value| serde_json::from_value::<PrepareCodeRequestPayload>(value.clone()))
            {
                Some(Ok(payload)) => {
                    spawn_prepare_code(outbound_tx.clone(), identity.clone(), payload)
                }
                _ => {
                    tracing::warn!(msg_id = %envelope.msg_id, "PrepareCodeRequest payload missing or invalid");
                }
            }
        }
        super::protocol::GIT_WATCH_SET => {
            match envelope.payload.as_ref().map(|value| {
                serde_json::from_value::<super::protocol::GitWatchSetPayload>(value.clone())
            }) {
                Some(Ok(payload)) => {
                    git_scanner.lock().await.set_watch(payload.items);
                    spawn_git_scan(outbound_tx.clone(), identity.clone(), git_scanner.clone());
                }
                _ => {
                    tracing::warn!(msg_id = %envelope.msg_id, "GitWatchSet payload missing or invalid");
                }
            }
        }
        super::protocol::GIT_REFRESH_REQUEST => {
            match envelope.payload.as_ref().map(|value| {
                serde_json::from_value::<super::protocol::GitRefreshRequestPayload>(value.clone())
            }) {
                Some(Ok(payload)) => spawn_git_refresh(
                    outbound_tx.clone(),
                    identity.clone(),
                    git_scanner.clone(),
                    payload,
                ),
                _ => {
                    tracing::warn!(msg_id = %envelope.msg_id, "GitRefreshRequest payload missing or invalid");
                }
            }
        }
        super::protocol::GIT_OP_REQUEST => {
            match envelope.payload.as_ref().map(|value| {
                serde_json::from_value::<super::protocol::GitOpRequestPayload>(value.clone())
            }) {
                Some(Ok(payload)) => spawn_git_op(
                    outbound_tx.clone(),
                    identity.clone(),
                    git_scanner.clone(),
                    cli_invoker.clone(),
                    payload,
                ),
                _ => {
                    tracing::warn!(msg_id = %envelope.msg_id, "GitOpRequest payload missing or invalid");
                }
            }
        }
        super::protocol::AGENT_EXECUTION_LOG_ACK => {
            match envelope
                .payload
                .as_ref()
                .map(|value| serde_json::from_value::<AgentExecutionLogAckPayload>(value.clone()))
            {
                Some(Ok(payload)) => task_executor.handle_log_ack(payload).await,
                _ => {
                    tracing::warn!(msg_id = %envelope.msg_id, "AgentExecutionLogAck payload missing or invalid");
                }
            }
        }
        MODEL_TEST_DISPATCH => {
            match envelope
                .payload
                .as_ref()
                .map(|value| serde_json::from_value::<ModelTestDispatchPayload>(value.clone()))
            {
                Some(Ok(payload)) => {
                    tracing::info!(
                        test_id = %payload.test_id,
                        cli_provider = %payload.cli_provider,
                        model_id = %payload.model_id,
                        "received model test dispatch"
                    );
                    control.event(
                        "info",
                        format!(
                            "收到模型测试下发：test_id={} provider={} model={}",
                            payload.test_id, payload.cli_provider, payload.model_id
                        ),
                    );
                    model_test_executor.handle_dispatch(payload)
                }
                _ => {
                    tracing::warn!(
                        msg_id = %envelope.msg_id,
                        "ModelTestDispatch payload missing or invalid"
                    );
                }
            }
        }
        ACK => {
            tracing::debug!(ref_msg_id = ?envelope.ref_msg_id, "server acknowledged a message");
        }
        NACK => {
            // NACK 意味着对应上报（如扫描结果）未被服务端接受，需要显著提示。
            let error_code = envelope
                .payload
                .as_ref()
                .and_then(|p| p.get("error_code"))
                .and_then(|v| v.as_i64());
            let error_message = envelope
                .payload
                .as_ref()
                .and_then(|p| p.get("error_message"))
                .and_then(|v| v.as_str())
                .unwrap_or("unknown");
            tracing::error!(
                ref_msg_id = ?envelope.ref_msg_id,
                error_code = ?error_code,
                error_message,
                "server rejected a runner message (e.g. AgentScanResult not persisted); server-side data was NOT updated"
            );
            control.event(
                "error",
                format!("服务端拒绝了一条上报消息：{error_message}（code={error_code:?}）"),
            );
        }
        other => {
            tracing::warn!(
                msg_type = other,
                msg_id = %envelope.msg_id,
                "received unknown runner envelope msg_type; ignoring"
            );
        }
    }
    Ok(())
}

/// 异步触发一次 Agent/Skills/MCP 扫描并把结果通过 channel 回传给主循环发送。
/// 本地探测是阻塞 IO（spawn_blocking），不占用 tokio 调度器线程。
fn spawn_scan(outbound_tx: mpsc::UnboundedSender<Message>, identity: RunnerIdentity) {
    tokio::spawn(async move {
        let Some(runner_id) = identity.runner_id.clone() else {
            return;
        };
        let Some(secret) = identity.runner_secret.clone() else {
            return;
        };
        let machine_id = identity.machine_id.clone();
        let payload: RunnerAgentScanPayload = match tokio::task::spawn_blocking(move || {
            agent_scan::scan_once(&runner_id, &machine_id)
        })
        .await
        {
            Ok(payload) => payload,
            Err(error) => {
                tracing::warn!(%error, "agent scan task panicked");
                return;
            }
        };

        let agent_count = payload.agents.len();
        let installed_count = payload.agents.iter().filter(|a| a.installed).count();
        let Ok(payload_value) = serde_json::to_value(&payload) else {
            tracing::warn!("failed to serialize agent scan payload; dropping scan result");
            return;
        };
        let mut envelope = RunnerEnvelope::new(AGENT_SCAN_RESULT, Some(payload_value));
        sign_envelope(&mut envelope, &secret);
        match envelope.to_json() {
            Ok(json) => {
                tracing::info!(
                    agent_count,
                    installed_count,
                    "agent scan completed; reporting result"
                );
                let _ = outbound_tx.send(Message::Text(json));
            }
            Err(error) => {
                tracing::warn!(%error, "failed to serialize agent scan envelope to json");
            }
        }
    });
}

/// 异步处理一次代码目录准备/清理：git 操作阻塞，放进 `spawn_blocking`，结果签名后发回服务端。
fn spawn_prepare_code(
    outbound_tx: mpsc::UnboundedSender<Message>,
    identity: RunnerIdentity,
    request: PrepareCodeRequestPayload,
) {
    tokio::spawn(async move {
        let Some(secret) = identity.runner_secret.clone() else {
            return;
        };
        let request_id = request.request_id.clone();
        let response = match tokio::task::spawn_blocking(move || {
            super::prepare_code::handle_request(&request)
        })
        .await
        {
            Ok(response) => response,
            Err(error) => {
                tracing::warn!(%error, "prepare code task panicked");
                super::protocol::PrepareCodeResponsePayload {
                    request_id,
                    apps: Vec::new(),
                    error: Some(format!("Runner 准备代码目录时内部出错：{error}")),
                }
            }
        };
        let Ok(payload_value) = serde_json::to_value(&response) else {
            tracing::warn!("failed to serialize prepare code response; dropping");
            return;
        };
        let mut envelope =
            RunnerEnvelope::new(super::protocol::PREPARE_CODE_RESPONSE, Some(payload_value));
        sign_envelope(&mut envelope, &secret);
        match envelope.to_json() {
            Ok(json) => {
                let _ = outbound_tx.send(Message::Text(json));
            }
            Err(error) => {
                tracing::warn!(%error, "failed to serialize prepare code envelope to json");
            }
        }
    });
}

type GitScannerHandle = std::sync::Arc<tokio::sync::Mutex<super::git_report::GitScanner>>;

/// 签名并发送一条 Runner → 服务端消息；序列化失败只记日志。
fn send_signed<T: serde::Serialize>(
    outbound_tx: &mpsc::UnboundedSender<Message>,
    identity: &RunnerIdentity,
    msg_type: &str,
    payload: &T,
) {
    let Some(secret) = identity.runner_secret.as_deref() else {
        return;
    };
    let Ok(value) = serde_json::to_value(payload) else {
        tracing::warn!(msg_type, "failed to serialize git payload; dropping");
        return;
    };
    let mut envelope = RunnerEnvelope::new(msg_type, Some(value));
    sign_envelope(&mut envelope, secret);
    match envelope.to_json() {
        Ok(json) => {
            let _ = outbound_tx.send(Message::Text(json));
        }
        Err(error) => tracing::warn!(%error, msg_type, "failed to serialize git envelope"),
    }
}

/// 本地扫描 git 状态，有变化才上报（不联网）。
fn spawn_git_scan(
    outbound_tx: mpsc::UnboundedSender<Message>,
    identity: RunnerIdentity,
    scanner: GitScannerHandle,
) {
    tokio::spawn(async move {
        let changed = scanner.lock().await.scan_changed().await;
        if !changed.is_empty() {
            send_signed(
                &outbound_tx,
                &identity,
                super::protocol::GIT_STATUS_REPORT,
                &super::protocol::GitStatusReportPayload { items: changed },
            );
        }
    });
}

/// 手动刷新：逐项 fetch 后重算状态，结果经响应回传。
fn spawn_git_refresh(
    outbound_tx: mpsc::UnboundedSender<Message>,
    identity: RunnerIdentity,
    scanner: GitScannerHandle,
    request: super::protocol::GitRefreshRequestPayload,
) {
    tokio::spawn(async move {
        let items = if request.inspect {
            scanner.lock().await.inspect(&request.items).await
        } else {
            scanner.lock().await.refresh(&request.items).await
        };
        send_signed(
            &outbound_tx,
            &identity,
            super::protocol::GIT_REFRESH_RESPONSE,
            &super::protocol::GitRefreshResponsePayload {
                request_id: request.request_id,
                items,
                error: None,
            },
        );
    });
}

/// git 写操作：pull / push / commit；commit 先生成信息再提交。结束后回传最新状态。
fn spawn_git_op(
    outbound_tx: mpsc::UnboundedSender<Message>,
    identity: RunnerIdentity,
    scanner: GitScannerHandle,
    invoker: CliInvoker,
    request: super::protocol::GitOpRequestPayload,
) {
    tokio::spawn(async move {
        let dir = std::path::PathBuf::from(&request.dir);
        let result: Result<Option<String>, String> = match request.op.as_str() {
            "pull" => super::git_report::run_pull(&dir).await.map(Some),
            "push" => super::git_report::run_push(&dir).await.map(Some),
            "commit" => run_commit_flow(&invoker, &dir, request.author.as_ref()).await,
            other => Err(format!(
                "不支持的 git 操作 {other:?}，允许：pull、push、commit"
            )),
        };
        let status = scanner
            .lock()
            .await
            .status_after_op(&request.app_id, &request.dir)
            .await;
        let (ok, output, error) = match result {
            Ok(output) => (true, output, None),
            Err(message) => (false, None, Some(message)),
        };
        send_signed(
            &outbound_tx,
            &identity,
            super::protocol::GIT_OP_RESPONSE,
            &super::protocol::GitOpResponsePayload {
                request_id: request.request_id,
                app_id: request.app_id,
                ok,
                output,
                error,
                status: Some(status),
            },
        );
    });
}

async fn run_commit_flow(
    invoker: &CliInvoker,
    dir: &std::path::Path,
    author: Option<&super::protocol::GitAuthor>,
) -> Result<Option<String>, String> {
    let author =
        author.ok_or_else(|| format!("提交失败：缺少提交人信息（目录 {}）", dir.display()))?;
    if !super::git_report::has_changes(dir).await? {
        return Err(format!("没有可提交的改动：{}", dir.display()));
    }
    let diff = super::git_report::collect_diff_for_message(dir).await?;
    let raw = super::commit_message::generate_commit_message(invoker, dir, &diff).await?;
    let message = super::git_report::build_commit_message(&raw, author)?;
    super::git_report::run_commit(dir, &message, author).await?;
    Ok(Some(message))
}

/// 异步处理一次目录浏览：阻塞的文件系统读取放进 `spawn_blocking`，结果签名后经主循环发回。
fn spawn_fs_list(
    outbound_tx: mpsc::UnboundedSender<Message>,
    identity: RunnerIdentity,
    request: FsListRequestPayload,
) {
    tokio::spawn(async move {
        let Some(secret) = identity.runner_secret.clone() else {
            return;
        };
        let request_id = request.request_id.clone();
        let path = request.path.clone();
        let response = match tokio::task::spawn_blocking(move || {
            super::fs_list::handle_request(
                &request.request_id,
                request.path.as_deref(),
                request.include_files,
                request.root.as_deref(),
            )
        })
        .await
        {
            Ok(response) => response,
            Err(error) => {
                tracing::warn!(%error, "fs list task panicked");
                super::protocol::FsListResponsePayload {
                    request_id,
                    path: path.unwrap_or_default(),
                    parent: None,
                    dirs: Vec::new(),
                    files: Vec::new(),
                    truncated: false,
                    error: Some(format!("Runner 浏览目录时内部出错：{error}")),
                }
            }
        };
        let Ok(payload_value) = serde_json::to_value(&response) else {
            tracing::warn!("failed to serialize fs list response; dropping");
            return;
        };
        let mut envelope =
            RunnerEnvelope::new(super::protocol::FS_LIST_RESPONSE, Some(payload_value));
        sign_envelope(&mut envelope, &secret);
        match envelope.to_json() {
            Ok(json) => {
                let _ = outbound_tx.send(Message::Text(json));
            }
            Err(error) => {
                tracing::warn!(%error, "failed to serialize fs list envelope to json");
            }
        }
    });
}

/// 异步处理一次文件读取：阻塞读取放进 `spawn_blocking`，结果签名后发回。
fn spawn_fs_read(
    outbound_tx: mpsc::UnboundedSender<Message>,
    identity: RunnerIdentity,
    request: FsReadRequestPayload,
) {
    tokio::spawn(async move {
        let Some(secret) = identity.runner_secret.clone() else {
            return;
        };
        let request_id = request.request_id.clone();
        let path = request.path.clone();
        let response = match tokio::task::spawn_blocking(move || {
            super::fs_read::handle_request(
                &request.request_id,
                &request.path,
                &request.root,
                request.max_bytes,
            )
        })
        .await
        {
            Ok(response) => response,
            Err(error) => {
                tracing::warn!(%error, "fs read task panicked");
                super::protocol::FsReadResponsePayload {
                    request_id,
                    path: path.clone(),
                    size: 0,
                    content: None,
                    reason: None,
                    error: Some(format!("Runner 读取文件 {path} 时内部出错：{error}")),
                }
            }
        };
        let Ok(payload_value) = serde_json::to_value(&response) else {
            tracing::warn!("failed to serialize fs read response; dropping");
            return;
        };
        let mut envelope =
            RunnerEnvelope::new(super::protocol::FS_READ_RESPONSE, Some(payload_value));
        sign_envelope(&mut envelope, &secret);
        match envelope.to_json() {
            Ok(json) => {
                let _ = outbound_tx.send(Message::Text(json));
            }
            Err(error) => {
                tracing::warn!(%error, "failed to serialize fs read envelope to json");
            }
        }
    });
}

fn build_register_envelope(
    identity: &RunnerIdentity,
    public_ip: Option<&str>,
    install_token: Option<String>,
) -> RunnerEnvelope {
    let mut info = sysinfo_collector::collect_local_system_info();
    info.public_ip = public_ip.map(str::to_string);

    let payload = RunnerRegisterPayload {
        machine_id: identity.machine_id.clone(),
        workspace_id: identity.workspace_id.clone(),
        token: install_token,
        runner_version: Some(env!("CARGO_PKG_VERSION").to_string()),
        computer_name: info.computer_name,
        ip: info.internal_ips.clone(),
        os_name: info.os_name,
        os_version: info.os_version,
        mac_addresses: info.mac_addresses,
        internal_ips: info.internal_ips,
        public_ip: info.public_ip,
        cpu: info.cpu,
        memory: info.memory,
        capabilities: Some(vec![
            super::protocol::CAP_LOG_STREAM.to_string(),
            super::protocol::CAP_TASK_CANCEL.to_string(),
            super::protocol::CAP_WORK_DIR.to_string(),
            super::protocol::CAP_FS_LIST.to_string(),
            super::protocol::CAP_FS_READ.to_string(),
            super::protocol::CAP_PREPARE_CODE.to_string(),
            super::protocol::CAP_GIT.to_string(),
            super::protocol::CAP_TASK_TOOLS.to_string(),
            super::protocol::CAP_TASK_INPUT.to_string(),
            super::protocol::CAP_TASK_RICH_INPUT.to_string(),
            super::protocol::CAP_TASK_FRESH_SESSION.to_string(),
        ]),
        code_root: super::prepare_code::code_root(),
    };
    let mut envelope = RunnerEnvelope::new(
        REGISTER,
        Some(serde_json::to_value(&payload).unwrap_or_default()),
    );
    // 首次注册（携带 token）不需要签名；重连（无 token）必须签名，
    // 此时 identity.runner_secret 一定已经持久化过。
    if payload.token.is_none() {
        if let Some(secret) = &identity.runner_secret {
            sign_envelope(&mut envelope, secret);
        }
    }
    envelope
}

fn build_heartbeat_envelope(identity: &RunnerIdentity, public_ip: Option<&str>) -> RunnerEnvelope {
    let mut info = sysinfo_collector::collect_local_system_info();
    info.public_ip = public_ip.map(str::to_string);

    let payload = RunnerHeartbeatPayload {
        runner_id: identity.runner_id.clone().unwrap_or_default(),
        timestamp: chrono::Utc::now(),
        runner_version: Some(env!("CARGO_PKG_VERSION").to_string()),
        computer_name: info.computer_name,
        ip: info.internal_ips.clone(),
        os_name: info.os_name,
        os_version: info.os_version,
        mac_addresses: info.mac_addresses,
        internal_ips: info.internal_ips,
        public_ip: info.public_ip,
        cpu: info.cpu,
        memory: info.memory,
    };
    let mut envelope = RunnerEnvelope::new(
        HEARTBEAT,
        Some(serde_json::to_value(&payload).unwrap_or_default()),
    );
    if let Some(secret) = &identity.runner_secret {
        sign_envelope(&mut envelope, secret);
    }
    envelope
}

fn sign_envelope(envelope: &mut RunnerEnvelope, runner_secret: &str) {
    let secret_hash = signature::hash_secret(runner_secret);
    envelope.signature = signature::sign(&secret_hash, &envelope.msg_id, &envelope.timestamp);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_fallback_ignores_token_when_runner_id_exists() {
        let state = TokenFallback::new(Some("tok".into()), true);
        assert_eq!(state.token_for_attempt(), None);
    }

    #[test]
    fn token_fallback_uses_token_for_first_install() {
        let state = TokenFallback::new(Some("tok".into()), false);
        assert_eq!(state.token_for_attempt().as_deref(), Some("tok"));
    }

    #[test]
    fn token_fallback_switches_to_token_after_signature_rejected() {
        let mut state = TokenFallback::new(Some("tok".into()), true);
        assert!(state.on_attempt_finished(false, false, true));
        assert_eq!(state.token_for_attempt().as_deref(), Some("tok"));
    }

    #[test]
    fn token_fallback_without_token_never_retries() {
        let mut state = TokenFallback::new(None, true);
        assert!(!state.on_attempt_finished(false, false, true));
        assert_eq!(state.token_for_attempt(), None);
    }

    #[test]
    fn token_fallback_drops_token_once_rejected() {
        let mut state = TokenFallback::new(Some("tok".into()), true);
        assert!(state.on_attempt_finished(false, false, true));
        assert!(!state.on_attempt_finished(true, false, true));
        assert_eq!(state.token_for_attempt(), None);
    }

    #[test]
    fn token_fallback_drops_token_once_consumed() {
        let mut state = TokenFallback::new(Some("tok".into()), false);
        assert!(!state.on_attempt_finished(true, true, false));
        assert_eq!(state.token_for_attempt(), None);
    }

    #[test]
    fn token_fallback_keeps_token_on_network_error() {
        let mut state = TokenFallback::new(Some("tok".into()), false);
        assert!(!state.on_attempt_finished(true, false, false));
        assert_eq!(state.token_for_attempt().as_deref(), Some("tok"));
    }

    #[test]
    fn ws_url_converts_https_to_wss() {
        assert_eq!(
            ws_url("https://monihub.example.com").unwrap(),
            "wss://monihub.example.com/runner_ws"
        );
    }

    #[test]
    fn ws_url_converts_http_to_ws_and_strips_trailing_slash() {
        assert_eq!(
            ws_url("http://127.0.0.1:20001/").unwrap(),
            "ws://127.0.0.1:20001/runner_ws"
        );
    }

    #[test]
    fn ws_url_rejects_unknown_scheme() {
        assert!(ws_url("ftp://example.com").is_err());
    }

    #[test]
    fn sign_envelope_sets_a_hex_signature() {
        let mut envelope = RunnerEnvelope::new(HEARTBEAT, None);
        sign_envelope(&mut envelope, "plaintext-secret");
        let signature = envelope.signature.expect("signature set");
        assert_eq!(signature.len(), 64);
    }
}
