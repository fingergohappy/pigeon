//! 核心领域模型（账号、目录、邮件、外发草稿、Outbox 状态机与同步游标）。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::ids::{AccountId, EmailAddress, FolderPath, MessageId, MessageUid, ModSeq, UidValidity};

/// 邮件协议后端类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtocolKind {
    /// 标准 IMAP + SMTP。
    ImapSmtp,
    /// JMAP (RFC 8620 / RFC 8621)。
    Jmap,
    /// Gmail REST API。
    GmailApi,
    /// Microsoft Graph Mail API。
    MicrosoftGraph,
}

/// 账号摘要信息（不含任何敏感凭证）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountSummary {
    /// 账号唯一标识。
    pub id: AccountId,
    /// 面向人类/Agent 的显示名。
    pub display_name: String,
    /// 主发信邮箱地址。
    pub email: EmailAddress,
    /// 后端协议类型。
    pub protocol: ProtocolKind,
}

/// RFC 6154 `SPECIAL-USE` 特殊用途目录标记。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpecialUse {
    /// 收件箱。
    Inbox,
    /// 草稿箱（`\Drafts`）。
    Drafts,
    /// 已发送（`\Sent`）。
    Sent,
    /// 废纸篓（`\Trash`）。
    Trash,
    /// 垃圾邮件（`\Junk`）。
    Junk,
    /// 归档（`\Archive`）。
    Archive,
    /// 所有邮件（`\All`）。
    All,
    /// 已加星标/旗标（`\Flagged`）。
    Flagged,
}

/// 邮箱目录信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    /// 目录路径。
    pub path: FolderPath,
    /// 显示名。
    pub name: String,
    /// RFC 6154 特殊用途标记（若有）。
    pub special_use: Option<SpecialUse>,
    /// 层级分隔符（如 `/` 或 `.`）。
    pub delimiter: Option<char>,
    /// 是否可选取（排除 `\Noselect` 占位目录）。
    pub selectable: bool,
    /// 未读邮件数（若已同步）。
    pub unread_count: Option<u32>,
    /// 总邮件数（若已同步）。
    pub total_count: Option<u32>,
}

/// 邮件标记。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageFlag {
    /// `\Seen`
    Seen,
    /// `\Answered`
    Answered,
    /// `\Flagged`
    Flagged,
    /// `\Deleted`
    Deleted,
    /// `\Draft`
    Draft,
    /// 自定义关键字或扩展标记。
    Custom(String),
}

/// 邮件列表摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageSummary {
    /// 所属目录。
    pub folder: FolderPath,
    /// 目录内 UID。
    pub uid: MessageUid,
    /// RFC 5322 `Message-ID`。
    pub message_id: Option<MessageId>,
    /// 主题。
    pub subject: String,
    /// 发件人列表。
    pub from: Vec<EmailAddress>,
    /// 收件人列表。
    pub to: Vec<EmailAddress>,
    /// 邮件日期（RFC 3339 序列化）。
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub date: Option<OffsetDateTime>,
    /// 当前标记。
    pub flags: Vec<MessageFlag>,
    /// 是否包含附件。
    pub has_attachments: bool,
    /// 原始大小（字节）。
    pub size_bytes: u64,
    /// 预览片段。
    pub preview: Option<String>,
}

/// 已接收邮件的附件元信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentMeta {
    /// 附件文件名。
    pub filename: String,
    /// MIME Content-Type。
    pub content_type: String,
    /// 附件大小（字节）。
    pub size_bytes: u64,
    /// MIME Part 编号或定位符。
    pub part_id: String,
}

/// 已接收邮件的附件完整内容（仅按需懒加载返回，不落盘缓存到 SQLite）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentData {
    /// 附件元信息。
    pub meta: AttachmentMeta,
    /// 解码后的原始字节流。
    pub bytes: Vec<u8>,
}

/// 外发邮件 / 草稿的附件输入描述。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentInput {
    /// 本地文件路径（CLI Unix Socket 模式直接传入；HTTP 上传模式由 Daemon 解析 `upload_id` 填充）。
    #[serde(default)]
    pub path: PathBuf,
    /// Daemon 临时上传标识（WebUI / 远程 HTTP CLI 上传返回，发送完成后由 Daemon 自动删除）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upload_id: Option<String>,
    /// 可选覆盖文件名。
    pub filename: Option<String>,
    /// 可选显式 MIME 类型。
    pub content_type: Option<String>,
}

