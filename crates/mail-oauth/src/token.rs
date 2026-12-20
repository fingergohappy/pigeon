//! `OAuth2` Token 持久化（强制 `0600` 权限）、过期判断与 `XOAUTH2` SASL 载荷构造。

use std::fs;
use std::path::Path;

use mail_core::{AccountId, MailError, SecretValue};
use serde::{Deserialize, Serialize};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};

/// 持久化在受限文件中的 JSON 形态（内部辅助结构，避免给 `SecretValue` 派生 `Serialize`）。
#[derive(Debug, Serialize, Deserialize)]
struct DiskTokenFile {
    access_token: String,
    refresh_token: Option<String>,
    expires_at: String,
}

/// 运行期持有的 `OAuth2` Token 集合（明文统一包在脱敏 [`SecretValue`] 内）。
#[derive(Debug, Clone)]
pub struct OAuthTokenSet {
    /// 短期访问令牌（Google 通常 1 小时过期）。
    pub access_token: SecretValue,
    /// 长期刷新令牌（用于无头后台静默续期）。
    pub refresh_token: Option<SecretValue>,
    /// `access_token` 过期时间（UTC）。
    pub expires_at: OffsetDateTime,
}

impl OAuthTokenSet {
    /// 判断 `access_token` 是否已过期或即将在 `skew` 窗口内过期。
    #[must_use]
    pub fn is_expired(&self, skew: Duration) -> bool {
        OffsetDateTime::now_utc() + skew >= self.expires_at
    }

    /// 从受限磁盘文件读取 Token（Unix 下强制校验 `mode & 0o077 == 0`）。
    pub fn load_from_file(account: &AccountId, path: &Path) -> Result<Self, MailError> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let mode = fs::metadata(path)
                .map_err(|err| MailError::AuthFailed {
                    account: account.clone(),
                    reason: format!("failed to stat token file `{}`: {err}", path.display()),
                })?
                .permissions()
                .mode()
                & 0o777;
            if mode & 0o077 != 0 {
                return Err(MailError::AuthFailed {
                    account: account.clone(),
                    reason: format!(
                        "token file `{}` has insecure permissions {mode:04o}; expected 0600",
                        path.display()
                    ),
                });
            }
        }

        let raw = fs::read_to_string(path).map_err(|err| MailError::AuthFailed {
            account: account.clone(),
            reason: format!("failed to read token file `{}`: {err}", path.display()),
        })?;
        let parsed: DiskTokenFile =
            serde_json::from_str(&raw).map_err(|err| MailError::AuthFailed {
                account: account.clone(),
                reason: format!("invalid token JSON `{}`: {err}", path.display()),
            })?;
        let expires_at = OffsetDateTime::parse(&parsed.expires_at, &Rfc3339).map_err(|err| {
            MailError::AuthFailed {
                account: account.clone(),
                reason: format!("invalid token expires_at: {err}"),
            }
        })?;

        Ok(Self {
            access_token: SecretValue::new(parsed.access_token),
            refresh_token: parsed.refresh_token.map(SecretValue::new),
            expires_at,
        })
    }

    /// 以原子替换 + `0600` 权限将 Token 安全写回磁盘。
    pub fn save_to_file(&self, path: &Path) -> Result<(), MailError> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|err| MailError::StorageError {
                reason: format!("failed to create token dir `{}`: {err}", parent.display()),
            })?;
        }
        let expires_at = self
            .expires_at
            .format(&Rfc3339)
            .map_err(|err| MailError::Internal(format!("failed to format expires_at: {err}")))?;
        let disk = DiskTokenFile {
            access_token: self.access_token.expose().to_owned(),
            refresh_token: self.refresh_token.as_ref().map(|s| s.expose().to_owned()),
            expires_at,
        };
        let content = serde_json::to_string_pretty(&disk)
            .map_err(|err| MailError::Internal(format!("failed to serialize token set: {err}")))?;

        let tmp_path = path.with_extension("tmp");
        fs::write(&tmp_path, content).map_err(|err| MailError::StorageError {
            reason: format!("failed to write temp token file: {err}"),
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600)).map_err(|err| {
                MailError::StorageError {
                    reason: format!("failed to chmod 0600 on token file: {err}"),
                }
            })?;
        }
        fs::rename(&tmp_path, path).map_err(|err| MailError::StorageError {
            reason: format!("failed to atomically replace token file: {err}"),
        })?;
        Ok(())
    }
}

/// 构造 Google / Microsoft IMAP & SMTP 通用的原始 `XOAUTH2` SASL 认证字符串：
/// `user=<username>\x01auth=Bearer <access_token>\x01\x01`。
#[must_use]
pub fn build_xoauth2_payload(username: &str, access_token: &SecretValue) -> String {
    format!(
        "user={username}\x01auth=Bearer {}\x01\x01",
        access_token.expose()
    )
}
