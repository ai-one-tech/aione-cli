// Tail a single append-only log file and invoke a callback for every
// complete line as new bytes land. Shared by the "freshly started run"
// path (`action::run`) and the "rehydrate after aione-cli restart" path
// (`action::spawn_reattach_watcher`) so both consume the same code —
// aione-cli's only job on a running action is reading its log file and
// signalling/probing its PID, never holding the child's stdio.
//
// Change detection is inotify-style (via the `notify` crate) with a low
// frequency polling fallback as a safety net against missed/coalesced fs
// events. Both triggers funnel into the same idempotent `drain`, so
// redundant wakeups are harmless — they just re-scan zero new bytes.

use std::future::Future;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use notify::{Event, RecursiveMode, Watcher};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

/// How often we poll the file size/offset even without an fs event, as a
/// backstop against notify missing or coalescing events on some platforms.
const POLL_FALLBACK_INTERVAL: Duration = Duration::from_secs(2);

/// Tail `path` from byte 0, calling `on_line` for every complete
/// (`\n`-terminated) line found as the file grows. `on_line` is awaited
/// in-line inside the tail task, so lines are always handled strictly in
/// file order — never spawn a detached task per line, that would let
/// delivery order race.
///
/// Keeps running until `stop_rx` fires, at which point it performs one last
/// drain — so bytes written just before the producer exited are never lost
/// — before the returned `JoinHandle` completes.
///
/// Watches the file's parent directory rather than the file itself: this
/// tolerates being spawned before the file exists yet (fresh run — the
/// producer creates it moments later) and survives the file being
/// truncated/recreated, which some platforms handle poorly when watching a
/// single file handle directly.
pub fn spawn_tail<F, Fut>(
    path: PathBuf,
    on_line: F,
    stop_rx: oneshot::Receiver<()>,
) -> JoinHandle<()>
where
    F: Fn(String) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send,
{
    spawn_tail_from_offset(path, on_line, stop_rx, 0)
}

pub fn spawn_tail_from_offset<F, Fut>(
    path: PathBuf,
    on_line: F,
    stop_rx: oneshot::Receiver<()>,
    initial_offset: u64,
) -> JoinHandle<()>
where
    F: Fn(String) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send,
{
    tokio::spawn(async move {
        let (event_tx, mut event_rx) = mpsc::unbounded_channel::<()>();

        // Best-effort: if the watch can't be set up (e.g. parent dir
        // missing), we silently fall back to poll-only. `_watcher` must
        // stay alive for the loop's duration or the OS-level watch is torn
        // down immediately.
        let _watcher = path.parent().and_then(|dir| {
            let target = path.clone();
            let tx = event_tx.clone();
            let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
                if let Ok(event) = res {
                    // The Linux inotify backend's default watch mask
                    // includes OPEN/CLOSE(NOWRITE) — i.e. `drain`'s own
                    // read-only `File::open` of this same path is itself
                    // an event. Forwarding those unfiltered turned this
                    // into a self-sustaining feedback loop (open to read →
                    // OPEN event → wake up → open to read → ...) that
                    // spins as fast as the scheduler allows instead of
                    // waiting for real content changes. Only forward
                    // events that mean the file's content actually moved.
                    if !event.kind.is_access() && event.paths.iter().any(|p| p == &target) {
                        let _ = tx.send(());
                    }
                }
            })
            .ok()?;
            watcher.watch(dir, RecursiveMode::NonRecursive).ok()?;
            Some(watcher)
        });

        let mut offset: u64 = initial_offset;
        let mut pending: Vec<u8> = Vec::new();
        let mut poll = tokio::time::interval(POLL_FALLBACK_INTERVAL);
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut stop_rx = stop_rx;

        loop {
            tokio::select! {
                _ = event_rx.recv() => {
                    drain(&path, &mut offset, &mut pending, &on_line).await;
                }
                _ = poll.tick() => {
                    drain(&path, &mut offset, &mut pending, &on_line).await;
                }
                _ = &mut stop_rx => {
                    drain(&path, &mut offset, &mut pending, &on_line).await;
                    break;
                }
            }
        }
    })
}

/// Read whatever bytes were appended since `offset`, split them into
/// complete lines (carrying an incomplete trailing fragment over in
/// `pending`), and `await on_line` for each **in order**. Splitting on raw
/// bytes (rather than lossily-decoded `String`) before calling
/// `String::from_utf8_lossy` per line avoids mangling multi-byte UTF-8
/// sequences that straddle two drain calls — `\n` is a single byte that
/// never appears as a continuation byte in UTF-8, so it's a safe split
/// point even on a raw byte buffer.
async fn drain<F, Fut>(path: &Path, offset: &mut u64, pending: &mut Vec<u8>, on_line: &F)
where
    F: Fn(String) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send,
{
    let path_owned = path.to_path_buf();
    let start_offset = *offset;
    let read = tokio::task::spawn_blocking(move || -> std::io::Result<(u64, Vec<u8>)> {
        let mut file = match std::fs::File::open(&path_owned) {
            Ok(f) => f,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok((start_offset, Vec::new()));
            }
            Err(err) => return Err(err),
        };
        file.seek(SeekFrom::Start(start_offset))?;
        let mut buf = Vec::new();
        file.read_to_end(&mut buf)?;
        let new_offset = start_offset + buf.len() as u64;
        Ok((new_offset, buf))
    })
    .await;

    let (new_offset, bytes) = match read {
        Ok(Ok(v)) => v,
        _ => return,
    };
    *offset = new_offset;
    if bytes.is_empty() {
        return;
    }
    pending.extend_from_slice(&bytes);

    let mut start = 0usize;
    while let Some(rel_pos) = pending[start..].iter().position(|&b| b == b'\n') {
        let line_end = start + rel_pos;
        let mut line_bytes = &pending[start..line_end];
        if line_bytes.last() == Some(&b'\r') {
            line_bytes = &line_bytes[..line_bytes.len() - 1];
        }
        on_line(String::from_utf8_lossy(line_bytes).into_owned()).await;
        start = line_end + 1;
    }
    pending.drain(0..start);
}
