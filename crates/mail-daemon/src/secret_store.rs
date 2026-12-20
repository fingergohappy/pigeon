//! 跨平台、无头 Linux 友好的凭证存储实现（[`MultiBackendSecretStore`]）。
//!
//! 桌面 Keyring（Secret Service / Keychain）在无头 Linux 服务器 / SSH 会话下往往不可用。
//! 这里统一实现 [`SecretStore`] trait，按每个账号配置支持 3 种零依赖安全来源：
//! 1. `Env`：读取环境变量；
//! 2. `File`：读取凭证文件，并在 Unix 下强制校验权限 `mode & 0o077 == 0`（拒绝 `0644` 等过宽文件）；
//! 3. `Command`：直接 `Command::new(program).args(args)` 执行（绝不经过 `sh -c`，杜绝命令注入），
//!    适合接入 `pass`、`systemd-creds decrypt` 或 `bw`。

use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::Path;
use std::process::Command;

use mail_core::{AccountId, MailError, SecretStore, SecretValue};

use crate::accounts_config::{AccountConfig, SecretSourceConfig};

/// 多来源跨平台凭证存储（仅存在于 `mail-daemon` 内部，绝不暴露给 CLI）。
#[derive(Debug, Default)]
pub struct MultiBackendSecretStore {
    sources: HashMap<AccountId, SecretSourceConfig>,
}

impl MultiBackendSecretStore {
    /// 根据账号配置表构建凭证来源映射。
    #[must_use]
    pub fn from_accounts(accounts: &[AccountConfig]) -> Self {
        let mut sources = HashMap::with_capacity(accounts.len());
        for acc in accounts {
            sources.insert(acc.id.clone(), acc.secret.clone());
        }
        Self { sources }
    }
}

impl SecretStore for MultiBackendSecretStore {
    fn get_secret(&self, account: &AccountId) -> Result<Option<SecretValue>, MailError> {
        let Some(source) = self.sources.get(account) else {
            return Ok(None);
        };

        match source {
            SecretSourceConfig::Env { var } => read_env_secret(account, var),
            SecretSourceConfig::File { path } => read_file_secret(account, path),
            SecretSourceConfig::Command { program, args } => {
                read_command_secret(account, program, args)
            }
            SecretSourceConfig::OAuth2 { token_file, .. } => {
                // 同步 SecretStore trait 仅读取当前 token；完整自动续期由 Daemon 启动处的 OAuthClient 负责。
                let token_set = mail_oauth::OAuthTokenSet::load_from_file(account, token_file)?;
                Ok(Some(token_set.access_token))
            }
        }
    }

    fn set_secret(&self, account: &AccountId, secret: &SecretValue) -> Result<(), MailError> {
        let Some(SecretSourceConfig::File { path }) = self.sources.get(account) else {
            return Err(MailError::InvalidInput {
                field: "secret",
                reason: "only `file` secret sources support write-back".to_owned(),
            });
        };
        write_file_secret(account, path, secret)
    }

    fn delete_secret(&self, account: &AccountId) -> Result<(), MailError> {
        let Some(SecretSourceConfig::File { path }) = self.sources.get(account) else {
            return Err(MailError::InvalidInput {
                field: "secret",
                reason: "only `file` secret sources support deletion".to_owned(),
            });
        };
        if path.exists() {
            fs::remove_file(path).map_err(|err| MailError::AuthFailed {
                account: account.clone(),
                reason: format!("failed to remove secret file `{}`: {err}", path.display()),
            })?;
        }
        Ok(())
    }
}

/// 从环境变量读取凭证；空值视为缺失。
fn read_env_secret(account: &AccountId, var: &str) -> Result<Option<SecretValue>, MailError> {
    match env::var(var) {
        Ok(val) => {
            let trimmed = val.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(SecretValue::new(trimmed.to_owned())))
            }
        }
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err(MailError::AuthFailed {
            account: account.clone(),
            reason: format!("environment variable `{var}` contains invalid UTF-8"),
        }),
    }
}

/// 从文件读取凭证，并在 Unix 系统上拒绝 group/other 可读写的过宽权限文件。
fn read_file_secret(account: &AccountId, path: &Path) -> Result<Option<SecretValue>, MailError> {
    if !path.exists() {
        return Ok(None);
    }
    enforce_private_file_mode(account, path)?;

    let raw = fs::read_to_string(path).map_err(|err| MailError::AuthFailed {
        account: account.clone(),
        reason: format!("failed to read secret file `{}`: {err}", path.display()),
    })?;
    let trimmed = raw.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
        return Ok(None);
    }
    Ok(Some(SecretValue::new(trimmed.to_owned())))
}

/// 以 `0600` 权限安全写入凭证文件（自动创建父目录）。
fn write_file_secret(
    account: &AccountId,
    path: &Path,
    secret: &SecretValue,
) -> Result<(), MailError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|err| MailError::AuthFailed {
            account: account.clone(),
            reason: format!("failed to create secret dir `{}`: {err}", parent.display()),
        })?;
    }
    fs::write(path, secret.expose()).map_err(|err| MailError::AuthFailed {
        account: account.clone(),
        reason: format!("failed to write secret file `{}`: {err}", path.display()),
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|err| {
            MailError::AuthFailed {
                account: account.clone(),
                reason: format!("failed to chmod 0600 on `{}`: {err}", path.display()),
            }
        })?;
    }
    Ok(())
}

/// 直接执行外部命令获取凭证（不经过 shell 解析，避免参数注入）。
fn read_command_secret(
    account: &AccountId,
    program: &str,
    args: &[String],
) -> Result<Option<SecretValue>, MailError> {
    let output =
        Command::new(program)
            .args(args)
            .output()
            .map_err(|err| MailError::AuthFailed {
                account: account.clone(),
                reason: format!("failed to run secret command `{program}`: {err}"),
            })?;
    if !output.status.success() {
        return Err(MailError::AuthFailed {
            account: account.clone(),
            reason: format!(
                "secret command `{program}` exited with status {}",
                output.status
            ),
        });
    }
    let stdout = String::from_utf8(output.stdout).map_err(|_| MailError::AuthFailed {
        account: account.clone(),
        reason: format!("secret command `{program}` output is not valid UTF-8"),
    })?;
    let trimmed = stdout.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(SecretValue::new(trimmed.to_owned())))
    }
}

/// Unix 权限护栏：若文件的 group/other 位有任何权限（如 `0644`），立刻拒绝读取。
#[cfg(unix)]
fn enforce_private_file_mode(account: &AccountId, path: &Path) -> Result<(), MailError> {
    use std::os::unix::fs::PermissionsExt;

    let mode = fs::metadata(path)
        .map_err(|err| MailError::AuthFailed {
            account: account.clone(),
            reason: format!("failed to stat secret file `{}`: {err}", path.display()),
        })?
        .permissions()
        .mode()
        & 0o777;

    if mode & 0o077 != 0 {
        return Err(MailError::AuthFailed {
            account: account.clone(),
            reason: format!(
                "secret file `{}` has insecure permissions {mode:04o}; expected 0600 or stricter",
                path.display()
            ),
        });
    }
    Ok(())
}

#[cfg(not(unix))]
fn enforce_private_file_mode(_account: &AccountId, _path: &Path) -> Result<(), MailError> {
    Ok(())
}
