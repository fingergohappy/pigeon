//! Outbox 发信任务记录与状态机流转护栏。
//!
//! 这是 Pigeon 根治“SMTP 发信成功但保存 Sent 目录失败导致重复发信”的核心防线：
//! 状态一旦抵达 [`OutboxStatus::Sent`]，就绝不允许回退到 `Queued` 或 `Sending`。

use mail_core::{AccountId, IdempotencyKey, MailError, OutboxId, OutboxStatus, OutgoingMessage};
use time::OffsetDateTime;

/// 持久化在 SQLite `outbox` 表中的一条完整发信任务记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxRecord {
    /// 自增主键。
    pub id: OutboxId,
    /// 所属发信账号。
    pub account_id: AccountId,
    /// 调用方提供的幂等键（同账号内唯一）。
    pub idempotency_key: IdempotencyKey,
    /// 待发送/已发送的邮件载荷。
    pub message: OutgoingMessage,
    /// 当前状态机状态。
    pub status: OutboxStatus,
    /// 已尝试进入 `Sending` 的次数（用于退避重试与观测）。
    pub attempts: u32,
    /// 创建时间（UTC）。
    pub created_at: OffsetDateTime,
    /// 最近一次状态更新时间（UTC）。
    pub updated_at: OffsetDateTime,
}

/// 校验 Outbox 状态迁移是否合法。
///
/// 允许的迁移：
/// - `Queued` → `Sending` | `Failed`
/// - `Sending` → `Sent` | `Failed`
/// - `Sent` → `ArchivedInSent` | `Failed`
/// - `Failed { retryable: true }` → `Queued` | `Sending`
///
/// 严格禁止：
/// - `Sent` → `Queued` / `Sending`（防止重复触发 SMTP 外发）
/// - 任何终态（`ArchivedInSent` 或 `Failed { retryable: false }`）再次变更
pub fn validate_transition(current: &OutboxStatus, next: &OutboxStatus) -> Result<(), MailError> {
    let allowed = matches!(
        (current, next),
        (
            OutboxStatus::Queued,
            OutboxStatus::Sending | OutboxStatus::Failed { .. }
        ) | (
            OutboxStatus::Sending,
            OutboxStatus::Sent | OutboxStatus::Failed { .. }
        ) | (
            OutboxStatus::Sent,
            OutboxStatus::ArchivedInSent | OutboxStatus::Failed { .. }
        ) | (
            OutboxStatus::Failed {
                retryable: true,
                ..
            },
            OutboxStatus::Queued | OutboxStatus::Sending
        )
    );

    if allowed {
        Ok(())
    } else {
        Err(MailError::Conflict {
            reason: format!("illegal outbox transition: {current:?} -> {next:?}"),
        })
    }
}

/// 将 [`OutboxStatus`] 编码为数据库三列 `(state, fail_reason, retryable)`。
pub(crate) fn encode_status(status: &OutboxStatus) -> (&'static str, Option<&str>, Option<i64>) {
    match status {
        OutboxStatus::Queued => ("queued", None, None),
        OutboxStatus::Sending => ("sending", None, None),
        OutboxStatus::Sent => ("sent", None, None),
        OutboxStatus::ArchivedInSent => ("archived_in_sent", None, None),
        OutboxStatus::Failed { reason, retryable } => {
            ("failed", Some(reason.as_str()), Some(i64::from(*retryable)))
        }
    }
}

/// 从数据库三列 `(state, fail_reason, retryable)` 还原 [`OutboxStatus`]。
pub(crate) fn decode_status(
    state: &str,
    fail_reason: Option<String>,
    retryable: Option<i64>,
) -> Result<OutboxStatus, MailError> {
    match state {
        "queued" => Ok(OutboxStatus::Queued),
        "sending" => Ok(OutboxStatus::Sending),
        "sent" => Ok(OutboxStatus::Sent),
        "archived_in_sent" => Ok(OutboxStatus::ArchivedInSent),
        "failed" => Ok(OutboxStatus::Failed {
            reason: fail_reason.unwrap_or_default(),
            retryable: retryable.unwrap_or(0) != 0,
        }),
        other => Err(MailError::StorageError {
            reason: format!("unknown outbox state in database: `{other}`"),
        }),
    }
}
