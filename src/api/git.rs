//! `/api/git/*`：TermGrid 的 Git 仓库池接口。仓库池本体见 `crate::git`。

use axum::extract::{Path, State};
use axum::Json;
use serde::Deserialize;

use super::{ApiError, AppState};
use crate::git::{CellRef, RepoDetail, RepoSnapshot, RunningCells, WriteOp, WriteOutcome};

/// 把所有 term-grid cell 同步进仓库池。始终以全量 cell 重算关联者，
/// 避免只传单个 link 时把其他 link 的仓库误清理掉。
async fn sync_pool(state: &AppState) {
    let cells: Vec<CellRef> = state
        .inner
        .term_grid
        .snapshot_actions()
        .await
        .into_iter()
        .filter_map(|action| {
            Some(CellRef {
                id: action.id,
                name: action.name,
                kind: "term_grid".to_string(),
                cwd: action.cwd?,
            })
        })
        .collect();
    state.inner.git.sync(&cells).await;
}

pub async fn list_repos(State(state): State<AppState>) -> Json<Vec<RepoSnapshot>> {
    Json(state.inner.git.snapshots().await)
}

#[derive(Debug, Deserialize, Default)]
pub struct RefreshRequest {
    /// 仅刷新这些仓库；缺省为全部。
    #[serde(default)]
    ids: Option<Vec<String>>,
    /// 忽略节流窗口，强制 fetch。
    #[serde(default)]
    force: bool,
}

/// 重算关联者并异步刷新；立即返回当前池（刷新结果经 realtime 推送）。
pub async fn refresh_repos(
    State(state): State<AppState>,
    body: Option<Json<RefreshRequest>>,
) -> Json<Vec<RepoSnapshot>> {
    let req = body.map(|Json(req)| req).unwrap_or_default();
    sync_pool(&state).await;
    state.inner.git.refresh(req.ids, req.force).await;
    Json(state.inner.git.snapshots().await)
}

pub async fn refresh_repo(
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: Option<Json<RefreshRequest>>,
) -> Result<Json<RepoSnapshot>, ApiError> {
    let req = body.map(|Json(req)| req).unwrap_or_default();
    state
        .inner
        .git
        .refresh(Some(vec![id.clone()]), req.force)
        .await;
    state
        .inner
        .git
        .snapshot(&id)
        .await
        .map(Json)
        .ok_or_else(|| ApiError::not_found("git repo not found"))
}

pub async fn repo_detail(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<RepoDetail>, ApiError> {
    Ok(Json(state.inner.git.detail(&id).await?))
}

pub async fn running_cells(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<RunningCells>, ApiError> {
    Ok(Json(state.inner.git.running_cells(&id).await?))
}

#[derive(Debug, Deserialize, Default)]
pub struct WriteRequest {
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    branch: Option<String>,
}

/// commit / push / pull / fetch / checkout。同步等待执行结束；失败时
/// 响应体的 `error` 即 git 的原始 stderr。
pub async fn write_op(
    State(state): State<AppState>,
    Path((id, op)): Path<(String, String)>,
    body: Option<Json<WriteRequest>>,
) -> Result<Json<WriteOutcome>, ApiError> {
    let req = body.map(|Json(req)| req).unwrap_or_default();
    let op = match op.as_str() {
        "commit" => WriteOp::Commit {
            message: req.message.unwrap_or_default(),
            files: req.files,
        },
        "push" => WriteOp::Push,
        "pull" => WriteOp::Pull,
        "fetch" => WriteOp::Fetch,
        "checkout" => WriteOp::Checkout {
            branch: req.branch.unwrap_or_default(),
        },
        _ => return Err(ApiError::bad_request("unknown git operation")),
    };
    Ok(Json(state.inner.git.write(&id, op).await?))
}
