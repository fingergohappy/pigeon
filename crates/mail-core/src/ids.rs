//! 强类型 Newtype 标识符、邮箱地址校验与凭证封装。
//!
//! 设计原则：
//! - 将校验收口到构造函数与 `TryFrom`，并通过 `#[serde(try_from = ..., into = ...)]`
//!   保证跨 IPC 反序列化的数据同样满足领域不变量（Parse, don't validate）。
//! - `MessageUid` 与 `UidValidity` 基于 [`NonZeroU32`]，利用 Rust niche 优化使
//!   `Option<MessageUid>` 与 `MessageUid` 等大（4 字节）。
//! - [`SecretValue`] 刻意不实现 `Serialize` / `Display`，且自定义脱敏 `Debug`，
//!   从类型层面降低凭证意外泄漏风险。

use std::fmt;
use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};

use crate::error::MailError;

/// 校验字符串标识符非空且不含危险控制字符（CR/LF/NUL）。
///
/// 统一收口在这里，避免每个标识符类型重复写校验分支，也防止换行符注入邮件头或 IPC 行协议。
fn validate_non_empty_no_ctrl(field: &'static str, raw: &str) -> Result<String, MailError> {
    // 拒绝空串以及纯空格/制表符等全空白内容。
    if raw.trim().is_empty() {
        return Err(MailError::InvalidInput {
            field,
            reason: "must not be empty or whitespace-only".to_owned(),
        });
    }
    // 拒绝 \r、\n、\0：既防邮件头注入，也防破坏 NDJSON 的“一行一帧”边界。
    if raw.contains(['\r', '\n', '\0']) {
        return Err(MailError::InvalidInput {
            field,
            reason: "must not contain control characters (CR, LF, NUL)".to_owned(),
        });
    }
    Ok(raw.to_owned())
}

