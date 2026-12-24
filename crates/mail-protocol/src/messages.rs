//! CLI ↔ Daemon 编译期共享的强类型请求与响应消息。

use std::path::PathBuf;

use mail_core::{
    AccountId, AccountSummary, EmailAddress, Folder, FolderPath, IdempotencyKey, MessageDetail,
    MessageSummary, MessageUid, OutboxId, OutboxStatus, OutgoingMessage, ProtocolKind,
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
    /// 按需懒加载附件并保存到本地路径（仅限本机 Unix Socket CLI 使用；HTTP 端请走 `GET /api/attachments`）。
    SaveAttachment {
        /// 目标账号。
        account: AccountId,
        /// 所在目录。
        folder: FolderPath,
        /// 邮件 UID。
        uid: MessageUid,
        /// 附件分片编号（`part_id`）。
        part_id: String,
        /// 本地目标文件或目录路径。
        dest_path: PathBuf,
    },
    /// 原位写入标准草稿（带 `\Draft \Seen` 标记）。
    SaveDraft {
        /// 目标账号。
        account: AccountId,
        /// 可选覆盖目录（缺省时由 RFC 6154 自动发现 `\Drafts`）。
        folder: Option<FolderPath>,
        /// 可选需要替换删除的旧草稿 UID（保存新草稿成功后自动移除旧版本）。
        #[serde(default)]
        replace_uid: Option<MessageUid>,
        /// 草稿内容。
        message: Box<OutgoingMessage>,
    },
    /// 永久删除指定目录中的单封邮件（主要用于丢弃或替换草稿）。
    DeleteMessage {
        /// 目标账号。
        account: AccountId,
        /// 所在目录。
        folder: FolderPath,
        /// 邮件 UID。
        uid: MessageUid,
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
    /// 更新单封邮件标记（如已读 `\Seen` / 星标 `\Flagged`）。
    SetFlags {
        /// 目标账号。
        account: AccountId,
        /// 所在目录。
        folder: FolderPath,
        /// 邮件 UID。
        uid: MessageUid,
        /// 是否标为已读（`None` 表示不修改）。
        #[serde(default)]
        seen: Option<bool>,
        /// 是否加星标（`None` 表示不修改）。
        #[serde(default)]
        flagged: Option<bool>,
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
    /// 新增或更新邮箱账号并热加载其 `AccountActor`（密码写入独立 `0600` 文件）。
    UpsertAccount {
        /// 账号唯一标识。
        id: AccountId,
        /// 显示名称。
        display_name: String,
        /// 邮箱地址。
        email: EmailAddress,
        /// 协议类型。
        protocol: ProtocolKind,
        /// IMAP 主机名。
        #[serde(default)]
        imap_host: Option<String>,
        /// IMAP 端口。
        #[serde(default)]
        imap_port: Option<u16>,
        /// 是否启用隐式 TLS。
        #[serde(default)]
        imap_tls: Option<bool>,
        /// 可选 IMAP 登录用户名。
        #[serde(default)]
        imap_username: Option<String>,
        /// SMTP 主机名。
        #[serde(default)]
        smtp_host: Option<String>,
        /// SMTP 端口。
        #[serde(default)]
        smtp_port: Option<u16>,
        /// SMTP 安全模式（`implicit_tls` / `start_tls` / `plaintext`）。
        #[serde(default)]
        smtp_security: Option<String>,
        /// 可选 SMTP 登录用户名。
        #[serde(default)]
        smtp_username: Option<String>,
        /// JMAP 服务根地址。
        #[serde(default)]
        jmap_server_url: Option<String>,
        /// 密码 / 应用专用密码 / 授权码 / JMAP Token（更新时省略则保留现有凭证）。
        #[serde(default)]
        secret: Option<String>,
        /// 启动时是否自动同步最近收件箱。
        #[serde(default)]
        sync_on_start: Option<bool>,
        /// 可选单账号代理 URL（支持 `http://` / `socks5://` / `socks5h://`；传空串可清除，省略则保持原值）。
        #[serde(default)]
        proxy: Option<String>,
    },
    /// 仅更新账号显示名称 / 备注（不重建连接，秒级同步至 SQLite 与 `config.toml`）。
    RenameAccount {
        /// 目标账号 ID。
        account: AccountId,
        /// 新的显示名称 / 备注。
        display_name: String,
    },
    /// 移除指定邮箱账号并热停止其后台 `AccountActor`。
    DeleteAccount {
        /// 目标账号 ID。
        account: AccountId,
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
    /// 附件已按需拉取并保存到本机路径。
    AttachmentSaved {
        /// 实际保存路径。
        path: PathBuf,
        /// 附件文件名。
        filename: String,
        /// MIME Content-Type。
        content_type: String,
        /// 字节大小。
        size_bytes: u64,
    },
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
    /// 邮件标记已更新。
    FlagsUpdated {
        /// 所在目录。
        folder: FolderPath,
        /// 邮件 UID。
        uid: MessageUid,
    },
    /// 邮件已永久删除。
    MessageDeleted {
        /// 所在目录。
        folder: FolderPath,
        /// 邮件 UID。
        uid: MessageUid,
    },
    /// Outbox 发信队列列表。
    Outbox(Vec<OutboxItem>),
    /// 账号已新增或更新并完成热加载。
    AccountSaved(AccountSummary),
    /// 账号已移除。
    AccountDeleted {
        /// 被移除的账号 ID。
        account: AccountId,
    },
}
