//! `OAuth2` 服务商端点定义（内置 Google Gmail 与 Microsoft 365 / Outlook）。

use serde::{Deserialize, Serialize};

/// Google `OAuth2` 授权端点。
pub const GOOGLE_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
/// Google `OAuth2` Token 交换/刷新端点。
pub const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
/// Google Gmail 全权限 Scope（同时支持 Gmail REST API 与 IMAP/SMTP `XOAUTH2`）。
pub const GOOGLE_MAIL_SCOPE: &str = "https://mail.google.com/";

/// Microsoft `OAuth2`（个人号 + 企业号）授权端点。
pub const MICROSOFT_AUTH_URL: &str =
    "https://login.microsoftonline.com/common/oauth2/v2.0/authorize";
/// Microsoft `OAuth2` Token 交换/刷新端点。
pub const MICROSOFT_TOKEN_URL: &str = "https://login.microsoftonline.com/common/oauth2/v2.0/token";
/// Microsoft IMAP/SMTP `XOAUTH2` 离线刷新 Scope。
pub const MICROSOFT_MAIL_SCOPE: &str = "offline_access https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send";
/// Microsoft Graph REST API 离线刷新 Scope。
pub const MICROSOFT_GRAPH_SCOPE: &str = "offline_access https://graph.microsoft.com/Mail.ReadWrite https://graph.microsoft.com/Mail.Send";

/// 支持的 `OAuth2` 提供商。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OAuthProvider {
    /// Google（Gmail / Google Workspace）。
    Google,
    /// Microsoft（Outlook / Hotmail / Microsoft 365）。
    Microsoft,
    /// Microsoft Graph REST API（`Mail.ReadWrite` + `Mail.Send`）。
    MicrosoftGraph,
    /// 自定义 `OAuth2` 服务商。
    Custom {
        /// 授权端点 URL。
        auth_url: String,
        /// Token 交换与刷新端点 URL。
        token_url: String,
        /// 空格分隔的 Scope 列表。
        scope: String,
    },
}

/// 解析后的端点元数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderEndpoints<'a> {
    /// 授权端点 URL。
    pub auth_url: &'a str,
    /// Token 端点 URL。
    pub token_url: &'a str,
    /// 空格分隔的 Scope。
    pub scope: &'a str,
    /// 是否需要额外附带 `access_type=offline&prompt=consent`（Google 获取 `refresh_token` 必备）。
    pub require_offline_prompt: bool,
}

impl OAuthProvider {
    /// 返回对应服务商的授权/Token 端点与默认 Scope。
    #[must_use]
    pub fn endpoints(&self) -> ProviderEndpoints<'_> {
        match self {
            Self::Google => ProviderEndpoints {
                auth_url: GOOGLE_AUTH_URL,
                token_url: GOOGLE_TOKEN_URL,
                scope: GOOGLE_MAIL_SCOPE,
                require_offline_prompt: true,
            },
            Self::Microsoft => ProviderEndpoints {
                auth_url: MICROSOFT_AUTH_URL,
                token_url: MICROSOFT_TOKEN_URL,
                scope: MICROSOFT_MAIL_SCOPE,
                require_offline_prompt: false,
            },
            Self::MicrosoftGraph => ProviderEndpoints {
                auth_url: MICROSOFT_AUTH_URL,
                token_url: MICROSOFT_TOKEN_URL,
                scope: MICROSOFT_GRAPH_SCOPE,
                require_offline_prompt: false,
            },
            Self::Custom {
                auth_url,
                token_url,
                scope,
            } => ProviderEndpoints {
                auth_url: auth_url.as_str(),
                token_url: token_url.as_str(),
                scope: scope.as_str(),
                require_offline_prompt: false,
            },
        }
    }
}
