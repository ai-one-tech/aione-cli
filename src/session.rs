use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;

use anyhow::{anyhow, Context};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{broadcast, Mutex, RwLock};
use uuid::Uuid;

use crate::db::Database;

#[derive(Clone)]
pub struct SessionManager {
    sessions: Arc<RwLock<HashMap<String, Arc<ManagedSession>>>>,
    db: Database,
}

pub struct ManagedSession {
    pub meta: RwLock<SessionMeta>,
    stdin: Mutex<ChildStdin>,
    child: Mutex<Child>,
    sender: broadcast::Sender<SessionEvent>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionMeta {
    pub id: String,
    pub name: String,
    pub cwd: Option<PathBuf>,
    pub env: BTreeMap<String, String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionEvent {
    pub session_id: String,
    pub stream: String,
    pub data: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct CreateSessionRequest {
    pub name: String,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
pub struct SendCommandRequest {
    pub command: String,
}

#[derive(Debug, Deserialize)]
pub struct SetEnvRequest {
    pub key: String,
    pub value: String,
}

impl SessionManager {
    pub fn new(db: Database) -> Self {
        Self {
            sessions: Arc::new(RwLock::new(HashMap::new())),
            db,
        }
    }

    pub async fn create(&self, req: CreateSessionRequest) -> anyhow::Result<SessionMeta> {
        let id = Uuid::new_v4().to_string();
        let mut cmd = Command::new("sh");
        cmd.arg("-i")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .envs(&req.env);
        if let Some(cwd) = &req.cwd {
            cmd.current_dir(cwd);
        }
        let mut child = cmd.spawn().context("spawning shell session")?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("session stdin unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("session stdout unavailable"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| anyhow!("session stderr unavailable"))?;
        let (sender, _) = broadcast::channel(1024);
        let meta = SessionMeta {
            id: id.clone(),
            name: req.name,
            cwd: req.cwd,
            env: req.env,
            created_at: Utc::now(),
        };
        let managed = Arc::new(ManagedSession {
            meta: RwLock::new(meta.clone()),
            stdin: Mutex::new(stdin),
            child: Mutex::new(child),
            sender: sender.clone(),
        });
        spawn_reader(id.clone(), "stdout", stdout, sender.clone());
        spawn_reader(id.clone(), "stderr", stderr, sender.clone());
        self.db.upsert_session(
            &meta.id,
            &meta.name,
            meta.cwd
                .as_ref()
                .map(|p| p.display().to_string())
                .as_deref(),
            &serde_json::to_string(&meta.env)?,
        )?;
        self.sessions.write().await.insert(id, managed);
        Ok(meta)
    }

    pub async fn list(&self) -> Vec<SessionMeta> {
        let sessions = self.sessions.read().await;
        let mut out = Vec::new();
        for session in sessions.values() {
            out.push(session.meta.read().await.clone());
        }
        out
    }

    pub async fn send(&self, id: &str, command: &str) -> anyhow::Result<()> {
        let session = self.get(id).await?;
        let mut stdin = session.stdin.lock().await;
        stdin.write_all(command.as_bytes()).await?;
        stdin.write_all(b"\n").await?;
        stdin.flush().await?;
        Ok(())
    }

    pub async fn set_env(
        &self,
        id: &str,
        key: String,
        value: String,
    ) -> anyhow::Result<SessionMeta> {
        let session = self.get(id).await?;
        {
            let mut meta = session.meta.write().await;
            meta.env.insert(key.clone(), value.clone());
            self.db.upsert_session(
                &meta.id,
                &meta.name,
                meta.cwd
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .as_deref(),
                &serde_json::to_string(&meta.env)?,
            )?;
        }
        self.send(id, &format!("export {}={}", key, shell_escape(&value)))
            .await?;
        let meta = session.meta.read().await.clone();
        Ok(meta)
    }

    pub async fn destroy(&self, id: &str) -> anyhow::Result<()> {
        let session = self
            .sessions
            .write()
            .await
            .remove(id)
            .ok_or_else(|| anyhow!("unknown session `{id}`"))?;
        let mut child = session.child.lock().await;
        let _ = child.kill().await;
        self.db.delete_session(id)?;
        Ok(())
    }

    pub async fn subscribe(&self, id: &str) -> anyhow::Result<broadcast::Receiver<SessionEvent>> {
        Ok(self.get(id).await?.sender.subscribe())
    }

    async fn get(&self, id: &str) -> anyhow::Result<Arc<ManagedSession>> {
        self.sessions
            .read()
            .await
            .get(id)
            .cloned()
            .ok_or_else(|| anyhow!("unknown session `{id}`"))
    }
}

fn spawn_reader<R>(
    id: String,
    stream: &'static str,
    reader: R,
    sender: broadcast::Sender<SessionEvent>,
) where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        loop {
            match lines.next_line().await {
                Ok(Some(line)) => {
                    let _ = sender.send(SessionEvent {
                        session_id: id.clone(),
                        stream: stream.to_string(),
                        data: line,
                        created_at: Utc::now(),
                    });
                }
                Ok(None) => break,
                Err(err) => {
                    let _ = sender.send(SessionEvent {
                        session_id: id.clone(),
                        stream: "error".to_string(),
                        data: err.to_string(),
                        created_at: Utc::now(),
                    });
                    break;
                }
            }
        }
    });
}

fn shell_escape(input: &str) -> String {
    if input
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "_+-./:=@".contains(c))
    {
        input.to_string()
    } else {
        format!("'{}'", input.replace('\'', "'\\''"))
    }
}
