//! CLI 传输目标配置与解析（支持本机 Unix Socket 与远程 `HTTP` `JSON` + `SSE`）。
//!
//! 本模块刻意独立于 `mail-daemon`，保持 `mail-cli` 编译期零依赖服务端。

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use mail_core::{MailError, SecretValue};
#[cfg(unix)]
use mail_protocol::default_socket_path;
use serde::{Deserialize, Serialize};

use crate::error::CliError;

/// CLI 连接传输模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientTransportMode {
    /// 连接本机 Unix Domain Socket（默认）。
    #[default]
    Local,
    /// 通过 `HTTP` `JSON` `/rpc` + `SSE` `/events` 连接远程 Daemon。
    Http,
}

/// 解析后的 CLI 实际连接目标。
#[derive(Debug, Clone)]
pub enum ClientTarget {
    /// 本机 Unix Domain Socket 路径。
    Unix(PathBuf),
    /// 远程 `HTTP` 地址与可选 Bearer Token。
    Http {
        /// Daemon 基地址（不含末尾 `/`），例如 `http://100.64.0.1:7878`。
        base_url: String,
        /// 可选 Bearer API Token。
        token: Option<SecretValue>,
    },
}

/// `TOML` 配置文件中的 `[client]` 段。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ClientSection {
    /// 默认传输模式（`local` 或 `http`）。
    pub mode: Option<ClientTransportMode>,
    /// 本机 Unix Socket 路径覆盖。
    pub socket: Option<PathBuf>,
    /// 远程 Daemon `HTTP` 基地址（如 `http://100.64.0.1:7878`）。
    pub url: Option<String>,
    /// 保存远程 Bearer Token 的受限文件路径（Unix 下强制校验 `0600`）。
    pub token_file: Option<PathBuf>,
    /// 保存远程 Bearer Token 的环境变量名。
    pub token_env: Option<String>,
}

/// 仅供 `mail-cli` 反序列化 `[client]` 段的轻量配置结构。
#[derive(Debug, Clone, Default, Deserialize)]
struct ClientConfigFile {
    #[serde(default)]
    client: ClientSection,
}

/// 解析默认配置文件路径（与 `mail-daemon` 优先级一致）。
#[must_use]
pub fn default_client_config_path() -> PathBuf {
    if let Some(explicit) = env::var_os("PIGEON_CONFIG").filter(|v| !v.is_empty()) {
        return PathBuf::from(explicit);
    }
    if let Some(cfg_home) = env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(cfg_home).join("pigeon").join("config.toml");
    }
    if let Some(home) = env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
    {
        return PathBuf::from(home).join(".pigeon").join("config.toml");
    }
    #[cfg(unix)]
    {
        PathBuf::from("/etc/pigeon/config.toml")
    }
    #[cfg(not(unix))]
    {
        env::temp_dir().join("pigeon").join("config.toml")
    }
}

/// 读取 `TOML` 配置中的 `[client]` 段；文件不存在时返回默认值。
pub fn load_client_section(path: &Path) -> Result<ClientSection, CliError> {
    if !path.exists() {
        return Ok(ClientSection::default());
    }
    let raw = fs::read_to_string(path).map_err(|err| {
        CliError::Local(MailError::InvalidInput {
            field: "config",
            reason: format!("failed to read config `{}`: {err}", path.display()),
        })
    })?;
    parse_client_section_toml(&raw)
}

/// 从 `TOML` 字符串解析 `[client]` 段（便于单测）。
pub fn parse_client_section_toml(raw: &str) -> Result<ClientSection, CliError> {
    let parsed: ClientConfigFile = toml::from_str(raw).map_err(|err| {
        CliError::Local(MailError::InvalidInput {
            field: "config.client",
            reason: format!("invalid TOML config: {err}"),
        })
    })?;
    Ok(parsed.client)
}

