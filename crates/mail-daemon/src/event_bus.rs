//! 基于 `tokio::sync::broadcast` 的进程内实时事件总线。

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use mail_protocol::{Event, EventEnvelope};
use time::OffsetDateTime;
use tokio::sync::broadcast;

/// 广播事件总线，支持多个 `watch --json` 客户端并发订阅。
///
/// 内部使用 `Arc<AtomicU64>` 生成单调递增序号（从 `1` 开始），
/// 并通过 `broadcast::Sender` 实现无锁克隆与扇出分发。
#[derive(Debug, Clone)]
pub struct EventBus {
    sender: broadcast::Sender<EventEnvelope>,
    next_seq: Arc<AtomicU64>,
}

impl EventBus {
    /// 创建指定缓冲容量的事件总线（容量至少为 `1`）。
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        let (sender, _) = broadcast::channel(cap);
        Self {
            sender,
            next_seq: Arc::new(AtomicU64::new(1)),
        }
    }

    /// 发布一条实时事件，返回分配的单调递增序号。
    ///
    /// 当前若无订阅者，静默丢弃而不阻塞调用方。
    #[allow(clippy::must_use_candidate)]
    pub fn publish(&self, event: Event) -> u64 {
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        let envelope = EventEnvelope::new(seq, OffsetDateTime::now_utc(), event);
        let _ = self.sender.send(envelope);
        seq
    }

    /// 订阅后续新产生的事件。
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<EventEnvelope> {
        self.sender.subscribe()
    }
}