/// 邮件完整详情。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageDetail {
    /// 摘要信息。
    pub summary: MessageSummary,
    /// 抄送列表。
    pub cc: Vec<EmailAddress>,
    /// `In-Reply-To` 头。
    pub in_reply_to: Option<MessageId>,
    /// `References` 线程头列表。
    pub references: Vec<MessageId>,
    /// 纯文本正文。
    pub text_body: Option<String>,
    /// HTML 正文。
    pub html_body: Option<String>,
    /// 附件元信息列表。
    pub attachments: Vec<AttachmentMeta>,
}

/// 待保存草稿或待发送邮件的完整载荷。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutgoingMessage {
    /// 发件人（省略时使用账号默认邮箱）。
    pub from: Option<EmailAddress>,
    /// 主收件人。
    pub to: Vec<EmailAddress>,
    /// 抄送。
    pub cc: Vec<EmailAddress>,
    /// 密送。
    pub bcc: Vec<EmailAddress>,
    /// 主题。
    pub subject: String,
    /// 纯文本正文。
    pub text_body: Option<String>,
    /// HTML 正文。
    pub html_body: Option<String>,
    /// 回复目标的 `Message-ID`。
    pub in_reply_to: Option<MessageId>,
    /// 延续的线程 `References`。
    pub references: Vec<MessageId>,
    /// 附件列表。
    pub attachments: Vec<AttachmentInput>,
    /// 可选指定保存目录（对应 `--save-to <folder>`）。
    pub save_to: Option<FolderPath>,
}

/// Outbox 事务状态机。
///
/// 状态流转：`Queued -> Sending -> Sent -> ArchivedInSent`（或进入 `Failed`）。
/// 一旦到达 `Sent`，即使保存 `Sent` 目录失败，重试也只会补写远端目录，
/// 绝不重复执行 SMTP 发信。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum OutboxStatus {
    /// 已落盘等待 Worker 调度。
    Queued,
    /// 正在执行外发。
    Sending,
    /// 已成功通过传输层发出，待归档到 `Sent` / `--save-to` 目录。
    Sent,
    /// 已发出且已成功归档至目标目录（成功终态）。
    ArchivedInSent,
    /// 失败状态。
    Failed {
        /// 失败原因。
        reason: String,
        /// 是否允许重试。
        retryable: bool,
    },
}

impl OutboxStatus {
    /// 是否已到达不可再推进的终态。
    #[must_use]
    pub const fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::ArchivedInSent
                | Self::Failed {
                    retryable: false,
                    ..
                }
        )
    }
}

/// 目录增量同步游标。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncCursor {
    /// 所属目录。
    pub folder: FolderPath,
    /// 邮箱 `UIDVALIDITY`（变更时必须重建本地目录缓存）。
    pub uid_validity: UidValidity,
    /// 下一个待分配 UID。
    pub uid_next: MessageUid,
    /// 最高 `MODSEQ`（支持 `CONDSTORE` 时用于增量拉取变更）。
    pub highest_modseq: Option<ModSeq>,
}

/// 单次目录增量同步与对账结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncReport {
    /// 已同步目录。
    pub folder: FolderPath,
    /// 本次新增/更新的完整邮件列表。
    pub new_messages: Vec<MessageDetail>,
    /// 远端 `UIDVALIDITY` 是否发生变化（若为 `true`，调用方须先清空本地目录缓存再写入）。
    pub uid_validity_reset: bool,
    /// 同步完成后的最新游标。
    pub cursor: SyncCursor,
}

/// `IMAP IDLE`（或等价长连接推送）单次等待唤醒原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdleWakeup {
    /// 服务器推送了邮箱变更通知（应立即触发增量对账）。
    MailboxChanged,
    /// 到达超时窗口（正常轮转，可发送 `NOOP` 保活检测半开连接）。
    Timeout,
    /// 被外部命令或退出信号优雅打断（会话可继续复用，无需触发 `NOOP` 或退避）。
    Interrupted,
    /// 连接断开或后端暂不支持推送。
    Disconnected,
}
