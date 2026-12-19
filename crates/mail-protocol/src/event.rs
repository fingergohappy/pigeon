//! Daemon 推送给 `watch --json` 订阅者的事件定义。

use mail_core::{AccountId, FolderPath, MessageSummary, OutboxId, OutboxStatus};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::messages::AccountConnectionState;

/// 事件流信封（带单调递增序号与 RFC 3339 时间戳）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventEnvelope {
    /// 进程生命周期内单调递增的事件序号。
    pub seq: u64,
    /// 事件产生时间（RFC 3339）。
    #[serde(with = "time::serde::rfc3339")]
    pub timestamp: OffsetDateTime,
    /// 事件体。
    pub event: Event,
}

impl EventEnvelope {
    /// 构造事件信封。
    #[must_use]
    pub const fn new(seq: u64, timestamp: OffsetDateTime, event: Event) -> Self {
        Self {
            seq,
            timestamp,
            event,
        }
    }
}

/// 实时业务事件枚举。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum Event {
    /// Daemon 已完成初始化并开始接受请求。
    DaemonReady {
        /// Daemon 进程 PID。
        pid: u32,
    },
    /// Daemon 正在优雅退出。
    DaemonShuttingDown,
    /// 某账号连接状态变化。
    AccountStateChanged {
        /// 账号标识。
        account: AccountId,
        /// 新状态。
        state: AccountConnectionState,
        /// 可选说明（如重连退避原因）。
        detail: Option<String>,
    },
    /// 收到新邮件。
    NewMail {
        /// 所属账号。
        account: AccountId,
        /// 邮件摘要。
        summary: Box<MessageSummary>,
    },
    /// Outbox 发信任务状态推进。
    OutboxUpdated {
        /// 所属账号。
        account: AccountId,
        /// Outbox 任务主键。
        outbox_id: OutboxId,
        /// 最新状态。
        status: OutboxStatus,
    },
    /// 目录增量同步完成。
    SyncCompleted {
        /// 所属账号。
        account: AccountId,
        /// 同步目录。
        folder: FolderPath,
        /// 本次新增/更新条数。
        updated_count: u32,
    },
}
