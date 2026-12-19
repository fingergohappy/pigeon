//! CLI ↔ Daemon NDJSON 编解码器与帧大小护栏。

use serde::Serialize;
use serde::de::DeserializeOwned;
use thiserror::Error;

use crate::MAX_FRAME_BYTES;

/// 单帧编解码错误。
#[derive(Debug, Error)]
pub enum CodecError {
    /// 编码或待解码的帧超过 [`MAX_FRAME_BYTES`]。
    #[error("frame size {size} bytes exceeds maximum {max} bytes")]
    FrameTooLarge {
        /// 实际字节数。
        size: usize,
        /// 允许的最大字节数。
        max: usize,
    },

    /// JSON 序列化/反序列化失败（含领域不变量校验失败）。
    #[error("invalid json frame: {0}")]
    InvalidJson(#[from] serde_json::Error),

    /// 收到空行或仅包含空白字符的帧。
    #[error("empty frame")]
    EmptyFrame,
}

/// 将任意可序列化消息编码为单行 NDJSON（末尾附带 `\n`）。
///
/// 若结果（含换行符）超过 [`MAX_FRAME_BYTES`]，则返回 [`CodecError::FrameTooLarge`]。
pub fn encode_line<T: Serialize>(value: &T) -> Result<Vec<u8>, CodecError> {
    // `serde_json::to_vec` 输出紧凑单行 JSON，天然不包含未转义换行符。
    let mut buf = serde_json::to_vec(value)?;
    // 提前把即将追加的 `\n`（1 字节）算进总长度；`saturating_add` 防止极值溢出。
    let frame_len = buf.len().saturating_add(1);
    if frame_len > MAX_FRAME_BYTES {
        return Err(CodecError::FrameTooLarge {
            size: frame_len,
            max: MAX_FRAME_BYTES,
        });
    }
    buf.push(b'\n');
    Ok(buf)
}

/// 从单行 NDJSON 字节切片解码消息。
///
/// 允许末尾携带 `\n` 或 `\r\n`；拒绝超长帧与空帧。
pub fn decode_line<T: DeserializeOwned>(line: &[u8]) -> Result<T, CodecError> {
    // 先检查字节长度再解析 JSON，避免异常大包把内存和 CPU 吃满。
    if line.len() > MAX_FRAME_BYTES {
        return Err(CodecError::FrameTooLarge {
            size: line.len(),
            max: MAX_FRAME_BYTES,
        });
    }
    let trimmed = strip_line_ending(line);
    // 空行或纯空白行直接视为无效帧，给出清晰的 `EmptyFrame` 错误。
    if trimmed.is_empty() || trimmed.iter().all(u8::is_ascii_whitespace) {
        return Err(CodecError::EmptyFrame);
    }
    // 反序列化时会自动触发 `mail-core` 里 Newtype 的 `TryFrom` 领域校验。
    Ok(serde_json::from_slice(trimmed)?)
}

/// 剥离行尾的 `\n` 或 `\r\n`（兼容不同客户端换行风格），保留正文内容不变。
fn strip_line_ending(mut bytes: &[u8]) -> &[u8] {
    if let Some(rest) = bytes.strip_suffix(b"\n") {
        bytes = rest;
    }
    if let Some(rest) = bytes.strip_suffix(b"\r") {
        bytes = rest;
    }
    bytes
}