/// 声明式宏：批量生成“包着私有 `String` 的强类型 ID”。
///
/// 传入类型名 `$name`（如 `AccountId`）和报错字段名 `$field`（如 `"account_id"`），
/// 编译期会自动展开出带校验、序列化/反序列化、`Display` 等完整能力的 Newtype。
macro_rules! string_id_newtype {
    ($(#[$meta:meta])* $name:ident, $field:literal) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            /// 构造并校验字符串标识符（拒绝空/全空白及 CR/LF/NUL）。
            pub fn new(raw: impl AsRef<str>) -> Result<Self, MailError> {
                validate_non_empty_no_ctrl($field, raw.as_ref()).map(Self)
            }

            /// 返回底层字符串切片。
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = MailError;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

string_id_newtype!(
    /// 邮箱账号唯一标识。
    AccountId,
    "account_id"
);
string_id_newtype!(
    /// 远端或本地邮箱文件夹路径（如 `INBOX`、`Drafts`）。
    FolderPath,
    "folder_path"
);
string_id_newtype!(
    /// RFC 5322 `Message-ID` 标识符。
    MessageId,
    "message_id"
);
string_id_newtype!(
    /// 发信 / 群发请求的幂等键。
    IdempotencyKey,
    "idempotency_key"
);

/// 邮件 UID（IMAP RFC 3501 规定为非零 32 位无符号整数）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MessageUid(NonZeroU32);

impl MessageUid {
    /// 从原始 `u32` 构造 UID；若为 `0` 则返回 [`MailError::InvalidInput`]。
    pub fn new(raw: u32) -> Result<Self, MailError> {
        NonZeroU32::new(raw)
            .map(Self)
            .ok_or_else(|| MailError::InvalidInput {
                field: "message_uid",
                reason: "must be non-zero".to_owned(),
            })
    }

    /// 返回底层非零 `u32` 值。
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

impl fmt::Display for MessageUid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// 邮箱目录 `UIDVALIDITY`（非零 32 位无符号整数）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UidValidity(NonZeroU32);

impl UidValidity {
    /// 从原始 `u32` 构造 `UIDVALIDITY`；若为 `0` 则返回 [`MailError::InvalidInput`]。
    pub fn new(raw: u32) -> Result<Self, MailError> {
        NonZeroU32::new(raw)
            .map(Self)
            .ok_or_else(|| MailError::InvalidInput {
                field: "uid_validity",
                reason: "must be non-zero".to_owned(),
            })
    }

    /// 返回底层非零 `u32` 值。
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

impl fmt::Display for UidValidity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// IMAP `CONDSTORE`（RFC 7162）修正序列号。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct ModSeq(u64);

impl ModSeq {
    /// 构造 `ModSeq`。
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// 返回底层 `u64` 值。
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl fmt::Display for ModSeq {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// 本地 Outbox 发信任务主键。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct OutboxId(i64);

impl OutboxId {
    /// 构造 `OutboxId`。
    #[must_use]
    pub const fn new(raw: i64) -> Self {
        Self(raw)
    }

    /// 返回底层 `i64` 值。
    #[must_use]
    pub const fn get(self) -> i64 {
        self.0
    }
}

impl fmt::Display for OutboxId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct RawEmailAddress {
    name: Option<String>,
    address: String,
}

/// 经基础安全校验的邮箱地址（防空值与邮件头 CRLF 注入）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "RawEmailAddress", into = "RawEmailAddress")]
pub struct EmailAddress {
    name: Option<String>,
    address: String,
}

impl EmailAddress {
    /// 构造并校验邮箱地址。
    ///
    /// - `address` 必须恰好包含一个 `@`，且 local 与 domain 均非空，不含空白或控制字符。
    /// - `name` 若存在，则不允许包含 CR/LF/NUL。
    pub fn new(name: Option<String>, address: impl AsRef<str>) -> Result<Self, MailError> {
        // 第 1 步：邮箱地址本身不能为空，也不能包含 CR/LF/NUL。
        let addr = validate_non_empty_no_ctrl("email.address", address.as_ref())?;
        // 第 2 步：禁止任何空白字符（如误把显示名和地址混在一起）。
        if addr.chars().any(char::is_whitespace) {
            return Err(MailError::InvalidInput {
                field: "email.address",
                reason: "must not contain whitespace".to_owned(),
            });
        }
        // 第 3 步：按 `@` 切分，确保恰好出现一次且左右两段（local / domain）都非空。
        let mut parts = addr.split('@');
        let local = parts.next().unwrap_or_default();
        let domain = parts.next().unwrap_or_default();
        // `parts.next().is_some()` 为 true 表示存在第二个 `@`，属于非法格式。
        if local.is_empty() || domain.is_empty() || parts.next().is_some() {
            return Err(MailError::InvalidInput {
                field: "email.address",
                reason: "must have exactly one `@` with non-empty local and domain parts"
                    .to_owned(),
            });
        }

        // 第 4 步：校验可选显示名，拦截 CRLF 注入，并把纯空白显示名归一化为 `None`。
        let validated_name = match name {
            Some(raw_name) => {
                if raw_name.contains(['\r', '\n', '\0']) {
                    return Err(MailError::InvalidInput {
                        field: "email.name",
                        reason: "must not contain control characters (CR, LF, NUL)".to_owned(),
                    });
                }
                let trimmed = raw_name.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_owned())
                }
            }
            None => None,
        };

        Ok(Self {
            name: validated_name,
            address: addr,
        })
    }

    /// 便捷构造无显示名的邮箱地址。
    pub fn address_only(address: impl AsRef<str>) -> Result<Self, MailError> {
        Self::new(None, address)
    }

    /// 返回可选显示名。
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// 返回邮箱地址本身（不含显示名）。
    #[must_use]
    pub fn address(&self) -> &str {
        &self.address
    }
}

impl TryFrom<RawEmailAddress> for EmailAddress {
    type Error = MailError;

    fn try_from(raw: RawEmailAddress) -> Result<Self, Self::Error> {
        Self::new(raw.name, raw.address)
    }
}

impl From<EmailAddress> for RawEmailAddress {
    fn from(value: EmailAddress) -> Self {
        Self {
            name: value.name,
            address: value.address,
        }
    }
}

impl fmt::Display for EmailAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.name {
            Some(name) => write!(f, "{name} <{}>", self.address),
            None => f.write_str(&self.address),
        }
    }
}

/// 敏感凭证容器（密码、OAuth2 Token 等）。
///
/// 刻意不实现 `Serialize` 与 `Display`，防止凭证经由 IPC 或日志意外外泄；
/// `Debug` 始终输出脱敏占位符 `SecretValue("[REDACTED]")`。
#[derive(Clone, PartialEq, Eq)]
pub struct SecretValue(String);

impl SecretValue {
    /// 封装敏感字符串。
    #[must_use]
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// 显式读取明文凭证，仅在认证边界处调用。
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretValue(\"[REDACTED]\")")
    }
}
