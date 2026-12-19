//! 请求/响应信封与可序列化错误结构。

use mail_core::MailError;
use serde::{Deserialize, Serialize};

use crate::PROTOCOL_VERSION;
use crate::messages::{Request, Response};

/// CLI 发往 Daemon 的请求信封。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestEnvelope {
    /// 调用方分配的请求序号，用于关联并发响应。
    pub id: u64,
    /// 协议主版本号。
    pub protocol_version: u32,
    /// 具体请求载荷。
    pub request: Request,
}

impl RequestEnvelope {
    /// 使用当前 [`PROTOCOL_VERSION`] 构造请求信封。
    #[must_use]
    pub const fn new(id: u64, request: Request) -> Self {
        Self {
            id,
            protocol_version: PROTOCOL_VERSION,
            request,
        }
    }
}

/// Daemon 返回给 CLI 的响应信封。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResponseEnvelope {
    /// 对应的请求序号。
    pub id: u64,
    /// 协议主版本号。
    pub protocol_version: u32,
    /// 响应结果（成功载荷或结构化错误）。
    pub result: ResponseResult,
}

impl ResponseEnvelope {
    /// 构造成功响应信封。
    #[must_use]
    pub const fn ok(id: u64, data: Response) -> Self {
        Self {
            id,
            protocol_version: PROTOCOL_VERSION,
            result: ResponseResult::Ok { data },
        }
    }

    /// 构造失败响应信封。
    #[must_use]
    pub fn err(id: u64, error: impl Into<RpcError>) -> Self {
        Self {
            id,
            protocol_version: PROTOCOL_VERSION,
            result: ResponseResult::Err {
                error: error.into(),
            },
        }
    }
}

/// 带标签的 RPC 响应结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ResponseResult {
    /// 执行成功。
    Ok {
        /// 响应数据载荷。
        data: Response,
    },
    /// 执行失败。
    Err {
        /// 结构化错误详情。
        error: RpcError,
    },
}

/// 跨 IPC 传输的结构化错误。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpcError {
    /// 稳定全大写错误码。
    pub code: String,
    /// 面向人类/Agent 的错误描述。
    pub message: String,
    /// 对应的 CLI 语义化退出码。
    pub exit_code: u8,
    /// 调用方是否可安全重试。
    pub retryable: bool,
}

impl From<&MailError> for RpcError {
    fn from(err: &MailError) -> Self {
        Self {
            code: err.error_code().to_owned(),
            message: err.to_string(),
            exit_code: err.exit_code(),
            retryable: err.is_retryable(),
        }
    }
}

impl From<MailError> for RpcError {
    fn from(err: MailError) -> Self {
        Self::from(&err)
    }
}
