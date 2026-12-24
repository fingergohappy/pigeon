//! TOML 账号配置文件解析与默认路径定位（适配 Linux XDG 与 macOS）。
//!
//! 配置文件中**严禁写入明文密码**，只声明凭证来源（环境变量、受限 `0600` 文件或外部命令），
//! 方便无头 Linux 服务器直接配合 `systemd` / `pass` / `systemd-creds` 部署。

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use mail_core::{
    AccountId, AccountSummary, EmailAddress, MailError, ProtocolKind, ProxyConfig, SecretValue,
};
use mail_imap::{ImapConfig, ImapSecurity};
use mail_oauth::OAuthProvider;
use mail_smtp::{SmtpAuthMethod, SmtpConfig, SmtpSecurity};
use serde::{Deserialize, Serialize};

/// 解析默认的 TOML 配置文件路径。
///
/// 优先级：`PIGEON_CONFIG` → `$XDG_CONFIG_HOME/pigeon/config.toml` → `$HOME/.pigeon/config.toml`
/// → `%USERPROFILE%\.pigeon\config.toml`。
#[must_use]
pub fn default_config_path() -> PathBuf {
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

/// Daemon 监听传输模式（本机 Unix Socket、远程 `HTTP` 或两者同时开启）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerTransportMode {
    /// 仅监听本机 `0600` Unix Domain Socket（默认最安全）。
    #[default]
    Local,
    /// 仅监听 `HTTP` JSON `/rpc` + `SSE` `/events`。
    Http,
    /// 同时监听本机 Unix Domain Socket 与远程 `HTTP` 端口。
    Both,
}

/// TOML 中的 `[server]` 监听配置。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ServerConfig {
    /// 监听传输模式（`local` / `http` / `both`）。
    #[serde(default)]
    pub mode: ServerTransportMode,
    /// 可选覆盖本机 Unix Domain Socket 路径。
    pub socket: Option<PathBuf>,
    /// `HTTP` 监听地址（默认 `127.0.0.1:7878`；非回环地址强制要求配置 API Token）。
    pub listen: Option<String>,
    /// 保存 API Bearer Token 的受限文件路径（Unix 下强制校验 `0600` 权限）。
    pub api_token_file: Option<PathBuf>,
    /// 保存 API Bearer Token 的环境变量名。
    pub api_token_env: Option<String>,
    /// Mihomo 风格外置 `WebUI` 静态产物目录（如 `webui/dist`），配置后可通过 `/ui/` 访问。
    pub external_ui: Option<PathBuf>,
    /// 允许跨域调用的 Origin 列表（留空或含 `"*"` 时允许任意 Origin，方便外置 `WebUI` 直连）。
    #[serde(default)]
    pub cors_origins: Vec<String>,
}

/// 顶层 TOML 配置。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PigeonConfig {
    /// Daemon 服务端监听配置。
    #[serde(default)]
    pub server: ServerConfig,
    /// 可选客户端连接配置（原样透传保留，防止热保存账号时丢失 `[client]` 段）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<toml::Value>,
    /// 已配置的邮箱账号列表。
    #[serde(default)]
    pub accounts: Vec<AccountConfig>,
}

/// 单个邮箱账号配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountConfig {
    /// 账号唯一标识（复用 `mail-core::AccountId` 校验）。
    pub id: AccountId,
    /// 显示名（如 `"Work"` / `"个人邮箱"`）。
    pub display_name: String,
    /// 默认邮箱地址（复用 `EmailAddress` 防 CRLF 注入）。
    pub email: EmailAddress,
    /// 协议类型（当前 M3 优先支持 `imap_smtp`）。
    #[serde(default = "default_protocol")]
    pub protocol: ProtocolKind,
    /// IMAP 服务器连接参数（`protocol = "imap_smtp"` 时使用）。
    #[serde(default)]
    pub imap: Option<ImapAccountConfig>,
    /// 可选 SMTP 发信参数（未配置时仍可收信与写草稿）。
    pub smtp: Option<SmtpAccountConfig>,
    /// 可选 JMAP 服务参数（`protocol = "jmap"` 时使用）。
    pub jmap: Option<JmapAccountConfig>,
    /// 启动 Daemon 时是否自动拉取目录与收件箱最近邮件写入本地缓存（设为 `false` 可实现零启动缓存纯远程搜索）。
    #[serde(default = "default_true")]
    pub sync_on_start: bool,
    /// 可选单账号代理 URL（支持 `http://` / `socks5://` / `socks5h://`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<String>,
    /// 跨平台凭证来源描述（无明文密码）。
    pub secret: SecretSourceConfig,
}

/// TOML 中的 JMAP 服务参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JmapAccountConfig {
    /// JMAP 服务根 URL（如 `https://api.fastmail.com`）。
    pub server_url: String,
}

