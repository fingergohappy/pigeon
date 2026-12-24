//! SMTP 连接与认证配置。

use mail_core::{EmailAddress, ProxyConfig, SecretValue};
use serde::{Deserialize, Serialize};

/// SMTP 传输安全模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SmtpSecurity {
    /// 隐式 TLS（标准端口 `465`，推荐默认）。
    #[default]
    ImplicitTls,
    /// STARTTLS 升级加密（标准端口 `587`）。
    StartTls,
    /// 明文 SMTP（仅用于本地测试 / 内网 relay）。
    Plaintext,
}

/// SMTP 认证方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SmtpAuthMethod {
    /// 标准账号 + 密码 / App Password（`PLAIN` / `LOGIN`）。
    #[default]
    Password,
    /// `OAuth2` `XOAUTH2` SASL（适用于 Google Workspace / Microsoft 365）。
    XOAuth2,
}

/// 单个账号的 SMTP 发信配置。
#[derive(Debug, Clone)]
pub struct SmtpConfig {
    /// SMTP 服务器主机名。
    pub host: String,
    /// SMTP 端口（隐式 TLS `465` / STARTTLS `587`）。
    pub port: u16,
    /// 登录用户名（通常是完整邮箱地址）。
    pub username: String,
    /// 默认发件人地址。
    pub email: EmailAddress,
    /// 传输安全模式。
    pub security: SmtpSecurity,
    /// 认证方式（密码或 `XOAUTH2`）。
    pub auth_method: SmtpAuthMethod,
    /// 发信间隔限速（毫秒），保护邮箱免受群发频率限制。
    pub rate_limit_ms: u64,
    /// 连接超时秒数。
    pub connect_timeout_secs: u64,
    /// 可选单账号代理配置（支持 `http://` / `socks5://` / `socks5h://`）。
    pub proxy: Option<ProxyConfig>,
}

impl SmtpConfig {
    /// 构造默认隐式 TLS（`465` 端口）的 SMTP 配置。
    #[must_use]
    pub fn implicit_tls(
        host: impl Into<String>,
        username: impl Into<String>,
        email: EmailAddress,
    ) -> Self {
        Self {
            host: host.into(),
            port: 465,
            username: username.into(),
            email,
            security: SmtpSecurity::ImplicitTls,
            auth_method: SmtpAuthMethod::Password,
            rate_limit_ms: 1000,
            connect_timeout_secs: 15,
            proxy: None,
        }
    }
}

/// SMTP 运行期动态凭证提供器（抽象静态密码与后续 M6 的自动刷新 `OAuth2` token）。
pub enum SmtpCredential {
    /// 静态密码或 App Password。
    Password(SecretValue),
    /// `OAuth2` `access_token`（配合 `SmtpAuthMethod::XOAuth2`）。
    XOAuth2(SecretValue),
}
