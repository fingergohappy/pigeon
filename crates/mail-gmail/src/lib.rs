//! 原生 Gmail REST API v1 后端实现（纯 HTTPS 443，适配禁 993/465/587 的服务器）。
//!
//! 复用 `mail-imap` 的 RFC 5322 MIME 构造器（`build_raw_draft`）与解析器（`parse_raw_message`），
//! 并通过 `mail-oauth::OAuthClient` 静默刷新 Google `access_token`。

use std::path::PathBuf;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mail_core::{
    AccountId, EmailAddress, Folder, FolderPath, IdleWakeup, MailBackend, MailError, MailSender,
    MessageDetail, MessageFlag, MessageSummary, MessageUid, OutgoingMessage, SecretValue,
    SpecialUse, SyncCursor, SyncReport, UidValidity,
};
use mail_imap::{build_raw_draft, parse_raw_message};
use mail_oauth::OAuthClient;
use serde::Deserialize;
use serde_json::json;

/// Gmail REST API v1 根地址。
const GMAIL_API_BASE: &str = "https://gmail.googleapis.com/gmail/v1";

#[derive(Debug, Deserialize)]
struct LabelsResponse {
    #[serde(default)]
    labels: Vec<GmailLabel>,
}

#[derive(Debug, Deserialize)]
struct GmailLabel {
    id: String,
    name: String,
}

#[derive(Debug, Deserialize)]
struct MessagesListResponse {
    #[serde(default)]
    messages: Vec<GmailMessageRef>,
}

#[derive(Debug, Deserialize)]
struct GmailMessageRef {
    id: String,
}

#[derive(Debug, Deserialize)]
struct GmailRawMessage {
    raw: Option<String>,
    #[serde(rename = "sizeEstimate")]
    size_estimate: Option<u64>,
}

/// Gmail REST API 后端配置。
#[derive(Debug, Clone)]
pub struct GmailConfig {
    /// 账号唯一标识。
    pub account_id: AccountId,
    /// 该 Gmail 账号主邮箱地址。
    pub email: EmailAddress,
    /// 持久化 `OAuth2` token 的 `0600` 文件路径。
    pub token_file: PathBuf,
    /// API 基地址（默认 `GMAIL_API_BASE`，测试可指向本地 mock 服务）。
    pub api_base: String,
}

impl GmailConfig {
    /// 构造指向官方 Gmail REST API 的配置。
    #[must_use]
    pub fn new(account_id: AccountId, email: EmailAddress, token_file: PathBuf) -> Self {
        Self {
            account_id,
            email,
            token_file,
            api_base: GMAIL_API_BASE.to_owned(),
        }
    }
}

/// 实现 [`MailBackend`] 与 [`MailSender`] 的原生 Gmail API 客户端。
#[derive(Debug, Clone)]
pub struct GmailBackend {
    config: GmailConfig,
    oauth: OAuthClient,
    http: reqwest::Client,
}

impl GmailBackend {
    /// 创建 Gmail REST API 客户端。
    pub fn new(config: GmailConfig, oauth: OAuthClient) -> Result<Self, MailError> {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = reqwest::Client::builder().build().map_err(|err| {
            MailError::Internal(format!("failed to build Gmail HTTP client: {err}"))
        })?;
        Ok(Self {
            config,
            oauth,
            http,
        })
    }

    /// 自动获取并刷新有效的 Google `access_token`。
    async fn access_token(&self) -> Result<SecretValue, MailError> {
        self.oauth
            .get_valid_access_token(&self.config.account_id, &self.config.token_file)
            .await
    }

    /// 列出并映射 Gmail Labels 为领域 [`Folder`] 列表。
    async fn fetch_labels(&self) -> Result<Vec<Folder>, MailError> {
        let token = self.access_token().await?;
        let url = format!("{}/users/me/labels", self.config.api_base);
        let resp = self
            .http
            .get(url)
            .bearer_auth(token.expose())
            .send()
            .await
            .map_err(conn_err)?;
        if !resp.status().is_success() {
            return Err(http_err("list labels", resp.status()));
        }
        let body: LabelsResponse = resp.json().await.map_err(proto_err)?;
        let mut folders = Vec::new();
        for label in body.labels {
            let Ok(path) = FolderPath::new(label.id.clone()) else {
                continue;
            };
            folders.push(Folder {
                path,
                name: label.name,
                special_use: map_gmail_label_special_use(&label.id),
                delimiter: Some('/'),
                selectable: true,
                unread_count: None,
                total_count: None,
            });
        }
        Ok(folders)
    }
}

impl MailBackend for GmailBackend {
    async fn list_folders(&mut self) -> Result<Vec<Folder>, MailError> {
        self.fetch_labels().await
    }

