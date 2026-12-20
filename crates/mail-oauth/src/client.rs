//! 异步 `OAuth2` 客户端：授权 URL 构造、授权码换 Token、静默刷新与自动落盘。

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;

use mail_core::{AccessTokenProvider, AccountId, MailError, SecretValue};
use serde::Deserialize;
use time::{Duration, OffsetDateTime};
use url::Url;

use crate::pkce::PkceChallenge;
use crate::provider::OAuthProvider;
use crate::token::OAuthTokenSet;

/// 默认提前 60 秒视为过期并触发静默续期，防止边界时刻发请求报 401。
const EXPIRY_SKEW: Duration = Duration::seconds(60);

/// `OAuth2` Token 端点标准 JSON 响应。
#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<i64>,
}

/// `OAuth2` 客户端配置。
#[derive(Debug, Clone)]
pub struct OAuthClientConfig {
    /// 服务商（Google / Microsoft / Custom）。
    pub provider: OAuthProvider,
    /// OAuth 应用 Client ID。
    pub client_id: String,
    /// 可选 Client Secret（Google Desktop/Web 应用可能需要）。
    pub client_secret: Option<SecretValue>,
}

/// 基于 `reqwest`（纯 `rustls` + `ring`）的 `OAuth2` 客户端。
#[derive(Debug, Clone)]
pub struct OAuthClient {
    config: OAuthClientConfig,
    http: reqwest::Client,
}

impl OAuthClient {
    /// 创建 `OAuth2` 客户端。
    pub fn new(config: OAuthClientConfig) -> Result<Self, MailError> {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = reqwest::Client::builder()
            .build()
            .map_err(|err| MailError::Internal(format!("failed to build HTTP client: {err}")))?;
        Ok(Self { config, http })
    }

    /// 构造带 PKCE (`S256`) 的浏览器授权 URL。
    pub fn build_authorize_url(
        &self,
        redirect_uri: &str,
        state: &str,
        pkce: &PkceChallenge,
    ) -> Result<Url, MailError> {
        let ep = self.config.provider.endpoints();
        let mut url = Url::parse(ep.auth_url).map_err(|err| MailError::InvalidInput {
            field: "oauth.auth_url",
            reason: err.to_string(),
        })?;
        {
            let mut qp = url.query_pairs_mut();
            qp.append_pair("client_id", &self.config.client_id);
            qp.append_pair("redirect_uri", redirect_uri);
            qp.append_pair("response_type", "code");
            qp.append_pair("scope", ep.scope);
            qp.append_pair("state", state);
            qp.append_pair("code_challenge", &pkce.challenge);
            qp.append_pair("code_challenge_method", "S256");
            if ep.require_offline_prompt {
                // Google 必须传这两个参数才会下发长期 `refresh_token`。
                qp.append_pair("access_type", "offline");
                qp.append_pair("prompt", "consent");
            }
        }
        Ok(url)
    }

    /// 使用一次性授权码与 PKCE verifier 换取 `access_token` + `refresh_token`。
    pub async fn exchange_code(
        &self,
        account: &AccountId,
        code: &str,
        redirect_uri: &str,
        pkce_verifier: &str,
    ) -> Result<OAuthTokenSet, MailError> {
        let ep = self.config.provider.endpoints();
        let mut form = vec![
            ("grant_type", "authorization_code"),
            ("client_id", self.config.client_id.as_str()),
            ("code", code),
            ("redirect_uri", redirect_uri),
            ("code_verifier", pkce_verifier),
        ];
        if let Some(secret) = &self.config.client_secret {
            form.push(("client_secret", secret.expose()));
        }
        self.request_token(account, ep.token_url, &form, None).await
    }

    /// 使用 `refresh_token` 静默换取新的 `access_token`。
    pub async fn refresh_access_token(
        &self,
        account: &AccountId,
        current: &OAuthTokenSet,
    ) -> Result<OAuthTokenSet, MailError> {
        let refresh = current
            .refresh_token
            .as_ref()
            .ok_or_else(|| MailError::AuthFailed {
                account: account.clone(),
                reason: "missing refresh_token; please re-run `pigeon auth authorize`".to_owned(),
            })?;
        let ep = self.config.provider.endpoints();
        let mut form = vec![
            ("grant_type", "refresh_token"),
            ("client_id", self.config.client_id.as_str()),
            ("refresh_token", refresh.expose()),
        ];
        if let Some(secret) = &self.config.client_secret {
            form.push(("client_secret", secret.expose()));
        }
        self.request_token(account, ep.token_url, &form, Some(refresh.clone()))
            .await
    }

    /// 读取本地 Token 文件，若即将过期则自动刷新并原子写回 `0600` 文件。
    pub async fn get_valid_access_token(
        &self,
        account: &AccountId,
        token_file: &Path,
    ) -> Result<SecretValue, MailError> {
        let current = OAuthTokenSet::load_from_file(account, token_file)?;
        if !current.is_expired(EXPIRY_SKEW) {
            return Ok(current.access_token);
        }
        let refreshed = self.refresh_access_token(account, &current).await?;
        refreshed.save_to_file(token_file)?;
        Ok(refreshed.access_token)
    }

    /// 统一的 Token 端点 POST 表单调用。
    async fn request_token(
        &self,
        account: &AccountId,
        token_url: &str,
        form: &[(&str, &str)],
        fallback_refresh: Option<SecretValue>,
    ) -> Result<OAuthTokenSet, MailError> {
        let resp = self
            .http
            .post(token_url)
            .form(form)
            .send()
            .await
            .map_err(|err| MailError::ConnectionFailed {
                reason: format!("oauth token request failed: {err}"),
            })?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(MailError::AuthFailed {
                account: account.clone(),
                reason: format!("oauth token endpoint returned {status}: {body}"),
            });
        }
        let parsed: TokenResponse = resp.json().await.map_err(|err| MailError::ProtocolError {
            protocol: "oauth2",
            reason: format!("invalid token response JSON: {err}"),
        })?;
        let expires_in = parsed.expires_in.unwrap_or(3600).max(60);
        let expires_at = OffsetDateTime::now_utc() + Duration::seconds(expires_in);
        Ok(OAuthTokenSet {
            access_token: SecretValue::new(parsed.access_token),
            refresh_token: parsed
                .refresh_token
                .map(SecretValue::new)
                .or(fallback_refresh),
            expires_at,
        })
    }
}

/// 基于本地 `0600` Token 文件的动态 `OAuth2` 令牌提供者。
///
/// 实现 [`AccessTokenProvider`]，可注入 `ImapBackend` 与 `SmtpSender`，
/// 在每次重连或发信前自动检查过期并执行静默续期。
#[derive(Debug, Clone)]
pub struct FileOAuthTokenProvider {
    account: AccountId,
    token_file: PathBuf,
    client: OAuthClient,
}

impl FileOAuthTokenProvider {
    /// 创建基于受限 Token 文件的动态令牌提供者。
    #[must_use]
    pub fn new(account: AccountId, token_file: PathBuf, client: OAuthClient) -> Self {
        Self {
            account,
            token_file,
            client,
        }
    }
}

impl AccessTokenProvider for FileOAuthTokenProvider {
    fn get_access_token(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<SecretValue, MailError>> + Send + '_>> {
        Box::pin(
            self.client
                .get_valid_access_token(&self.account, &self.token_file),
        )
    }
}
