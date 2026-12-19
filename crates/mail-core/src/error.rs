//! 统一领域错误体系与 CLI 语义化退出码映射。

use thiserror::Error;

use crate::ids::{AccountId, FolderPath, MessageUid};

/// Pigeon 核心领域错误。
///
/// 通过 `thiserror` 派生 `Display` 与 `Error`，同时提供稳定的机器可读错误码
/// （[`Self::error_code`]）与语义化进程退出码（[`Self::exit_code`]），
/// 方便 AI Agent 和脚本直接按退出码分支处理。
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MailError {
    /// 输入参数不合法（如空 ID、非法邮箱地址、CRLF 注入字符等）。
    #[error("invalid input for `{field}`: {reason}")]
    InvalidInput {
        /// 校验失败的字段名。
        field: &'static str,
        /// 失败原因。
        reason: String,
    },

    /// 指定账号不存在。
    #[error("account not found: {0}")]
    AccountNotFound(AccountId),

    /// 指定文件夹不存在。
    #[error("folder not found: {0}")]
    FolderNotFound(FolderPath),

    /// 指定邮件不存在。
    #[error("message not found: folder={folder}, uid={uid}")]
    MessageNotFound {
        /// 邮件所在文件夹。
        folder: FolderPath,
        /// 邮件 UID。
        uid: MessageUid,
    },

    /// 认证失败（App Password 错误、OAuth2 过期且刷新失败等）。
    #[error("authentication failed for account `{account}`: {reason}")]
    AuthFailed {
        /// 认证失败的账号。
        account: AccountId,
        /// 失败原因。
        reason: String,
    },

    /// 网络连接失败或超时。
    #[error("connection failed: {reason}")]
    ConnectionFailed {
        /// 失败原因。
        reason: String,
    },

    /// 远端协议错误（IMAP/SMTP/JMAP 响应异常）。
    #[error("{protocol} protocol error: {reason}")]
    ProtocolError {
        /// 协议名称（如 `"imap"`, `"smtp"`, `"jmap"`）。
        protocol: &'static str,
        /// 错误详情。
        reason: String,
    },

    /// 本地存储错误（SQLite / FTS5 / 迁移失败）。
    #[error("storage error: {reason}")]
    StorageError {
        /// 错误详情。
        reason: String,
    },

    /// Daemon 不可用（未启动或 Socket 无法连接）。
    #[error("daemon unavailable at `{socket_path}`: {reason}")]
    DaemonUnavailable {
        /// Unix Domain Socket 路径。
        socket_path: String,
        /// 错误详情。
        reason: String,
    },

    /// 状态冲突（如幂等键重复但载荷不同、并发状态迁移非法）。
    #[error("conflict: {reason}")]
    Conflict {
        /// 冲突详情。
        reason: String,
    },

    /// 兜底内部错误。
    #[error("internal error: {0}")]
    Internal(String),
}

impl MailError {
    /// 映射为稳定的 CLI 语义化退出码：
    /// - `1`: 内部错误
    /// - `2`: 输入错误
    /// - `3`: 认证失败
    /// - `4`: 资源未找到
    /// - `5`: 网络或协议错误
    /// - `6`: Daemon 不可用
    /// - `7`: 存储或冲突错误
    #[must_use]
    pub const fn exit_code(&self) -> u8 {
        match self {
            Self::Internal(_) => 1,
            Self::InvalidInput { .. } => 2,
            Self::AuthFailed { .. } => 3,
            Self::AccountNotFound(_) | Self::FolderNotFound(_) | Self::MessageNotFound { .. } => 4,
            Self::ConnectionFailed { .. } | Self::ProtocolError { .. } => 5,
            Self::DaemonUnavailable { .. } => 6,
            Self::StorageError { .. } | Self::Conflict { .. } => 7,
        }
    }

    /// 映射为全大写稳定错误码，供 JSON 输出与 IPC 传输使用。
    #[must_use]
    pub const fn error_code(&self) -> &'static str {
        match self {
            Self::InvalidInput { .. } => "INVALID_INPUT",
            Self::AccountNotFound(_) => "ACCOUNT_NOT_FOUND",
            Self::FolderNotFound(_) => "FOLDER_NOT_FOUND",
            Self::MessageNotFound { .. } => "MESSAGE_NOT_FOUND",
            Self::AuthFailed { .. } => "AUTH_FAILED",
            Self::ConnectionFailed { .. } => "CONNECTION_FAILED",
            Self::ProtocolError { .. } => "PROTOCOL_ERROR",
            Self::StorageError { .. } => "STORAGE_ERROR",
            Self::DaemonUnavailable { .. } => "DAEMON_UNAVAILABLE",
            Self::Conflict { .. } => "CONFLICT",
            Self::Internal(_) => "INTERNAL_ERROR",
        }
    }

    /// 指示该错误是否适合由调用方或 Outbox Worker 自动重试。
    #[must_use]
    pub const fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::ConnectionFailed { .. } | Self::DaemonUnavailable { .. }
        )
    }
}