impl AccountConfig {
    /// 转为不含凭证的账号摘要，供写入 SQLite 与返回 CLI。
    #[must_use]
    pub fn to_summary(&self) -> AccountSummary {
        AccountSummary {
            id: self.id.clone(),
            display_name: self.display_name.clone(),
            email: self.email.clone(),
            protocol: self.protocol,
        }
    }

    /// 解析可选的单账号代理配置（留空或全空白视为直连 `Ok(None)`）。
    pub fn parsed_proxy(&self) -> Result<Option<ProxyConfig>, MailError> {
        match self
            .proxy
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            None => Ok(None),
            Some(raw) => ProxyConfig::parse(raw).map(Some),
        }
    }

    /// 转为 `mail-imap` 所需的 [`ImapConfig`]（若未配置 `[accounts.imap]` 则返回 `None`）。
    #[must_use]
    pub fn to_imap_config(&self) -> Option<ImapConfig> {
        let imap = self.imap.as_ref()?;
        let username = imap
            .username
            .clone()
            .unwrap_or_else(|| self.email.address().to_owned());
        Some(ImapConfig {
            host: imap.host.clone(),
            port: imap.port,
            username,
            email: self.email.clone(),
            security: if imap.tls {
                ImapSecurity::Tls
            } else {
                ImapSecurity::Plaintext
            },
            connect_timeout_secs: imap.connect_timeout_secs,
            proxy: self.parsed_proxy().ok().flatten(),
        })
    }

    /// 若配置了 `[accounts.smtp]`，则转为 `mail-smtp` 所需的 [`SmtpConfig`]。
    #[must_use]
    pub fn to_smtp_config(&self, auth_method: SmtpAuthMethod) -> Option<SmtpConfig> {
        let smtp = self.smtp.as_ref()?;
        let username = smtp
            .username
            .clone()
            .unwrap_or_else(|| self.email.address().to_owned());
        Some(SmtpConfig {
            host: smtp.host.clone(),
            port: smtp.port,
            username,
            email: self.email.clone(),
            security: smtp.security,
            auth_method,
            rate_limit_ms: smtp.rate_limit_ms,
            connect_timeout_secs: smtp.connect_timeout_secs,
            proxy: self.parsed_proxy().ok().flatten(),
        })
    }
}

/// TOML 中的 SMTP 发信参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmtpAccountConfig {
    /// SMTP 服务器主机名。
    pub host: String,
    /// SMTP 端口（隐式 TLS 默认 `465`，STARTTLS 常用 `587`）。
    #[serde(default = "default_smtp_port")]
    pub port: u16,
    /// 可选登录用户名；省略时默认取账号 `email`。
    pub username: Option<String>,
    /// 传输安全模式（`implicit_tls` / `start_tls` / `plaintext`）。
    #[serde(default)]
    pub security: SmtpSecurity,
    /// 连续发信最小间隔（毫秒，默认 `1000`）。
    #[serde(default = "default_rate_limit_ms")]
    pub rate_limit_ms: u64,
    /// 连接超时秒数（默认 `15`）。
    #[serde(default = "default_connect_timeout")]
    pub connect_timeout_secs: u64,
}

/// TOML 中的 IMAP 连接参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImapAccountConfig {
    /// IMAP 服务器主机名。
    pub host: String,
    /// 端口（默认 `993` 隐式 TLS）。
    #[serde(default = "default_imap_port")]
    pub port: u16,
    /// 可选登录用户名；省略时默认取账号 `email`。
    pub username: Option<String>,
    /// 是否启用隐式 TLS（默认 `true`）。
    #[serde(default = "default_true")]
    pub tls: bool,
    /// 连接超时秒数（默认 `15`）。
    #[serde(default = "default_connect_timeout")]
    pub connect_timeout_secs: u64,
}

/// 跨平台凭证来源配置（专为无头 Linux 服务器与桌面环境统一设计）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SecretSourceConfig {
    /// 从环境变量读取（如 `PIGEON_WORK_PASSWORD`）。
    Env {
        /// 环境变量名。
        var: String,
    },
    /// 从受限文件读取（Unix 下强制要求权限为 `0600` 或更严）。
    File {
        /// 凭证文件路径。
        path: PathBuf,
    },
    /// 直接执行外部命令并读取其 `stdout`（不经 shell，防命令注入；如 `pass` / `systemd-creds`）。
    Command {
        /// 可执行程序名或绝对路径。
        program: String,
        /// 参数列表。
        #[serde(default)]
        args: Vec<String>,
    },
    /// `OAuth2` 凭证（Google Gmail / Microsoft 365 / Custom），由 Daemon 自动静默续期。
    OAuth2 {
        /// 服务商配置。
        provider: OAuthProvider,
        /// OAuth 应用 Client ID。
        client_id: String,
        /// 可选保存 Client Secret 的环境变量名。
        client_secret_var: Option<String>,
        /// 强制 `0600` 权限的 Token 持久化文件路径。
        token_file: PathBuf,
    },
}