/// 按显式参数与配置文件合并解析最终的 [`ClientTarget`]。
///
/// 优先级：
/// 1. 显式 `--url` → 远程 `HTTP`；
/// 2. 显式 `--socket` → 本机 Unix Socket；
/// 3. 显式 `--client-mode` 或 `[client].mode`；
/// 4. 默认本机 Unix Socket。
#[allow(clippy::too_many_arguments)]
pub fn resolve_client_target(
    section: &ClientSection,
    explicit_mode: Option<ClientTransportMode>,
    explicit_socket: Option<PathBuf>,
    explicit_url: Option<String>,
    explicit_token: Option<String>,
    explicit_token_file: Option<&Path>,
) -> Result<ClientTarget, CliError> {
    let token = resolve_client_token(
        explicit_token.map(SecretValue::new),
        explicit_token_file.or(section.token_file.as_deref()),
        section.token_env.as_deref(),
    )?;

    if let Some(url) = explicit_url.filter(|u| !u.trim().is_empty()) {
        return Ok(ClientTarget::Http {
            base_url: url.trim().trim_end_matches('/').to_owned(),
            token,
        });
    }
    if let Some(socket) = explicit_socket {
        return Ok(ClientTarget::Unix(socket));
    }

    let mode = explicit_mode
        .or(section.mode)
        .unwrap_or(ClientTransportMode::Local);
    match mode {
        #[cfg(unix)]
        ClientTransportMode::Local => Ok(ClientTarget::Unix(
            section.socket.clone().unwrap_or_else(default_socket_path),
        )),
        #[cfg(not(unix))]
        ClientTransportMode::Local => {
            let url = section
                .url
                .as_deref()
                .map(str::trim)
                .filter(|u| !u.is_empty())
                .unwrap_or("http://127.0.0.1:7878");
            Ok(ClientTarget::Http {
                base_url: url.trim_end_matches('/').to_owned(),
                token,
            })
        }
        ClientTransportMode::Http => {
            let url = section
                .url
                .as_deref()
                .map(str::trim)
                .filter(|u| !u.is_empty())
                .ok_or_else(|| {
                    CliError::Local(MailError::InvalidInput {
                        field: "client.url",
                        reason: "client.mode = \"http\" requires client.url or --url".to_owned(),
                    })
                })?;
            Ok(ClientTarget::Http {
                base_url: url.trim_end_matches('/').to_owned(),
                token,
            })
        }
    }
}

/// 按优先级解析客户端 Bearer Token：显式 `--token` → `0600` 文件 → 环境变量。
fn resolve_client_token(
    explicit: Option<SecretValue>,
    token_file: Option<&Path>,
    token_env: Option<&str>,
) -> Result<Option<SecretValue>, CliError> {
    if let Some(tok) = explicit.filter(|s| !s.expose().trim().is_empty()) {
        return Ok(Some(SecretValue::new(tok.expose().trim())));
    }
    if let Some(path) = token_file {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let mode = fs::metadata(path)
                .map_err(|err| {
                    CliError::Local(MailError::InvalidInput {
                        field: "client.token_file",
                        reason: format!("failed to stat token file `{}`: {err}", path.display()),
                    })
                })?
                .permissions()
                .mode()
                & 0o777;
            if mode & 0o077 != 0 {
                return Err(CliError::Local(MailError::InvalidInput {
                    field: "client.token_file",
                    reason: format!(
                        "token file `{}` has insecure permissions {mode:04o}; expected 0600",
                        path.display()
                    ),
                }));
            }
        }
        let raw = fs::read_to_string(path).map_err(|err| {
            CliError::Local(MailError::InvalidInput {
                field: "client.token_file",
                reason: format!("failed to read token file `{}`: {err}", path.display()),
            })
        })?;
        let trimmed = raw.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            return Err(CliError::Local(MailError::InvalidInput {
                field: "client.token_file",
                reason: format!("token file `{}` is empty", path.display()),
            }));
        }
        return Ok(Some(SecretValue::new(trimmed)));
    }
    if let Some(var) = token_env
        && let Ok(val) = env::var(var)
    {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return Ok(Some(SecretValue::new(trimmed)));
        }
    }
    Ok(None)
}
