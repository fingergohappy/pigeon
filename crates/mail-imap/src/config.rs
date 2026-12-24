//! IMAP 连接配置。

use mail_core::{EmailAddress, ProxyConfig};

/// IMAP 传输安全模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImapSecurity {
    /// 隐式 TLS（标准端口 `993`，生产环境默认）。
    #[default]
    Tls,
    /// 明文 TCP（仅用于本地回环测试或可信内网调试）。
    Plaintext,
}

/// 单个 IMAP 账号的连接参数（不含明文密码，凭证单独经 `SecretValue` 注入）。
#[derive(Debug, Clone)]
pub struct ImapConfig {
    /// IMAP 服务器主机名或 IP。
    pub host: String,
    /// IMAP 端口（隐式 TLS 默认 `993`）。
    pub port: u16,
    /// 登录用户名（通常是完整邮箱地址）。
    pub username: String,
    /// 该账号的默认发件人邮箱地址（写草稿时缺省 `from` 使用）。
    pub email: EmailAddress,
    /// 传输安全模式。
    pub security: ImapSecurity,
    /// 建连/握手超时时间（秒）。
    pub connect_timeout_secs: u64,
    /// 可选单账号代理配置（支持 `http://` / `socks5://` / `socks5h://`）。
    pub proxy: Option<ProxyConfig>,
}

impl ImapConfig {
    /// 构造默认使用隐式 TLS（`993` 端口、`15s` 超时）的 IMAP 配置。
    #[must_use]
    pub fn tls(host: impl Into<String>, username: impl Into<String>, email: EmailAddress) -> Self {
        Self {
            host: host.into(),
            port: 993,
            username: username.into(),
            email,
            security: ImapSecurity::Tls,
            connect_timeout_secs: 15,
            proxy: None,
        }
    }
}
