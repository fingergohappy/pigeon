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
    ///
    /// `tokio::sync::broadcast::channel` 底层是一个固定长度的环形缓冲区：
    /// 某个订阅者读得太慢时，旧消息会被覆盖，下次读取时会收到 `RecvError::Lagged(跳过的条数)`，
    /// 从而保证慢客户端不会拖垮整个 Daemon 的内存。
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        // 丢弃初始返回的 Receiver；以后每个 `watch` 连接自己调 `subscribe()` 拿独立游标。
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
        // 原子自增：多协程并发发布事件也不用加 Mutex 锁。
        // `Ordering::Relaxed` 足够，因为这里只需要序号全局唯一递增，不靠它同步其他内存变量。
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        let envelope = EventEnvelope::new(seq, OffsetDateTime::now_utc(), event);
        // 没有客户端订阅时 `send` 会返回 Err，但这属于正常现象，直接忽略即可。
        let _ = self.sender.send(envelope);
        seq
    }

    /// 订阅后续新产生的事件。
    ///
    /// 注意：只会收到调用 `subscribe()` 之后新发布的消息，不会回放历史事件。
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<EventEnvelope> {
        self.sender.subscribe()
    }
}
