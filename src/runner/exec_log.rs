//! 执行日志的序号分配、分片与确认缓冲（与 WebSocket 发送解耦，便于单测）。
//!
//! - 每个执行一个 [`LogBuffer`]：序号从 1 起连续分配；超过单分片上限的内容按字符边界切开。
//! - 已发送但未收到服务端 Ack 的分片保留在缓冲里；断线重连后整体补发（服务端按序号幂等）。

use std::collections::VecDeque;

use chrono::{DateTime, Utc};

use super::protocol::{AgentLogChunk, MAX_LOG_CHUNKS_PER_MESSAGE, MAX_LOG_CHUNK_BYTES};

#[derive(Debug, Default)]
pub struct LogBuffer {
    next_seq: i64,
    unacked: VecDeque<AgentLogChunk>,
    /// 日志产生端已结束（进程退出且最终分片已入缓冲）。
    closed: bool,
}

impl LogBuffer {
    pub fn new() -> Self {
        Self {
            next_seq: 1,
            unacked: VecDeque::new(),
            closed: false,
        }
    }

    /// 续聊：序号接着服务端已有的最大序号继续（同一执行跨轮序号不重复）。
    pub fn with_base(base_seq: i64) -> Self {
        Self {
            next_seq: base_seq.max(0) + 1,
            ..Self::new()
        }
    }

    /// 新一轮开始：重新打开已关闭的缓冲，序号保持连续。
    pub fn reopen(&mut self, base_seq: i64) {
        self.closed = false;
        self.next_seq = self.next_seq.max(base_seq.max(0) + 1);
    }

    /// 追加一条日志；超长内容切成多个连续序号的分片。返回本次新产生的分片。
    pub fn push(&mut self, kind: &str, content: &str, ts: DateTime<Utc>) -> Vec<AgentLogChunk> {
        let mut created = Vec::new();
        for part in split_content(content, MAX_LOG_CHUNK_BYTES) {
            let chunk = AgentLogChunk {
                seq: self.next_seq,
                kind: kind.to_string(),
                content: part.to_string(),
                ts,
            };
            self.next_seq += 1;
            self.unacked.push_back(chunk.clone());
            created.push(chunk);
        }
        created
    }

    /// 服务端确认：丢弃序号 ≤ `acked_seq` 的分片。
    pub fn ack(&mut self, acked_seq: i64) {
        while self
            .unacked
            .front()
            .is_some_and(|chunk| chunk.seq <= acked_seq)
        {
            self.unacked.pop_front();
        }
    }

    /// 全部未确认分片（重连补发用）。
    pub fn pending(&self) -> Vec<AgentLogChunk> {
        self.unacked.iter().cloned().collect()
    }

    pub fn close(&mut self) {
        self.closed = true;
    }

    /// 已结束且全部被确认，可以释放。
    pub fn is_finished(&self) -> bool {
        self.closed && self.unacked.is_empty()
    }
}

/// 按字节上限在字符边界切分；空内容保留为一个空分片（如 `done` 标记）。
pub fn split_content(content: &str, max_bytes: usize) -> Vec<&str> {
    if content.len() <= max_bytes {
        return vec![content];
    }
    let mut parts = Vec::new();
    let mut rest = content;
    while !rest.is_empty() {
        if rest.len() <= max_bytes {
            parts.push(rest);
            break;
        }
        let mut end = max_bytes;
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let (head, tail) = rest.split_at(end);
        parts.push(head);
        rest = tail;
    }
    parts
}

/// 按单条消息分片数上限分批。
pub fn into_batches(chunks: Vec<AgentLogChunk>) -> Vec<Vec<AgentLogChunk>> {
    chunks
        .chunks(MAX_LOG_CHUNKS_PER_MESSAGE)
        .map(<[AgentLogChunk]>::to_vec)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follow_up_turn_continues_seq_from_base() {
        let mut buffer = LogBuffer::with_base(7);
        let chunks = buffer.push("text", "a", Utc::now());
        assert_eq!(chunks[0].seq, 8);
        buffer.close();
        buffer.reopen(3); // base 小于已分配序号时不回退
        assert!(!buffer.is_finished());
        assert_eq!(buffer.push("text", "b", Utc::now())[0].seq, 9);
        buffer.close();
        buffer.reopen(20);
        assert_eq!(buffer.push("text", "c", Utc::now())[0].seq, 21);
    }

    #[test]
    fn long_content_is_split_on_char_boundaries_with_continuous_seq() {
        let mut buffer = LogBuffer::new();
        let text = "中".repeat(MAX_LOG_CHUNK_BYTES); // 每字 3 字节，必然跨分片
        let chunks = buffer.push("text", &text, Utc::now());
        assert!(chunks.len() > 1);
        assert!(chunks
            .iter()
            .all(|c| c.content.len() <= MAX_LOG_CHUNK_BYTES));
        let seqs: Vec<i64> = chunks.iter().map(|c| c.seq).collect();
        assert_eq!(seqs, (1..=chunks.len() as i64).collect::<Vec<_>>());
        let joined: String = chunks.iter().map(|c| c.content.as_str()).collect();
        assert_eq!(joined, text);
    }

    #[test]
    fn ack_drops_confirmed_and_pending_supports_resend_after_reconnect() {
        let mut buffer = LogBuffer::new();
        for i in 0..5 {
            buffer.push("text", &format!("line {i}"), Utc::now());
        }
        buffer.ack(3);
        let pending = buffer.pending();
        assert_eq!(
            pending.iter().map(|c| c.seq).collect::<Vec<_>>(),
            vec![4, 5]
        );
        // 新分片继续接着序号分配
        assert_eq!(buffer.push("text", "x", Utc::now())[0].seq, 6);
        assert!(!buffer.is_finished());
        buffer.close();
        buffer.ack(6);
        assert!(buffer.is_finished());
    }

    #[test]
    fn batches_respect_message_limit() {
        let mut buffer = LogBuffer::new();
        let mut all = Vec::new();
        for i in 0..45 {
            all.extend(buffer.push("raw", &format!("{i}"), Utc::now()));
        }
        let batches = into_batches(all);
        assert_eq!(batches.len(), 3);
        assert!(batches
            .iter()
            .all(|b| b.len() <= MAX_LOG_CHUNKS_PER_MESSAGE));
    }
}
