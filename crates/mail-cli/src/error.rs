//! 极薄 CLI 客户端错误体系与 JSON/退出码映射。

use mail_core::MailError;
use mail_protocol::{CodecError, RpcError};
use serde_json::{Value, json};
use thiserror::Error;

/// `mail-cli` 统一错误类型。
#[derive(Debug, Error)]
pub enum CliError {
    /// 本地校验或连接前错误。
    #[error("{0}")]
    Local(#[from] MailError),

    /// Daemon 返回的结构化 RPC 错误。
    #[error("{}: {}", .0.code, .0.message)]
    Rpc(RpcError),

    /// NDJSON 编解码失败。
    #[error("protocol codec error: {0}")]
    Codec(#[from] CodecError),

    /// 本地 IO 错误（如读写 Socket 或输出流）。
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

impl CliError {
    /// 映射为语义化进程退出码。
    #[must_use]
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Local(err) => err.exit_code(),
            Self::Rpc(err) => err.exit_code,
            Self::Codec(_) => 5,
            Self::Io(_) => 1,
        }
    }

    /// 映射为稳定全大写错误码。
    #[must_use]
    pub fn error_code(&self) -> &str {
        match self {
            Self::Local(err) => err.error_code(),
            Self::Rpc(err) => &err.code,
            Self::Codec(_) => "PROTOCOL_CODEC_ERROR",
            Self::Io(_) => "IO_ERROR",
        }
    }

    /// 指示错误是否可重试。
    #[must_use]
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Local(err) => err.is_retryable(),
            Self::Rpc(err) => err.retryable,
            Self::Codec(_) | Self::Io(_) => false,
        }
    }

    /// 生成适合 `--json` 模式写入 `stderr` 的结构化错误 JSON。
    #[must_use]
    pub fn to_json_value(&self) -> Value {
        json!({
            "error": {
                "code": self.error_code(),
                "message": self.to_string(),
                "exit_code": self.exit_code(),
                "retryable": self.is_retryable(),
            }
        })
    }
}
