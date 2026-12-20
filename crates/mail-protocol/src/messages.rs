//! CLI ↔ Daemon 编译期共享的强类型请求与响应消息。

use mail_core::{
    AccountId, AccountSummary, EmailAddress, Folder, FolderPath, IdempotencyKey, MessageDetail,
    MessageSummary, MessageUid, OutboxId, OutboxStatus, OutgoingMessage,
};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

/// 经由 IPC 返回的单条 Outbox 发信记录摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboxItem {
    /// Outbox 主键。
    pub id: OutboxId,
    /// 发信账号标识。
    pub account: AccountId,
    /// 幂等键。
    pub idempotency_key: IdempotencyKey,
    /// 当前状态。
    pub status: OutboxStatus,
    /// 邮件主题。
    pub subject: String,
    /// 主收件人列表。
    pub to: Vec<EmailAddress>,
    /// 已尝试次数。
    pub attempts: u32,
    /// 创建时间（RFC 3339）。
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// 最后更新时间（RFC 3339）。
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

/// 账号运行时连接状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountConnectionState {
    /// 未连接。
    Disconnected,
    /// 正在建立连接或认证。
    Connecting,
    /// 已连接并处于空闲/监听中（如 `IMAP IDLE`）。
    Idle,
    /// 正在执行同步或命令。
    Syncing,
    /// 连接异常，等待退避重连。
    Error,
}

/// 单个账号的运行时状态快照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRuntimeStatus {
    /// 账号标识。
    pub account: AccountId,
    /// 当前连接状态。
    pub state: AccountConnectionState,
    /// 可选错误摘要。
    pub last_error: Option<String>,
}

/// Daemon 整体运行状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonStatus {
    /// Daemon 进程 PID。
    pub pid: u32,
    /// 运行时长（秒）。
    pub uptime_secs: u64,
    /// 监听的 Unix Domain Socket 路径。
    pub socket_path: String,
    /// 各账号运行时状态。
    pub accounts: Vec<AccountRuntimeStatus>,
}

/// CLI 发往 Daemon 的命令请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
pub enum Request {
    /// 活性探测。
    Ping,
    /// 查询 Daemon 与账号运行状态。
    Status,
    /// 请求 Daemon 优雅退出。
    Shutdown,
    /// 订阅实时事件流（可按账号过滤）。
    Watch {
        /// 若为 `None`，订阅全部账号事件。
        account: Option<AccountId>,
    },
    /// 列出所有已配置账号。
    ListAccounts,
    /// 列出指定账号的目录。
    ListFolders {
        /// 目标账号。
        account: AccountId,
    },
    /// 列出指定目录的邮件摘要。
    ListMessages {
        /// 目标账号。
        account: AccountId,
        /// 目标目录。
        folder: FolderPath,
        /// 返回条数上限。
        limit: u32,
        /// 偏移量。
        offset: u32,
    },
    /// 读取单封邮件完整详情。
    ReadMessage {
        /// 目标账号。
        account: AccountId,
        /// 目标目录。
        folder: FolderPath,
        /// 邮件 UID。
        uid: MessageUid,
    },
    /// 原位写入标准草稿（带 `\Draft \Seen` 标记）。
    SaveDraft {
        /// 目标账号。
        account: AccountId,
        /// 可选覆盖目录（缺省时由 RFC 6154 自动发现 `\Drafts`）。
        folder: Option<FolderPath>,
        /// 草稿内容。
        message: Box<OutgoingMessage>,
    },
    /// 将发信任务提交到 Outbox（强制携带幂等键防重发）。
    SendMessage {
        /// 发信账号。
        account: AccountId,
        /// 幂等键。
        idempotency_key: IdempotencyKey,
        /// 邮件内容。
        message: Box<OutgoingMessage>,
    },
    /// 将邮件移动到目标目录。
    MoveMessage {
        /// 目标账号。
        account: AccountId,
        /// 源目录。
        from: FolderPath,
        /// 邮件 UID。
        uid: MessageUid,
        /// 目标目录。
        to: FolderPath,
    },
    /// 搜索指定账号的邮件（默认查本地 `FTS5` 缓存；`remote = true` 时走远端服务端搜索）。
    SearchMessages {
        /// 目标账号。
        account: AccountId,
        /// 查询表达式（远端 Gmail IMAP 支持 `X-GM-RAW` 语法）。
        query: String,
        /// 返回条数上限。
        limit: u32,
        /// 为 `true` 时调用远端服务端搜索；为 `false` 时搜索本地 `FTS5` 缓存。
        #[serde(default)]
        remote: bool,
        /// 远端搜索指定目录；省略时优先选用 `SpecialUse::All`（如 Gmail 所有邮件），否则回退 `INBOX`。
        #[serde(default)]
        folder: Option<FolderPath>,
    },
    /// 查询本地 Outbox 发信队列状态。
    ListOutbox {
        /// 为 `true` 时仅返回待处理记录（`queued`/`sending`/`sent`/可重试 `failed`）。
        pending_only: bool,
        /// 返回条数上限。
        limit: u32,
    },
}

/// Daemon 返回的强类型业务响应。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload", rename_all = "snake_case")]
pub enum Response {
    /// `Ping` 响应。
    Pong {
        /// Daemon 进程 PID。
        pid: u32,
        /// 协议版本号。
        protocol_version: u32,
    },
    /// `Status` 响应。
    Status(DaemonStatus),
    /// `Shutdown` 确认。
    ShutdownAck,
    /// `Watch` 订阅已建立。
    WatchStarted {
        /// 若按账号过滤则返回账号 ID。
        account: Option<AccountId>,
    },
    /// 账号列表。
    Accounts(Vec<AccountSummary>),
    /// 目录列表。
    Folders(Vec<Folder>),
    /// 邮件摘要列表。
    Messages(Vec<MessageSummary>),
    /// 单封邮件详情。
    Message(Box<MessageDetail>),
    /// 草稿已保存。
    DraftSaved {
        /// 实际写入的目录。
        folder: FolderPath,
        /// 新草稿 UID。
        uid: MessageUid,
    },
    /// 发信任务已落盘 Outbox。
    SendQueued {
        /// Outbox 主键。
        outbox_id: OutboxId,
        /// 幂等键回显。
        idempotency_key: IdempotencyKey,
        /// 当前 Outbox 状态。
        status: OutboxStatus,
    },
    /// 邮件已移动。
    MessageMoved {
        /// 源目录。
        from: FolderPath,
        /// 目标目录。
        to: FolderPath,
        /// 远端返回的新 UID（若协议支持 `UIDPLUS` / `MOVE`）。
        new_uid: Option<MessageUid>,
    },
    /// Outbox 发信队列列表。
    Outbox(Vec<OutboxItem>),
}