    async fn fetch_summaries(
        &mut self,
        folder: &FolderPath,
        limit: u32,
        _offset: u32,
    ) -> Result<Vec<MessageSummary>, MailError> {
        let token = self.access_token().await?;
        let url = format!("{}/users/me/messages", self.config.api_base);
        let resp = self
            .http
            .get(url)
            .bearer_auth(token.expose())
            .query(&[
                ("labelIds", folder.as_str()),
                ("maxResults", &limit.to_string()),
            ])
            .send()
            .await
            .map_err(conn_err)?;
        if !resp.status().is_success() {
            return Err(http_err("list messages", resp.status()));
        }
        let list: MessagesListResponse = resp.json().await.map_err(proto_err)?;
        let mut summaries = Vec::with_capacity(list.messages.len());
        for (idx, item) in list.messages.into_iter().enumerate() {
            let raw_url = format!("{}/users/me/messages/{}", self.config.api_base, item.id);
            let msg_resp = self
                .http
                .get(raw_url)
                .bearer_auth(token.expose())
                .query(&[("format", "raw")])
                .send()
                .await
                .map_err(conn_err)?;
            if !msg_resp.status().is_success() {
                continue;
            }
            let raw_msg: GmailRawMessage = msg_resp.json().await.map_err(proto_err)?;
            let Some(encoded) = raw_msg.raw else { continue };
            let Ok(bytes) = URL_SAFE_NO_PAD.decode(encoded) else {
                continue;
            };
            let uid_num = u32::try_from(idx + 1).unwrap_or(u32::MAX);
            let Ok(uid) = MessageUid::new(uid_num) else {
                continue;
            };
            if let Ok(detail) = parse_raw_message(
                folder,
                uid,
                Vec::new(),
                raw_msg.size_estimate.unwrap_or(bytes.len() as u64),
                &bytes,
            ) {
                summaries.push(detail.summary);
            }
        }
        Ok(summaries)
    }

    async fn fetch_message(
        &mut self,
        folder: &FolderPath,
        uid: MessageUid,
    ) -> Result<MessageDetail, MailError> {
        let token = self.access_token().await?;
        let url = format!("{}/users/me/messages/{}", self.config.api_base, uid);
        let resp = self
            .http
            .get(url)
            .bearer_auth(token.expose())
            .query(&[("format", "raw")])
            .send()
            .await
            .map_err(conn_err)?;
        if !resp.status().is_success() {
            return Err(http_err("fetch message", resp.status()));
        }
        let raw_msg: GmailRawMessage = resp.json().await.map_err(proto_err)?;
        let encoded = raw_msg.raw.ok_or_else(|| MailError::ProtocolError {
            protocol: "gmail-api",
            reason: "missing `raw` field in Gmail message response".to_owned(),
        })?;
        let bytes = decode_gmail_raw(&encoded)?;
        parse_raw_message(
            folder,
            uid,
            vec![MessageFlag::Seen],
            raw_msg.size_estimate.unwrap_or(bytes.len() as u64),
            &bytes,
        )
    }

    async fn save_draft(
        &mut self,
        folder: Option<&FolderPath>,
        message: &OutgoingMessage,
    ) -> Result<(FolderPath, MessageUid), MailError> {
        let token = self.access_token().await?;
        let raw = build_raw_draft(&self.config.email, message)?;
        let encoded = encode_gmail_raw(&raw);
        let url = format!("{}/users/me/drafts", self.config.api_base);
        let resp = self
            .http
            .post(url)
            .bearer_auth(token.expose())
            .json(&json!({ "message": { "raw": encoded } }))
            .send()
            .await
            .map_err(conn_err)?;
        if !resp.status().is_success() {
            return Err(http_err("create draft", resp.status()));
        }
        let drafts_folder = folder
            .cloned()
            .unwrap_or_else(|| FolderPath::new("DRAFT").unwrap_or_else(|_| unreachable!()));
        Ok((drafts_folder, MessageUid::new(1)?))
    }

    async fn move_message(
        &mut self,
        from: &FolderPath,
        uid: MessageUid,
        to: &FolderPath,
    ) -> Result<Option<MessageUid>, MailError> {
        let token = self.access_token().await?;
        let url = format!("{}/users/me/messages/{}/modify", self.config.api_base, uid);
        let resp = self
            .http
            .post(url)
            .bearer_auth(token.expose())
            .json(&json!({
                "addLabelIds": [to.as_str()],
                "removeLabelIds": [from.as_str()],
            }))
            .send()
            .await
            .map_err(conn_err)?;
        if !resp.status().is_success() {
            return Err(http_err("modify labels", resp.status()));
        }
        Ok(Some(uid))
    }

    fn append_message(
        &mut self,
        folder: Option<&FolderPath>,
        _raw_rfc5322: &[u8],
    ) -> impl std::future::Future<Output = Result<(FolderPath, MessageUid), MailError>> + Send {
        // Gmail API `messages/send` 会自动归档到 `SENT` 标签，这里幂等返回 `SENT`。
        let target = folder
            .cloned()
            .unwrap_or_else(|| FolderPath::new("SENT").unwrap_or_else(|_| unreachable!()));
        std::future::ready(MessageUid::new(1).map(|uid| (target, uid)))
    }