/// 读取并解析 TOML 配置文件；若文件不存在则返回空配置（不阻断 Daemon 启动）。
pub fn load_config_or_default(path: &Path) -> Result<PigeonConfig, MailError> {
    if !path.exists() {
        return Ok(PigeonConfig::default());
    }
    let content = fs::read_to_string(path).map_err(|err| MailError::InvalidInput {
        field: "config",
        reason: format!("failed to read config `{}`: {err}", path.display()),
    })?;
    parse_config_toml(&content)
}

/// 从 TOML 字符串解析配置（便于单元测试直接验证校验逻辑）。
pub fn parse_config_toml(raw: &str) -> Result<PigeonConfig, MailError> {
    toml::from_str(raw).map_err(|err| MailError::InvalidInput {
        field: "config",
        reason: format!("invalid TOML config: {err}"),
    })
}

/// 将 [`PigeonConfig`] 原子写回磁盘（临时文件 + rename，避免写一半损坏配置）。
pub fn save_config_atomic(path: &Path, config: &PigeonConfig) -> Result<(), MailError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|err| MailError::StorageError {
            reason: format!("failed to create config dir `{}`: {err}", parent.display()),
        })?;
    }
    let content = toml::to_string_pretty(config)
        .map_err(|err| MailError::Internal(format!("failed to serialize TOML config: {err}")))?;
    let tmp_path = path.with_extension("toml.tmp");
    fs::write(&tmp_path, content).map_err(|err| MailError::StorageError {
        reason: format!(
            "failed to write temp config `{}`: {err}",
            tmp_path.display()
        ),
    })?;
    fs::rename(&tmp_path, path).map_err(|err| MailError::StorageError {
        reason: format!(
            "failed to atomically replace config `{}`: {err}",
            path.display()
        ),
    })?;
    Ok(())
}

/// 将邮箱凭证以原子替换 + `0600` 权限写入独立受限文件（绝不写进 `config.toml`）。
pub fn write_secret_file_0600(path: &Path, secret: &str) -> Result<(), MailError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|err| MailError::StorageError {
            reason: format!("failed to create secret dir `{}`: {err}", parent.display()),
        })?;
    }
    let tmp_path = path.with_extension("secret.tmp");
    fs::write(&tmp_path, format!("{}\n", secret.trim())).map_err(|err| {
        MailError::StorageError {
            reason: format!(
                "failed to write temp secret `{}`: {err}",
                tmp_path.display()
            ),
        }
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600)).map_err(|err| {
            MailError::StorageError {
                reason: format!("failed to chmod 0600 on `{}`: {err}", tmp_path.display()),
            }
        })?;
    }
    fs::rename(&tmp_path, path).map_err(|err| MailError::StorageError {
        reason: format!(
            "failed to atomically replace secret `{}`: {err}",
            path.display()
        ),
    })?;
    Ok(())
}

/// 按优先级解析 `HTTP` API Bearer Token：显式参数 → 受限文件（`0600`）→ 环境变量。
pub fn resolve_api_token(
    explicit: Option<SecretValue>,
    token_file: Option<&Path>,
    token_env: Option<&str>,
) -> Result<Option<SecretValue>, MailError> {
    if let Some(tok) = explicit.filter(|s| !s.expose().trim().is_empty()) {
        return Ok(Some(SecretValue::new(tok.expose().trim())));
    }
    if let Some(path) = token_file {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let mode = fs::metadata(path)
                .map_err(|err| MailError::InvalidInput {
                    field: "server.api_token_file",
                    reason: format!("failed to stat token file `{}`: {err}", path.display()),
                })?
                .permissions()
                .mode()
                & 0o777;
            if mode & 0o077 != 0 {
                return Err(MailError::InvalidInput {
                    field: "server.api_token_file",
                    reason: format!(
                        "token file `{}` has insecure permissions {mode:04o}; expected 0600",
                        path.display()
                    ),
                });
            }
        }
        let raw = fs::read_to_string(path).map_err(|err| MailError::InvalidInput {
            field: "server.api_token_file",
            reason: format!("failed to read token file `{}`: {err}", path.display()),
        })?;
        let trimmed = raw.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            return Err(MailError::InvalidInput {
                field: "server.api_token_file",
                reason: format!("token file `{}` is empty", path.display()),
            });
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

const fn default_protocol() -> ProtocolKind {
    ProtocolKind::ImapSmtp
}

const fn default_imap_port() -> u16 {
    993
}

const fn default_true() -> bool {
    true
}

const fn default_connect_timeout() -> u64 {
    15
}

const fn default_smtp_port() -> u16 {
    465
}

const fn default_rate_limit_ms() -> u64 {
    1000
}