    async fn sync_folder(
        &mut self,
        folder: &FolderPath,
        cursor: Option<&SyncCursor>,
    ) -> Result<SyncReport, MailError> {
        let summaries = self.fetch_summaries(folder, 20, 0).await?;
        let next_uid = summaries
            .iter()
            .map(|s| s.uid.get())
            .max()
            .and_then(|u| u.checked_add(1))
            .unwrap_or(1);
        Ok(SyncReport {
            folder: folder.clone(),
            new_messages: Vec::new(),
            uid_validity_reset: false,
            cursor: cursor.cloned().unwrap_or(SyncCursor {
                folder: folder.clone(),
                uid_validity: UidValidity::new(1)?,
                uid_next: MessageUid::new(next_uid)?,
                highest_modseq: None,
            }),
        })
    }

    async fn idle_once(
        &mut self,
        _folder: &FolderPath,
        timeout: Duration,
    ) -> Result<IdleWakeup, MailError> {
        // Gmail REST API 无长连接 IDLE，按间隔轮转超时触发对账。
        tokio::time::sleep(timeout.min(Duration::from_secs(30))).await;
        Ok(IdleWakeup::Timeout)
    }

    async fn noop(&mut self) -> Result<(), MailError> {
        let _ = self.access_token().await?;
        Ok(())
    }
}

impl MailSender for GmailBackend {
    async fn send(&self, message: &OutgoingMessage) -> Result<Vec<u8>, MailError> {
        let token = self.access_token().await?;
        let raw = build_raw_draft(&self.config.email, message)?;
        let encoded = encode_gmail_raw(&raw);
        let url = format!("{}/users/me/messages/send", self.config.api_base);
        let resp = self
            .http
            .post(url)
            .bearer_auth(token.expose())
            .json(&json!({ "raw": encoded }))
            .send()
            .await
            .map_err(conn_err)?;
        if !resp.status().is_success() {
            return Err(http_err("send message", resp.status()));
        }
        Ok(raw)
    }
}

/// 将 Gmail 系统 Label ID 映射为 RFC 6154 [`SpecialUse`]。
#[must_use]
pub fn map_gmail_label_special_use(label_id: &str) -> Option<SpecialUse> {
    match label_id {
        "INBOX" => Some(SpecialUse::Inbox),
        "DRAFT" => Some(SpecialUse::Drafts),
        "SENT" => Some(SpecialUse::Sent),
        "TRASH" => Some(SpecialUse::Trash),
        "SPAM" => Some(SpecialUse::Junk),
        "STARRED" => Some(SpecialUse::Flagged),
        _ => None,
    }
}

/// 按 Gmail API 要求将 RFC 5322 报文编码为 URL-safe Base64（无 `=` 填充）。
#[must_use]
pub fn encode_gmail_raw(raw: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(raw)
}

/// 解码 Gmail API 返回的 `raw` 字段。
pub fn decode_gmail_raw(encoded: &str) -> Result<Vec<u8>, MailError> {
    URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|err| MailError::ProtocolError {
            protocol: "gmail-api",
            reason: format!("invalid base64url raw payload: {err}"),
        })
}

#[allow(clippy::needless_pass_by_value)]
fn conn_err(err: reqwest::Error) -> MailError {
    MailError::ConnectionFailed {
        reason: format!("gmail api request failed: {err}"),
    }
}

#[allow(clippy::needless_pass_by_value)]
fn proto_err(err: reqwest::Error) -> MailError {
    MailError::ProtocolError {
        protocol: "gmail-api",
        reason: format!("gmail api decode failed: {err}"),
    }
}

fn http_err(op: &str, status: reqwest::StatusCode) -> MailError {
    MailError::ProtocolError {
        protocol: "gmail-api",
        reason: format!("gmail api {op} returned HTTP {status}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_gmail_system_labels_and_roundtrips_base64url() {
        assert_eq!(
            map_gmail_label_special_use("INBOX"),
            Some(SpecialUse::Inbox)
        );
        assert_eq!(
            map_gmail_label_special_use("DRAFT"),
            Some(SpecialUse::Drafts)
        );
        assert_eq!(map_gmail_label_special_use("SENT"), Some(SpecialUse::Sent));
        assert_eq!(
            map_gmail_label_special_use("TRASH"),
            Some(SpecialUse::Trash)
        );
        assert_eq!(map_gmail_label_special_use("SPAM"), Some(SpecialUse::Junk));
        assert_eq!(map_gmail_label_special_use("Label_42"), None);

        let raw = b"From: alice@gmail.com\r\nSubject: Hi\r\n\r\nHello Gmail API";
        let enc = encode_gmail_raw(raw);
        assert!(!enc.contains('='));
        assert_eq!(decode_gmail_raw(&enc).unwrap(), raw);
    }
}
