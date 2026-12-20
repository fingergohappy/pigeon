//! 原生 Gmail REST API v1 后端实现（纯 HTTPS 443，适配禁 993/465/587 的服务器）。
//!
//! 复用 `mail-imap` 的 RFC 5322 MIME 构造器（`build_raw_draft`）与解析器（`parse_raw_message`），
//! 通过 `mail-oauth::OAuthClient` 静默刷新 Google `access_token`，并用无锁 `GmailIdMap`
//! 维护确定性的 `MessageUid <-> Gmail remote message ID` 双向映射。

use std::collections::{HashMap, HashSet};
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
use sha2::{Digest, Sha256};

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

#[derive(Debug, Deserialize)]
struct DraftCreateResponse {
    id: Option<String>,
    message: Option<GmailMessageRef>,
}

/// 无锁双向 ID 映射表（因为 `AccountActor` 以 `&mut self` 独占访问，无需 `Arc<Mutex<...>>`）。
///
/// 通过 SHA-256 前 4 字节生成稳定的非零 [`MessageUid`]，避免分页或重启后 UID 与远端 ID 错位。
#[derive(Debug, Default, Clone)]
struct GmailIdMap {
    uid_to_id: HashMap<MessageUid, String>,
    id_to_uid: HashMap<String, MessageUid>,
    seen_ids: HashSet<String>,
}

impl GmailIdMap {
    /// 为远端 Gmail 消息 ID 分配或复用稳定的非零 [`MessageUid`]。
    fn uid_for_remote_id(&mut self, remote_id: &str) -> MessageUid {
        if let Some(&existing) = self.id_to_uid.get(remote_id) {
            return existing;
        }
        let digest = Sha256::digest(remote_id.as_bytes());
        let mut candidate = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]).max(1);
        loop {
            let uid = MessageUid::new(candidate).unwrap_or_else(|_| unreachable!());
            match self.uid_to_id.get(&uid) {
                Some(other) if other != remote_id => {
                    candidate = candidate.wrapping_add(1).max(1);
                }
                _ => {
                    self.uid_to_id.insert(uid, remote_id.to_owned());
                    self.id_to_uid.insert(remote_id.to_owned(), uid);
                    return uid;
                }
            }
        }
    }

    fn remote_id_for_uid(&self, uid: MessageUid) -> Option<&str> {
        self.uid_to_id.get(&uid).map(String::as_str)
    }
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
    id_map: GmailIdMap,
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
            id_map: GmailIdMap::default(),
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

    /// 拉取指定标签下的远端消息 ID 列表并顺带填充本地 `id_map`。
    async fn list_message_ids(
        &mut self,
        folder: &FolderPath,
        max_results: u32,
    ) -> Result<Vec<String>, MailError> {
        let token = self.access_token().await?;
        let url = format!("{}/users/me/messages", self.config.api_base);
        let resp = self
            .http
            .get(url)
            .bearer_auth(token.expose())
            .query(&[
                ("labelIds", folder.as_str()),
                ("maxResults", &max_results.to_string()),
            ])
            .send()
            .await
            .map_err(conn_err)?;
        if !resp.status().is_success() {
            return Err(http_err("list messages", resp.status()));
        }
        let list: MessagesListResponse = resp.json().await.map_err(proto_err)?;
        let mut ids = Vec::with_capacity(list.messages.len());
        for item in list.messages {
            let _ = self.id_map.uid_for_remote_id(&item.id);
            ids.push(item.id);
        }
        Ok(ids)
    }

    /// 将本地 [`MessageUid`] 解析为真实 Gmail 消息 ID；缓存未命中时刷新一次目录索引。
    async fn resolve_remote_id(
        &mut self,
        folder: &FolderPath,
        uid: MessageUid,
    ) -> Result<String, MailError> {
        if let Some(id) = self.id_map.remote_id_for_uid(uid) {
            return Ok(id.to_owned());
        }
        let _ = self.list_message_ids(folder, 50).await?;
        self.id_map
            .remote_id_for_uid(uid)
            .map(ToOwned::to_owned)
            .ok_or_else(|| MailError::MessageNotFound {
                folder: folder.clone(),
                uid,
            })
    }

    /// 拉取单封远端原始 RFC 5322 报文并解析为 [`MessageDetail`]。
    async fn fetch_raw_detail(
        &self,
        token: &SecretValue,
        folder: &FolderPath,
        remote_id: &str,
        uid: MessageUid,
        flags: Vec<MessageFlag>,
    ) -> Result<MessageDetail, MailError> {
        let raw_url = format!("{}/users/me/messages/{remote_id}", self.config.api_base);
        let msg_resp = self
            .http
            .get(raw_url)
            .bearer_auth(token.expose())
            .query(&[("format", "raw")])
            .send()
            .await
            .map_err(conn_err)?;
        if !msg_resp.status().is_success() {
            return Err(http_err("fetch message", msg_resp.status()));
        }
        let raw_msg: GmailRawMessage = msg_resp.json().await.map_err(proto_err)?;
        let encoded = raw_msg.raw.ok_or_else(|| MailError::ProtocolError {
            protocol: "gmail-api",
            reason: "missing `raw` field in Gmail message response".to_owned(),
        })?;
        let bytes = decode_gmail_raw(&encoded)?;
        parse_raw_message(
            folder,
            uid,
            flags,
            raw_msg.size_estimate.unwrap_or(bytes.len() as u64),
            &bytes,
        )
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
        offset: u32,
    ) -> Result<Vec<MessageSummary>, MailError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let token = self.access_token().await?;
        let fetch_count = offset.saturating_add(limit);
        let all_ids = self.list_message_ids(folder, fetch_count).await?;
        let start = usize::try_from(offset).unwrap_or(usize::MAX);
        let take = usize::try_from(limit).unwrap_or(usize::MAX);

        let mut summaries = Vec::new();
        for remote_id in all_ids.into_iter().skip(start).take(take) {
            let uid = self.id_map.uid_for_remote_id(&remote_id);
            if let Ok(detail) = self
                .fetch_raw_detail(&token, folder, &remote_id, uid, Vec::new())
                .await
            {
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
        let remote_id = self.resolve_remote_id(folder, uid).await?;
        let token = self.access_token().await?;
        self.fetch_raw_detail(&token, folder, &remote_id, uid, vec![MessageFlag::Seen])
            .await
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
        let body: DraftCreateResponse = resp.json().await.map_err(proto_err)?;
        let remote_id = body
            .message
            .map(|m| m.id)
            .or(body.id)
            .unwrap_or_else(|| "draft-unknown".to_owned());
        let uid = self.id_map.uid_for_remote_id(&remote_id);
        let drafts_folder = folder
            .cloned()
            .unwrap_or_else(|| FolderPath::new("DRAFT").unwrap_or_else(|_| unreachable!()));
        Ok((drafts_folder, uid))
    }

    async fn move_message(
        &mut self,
        from: &FolderPath,
        uid: MessageUid,
        to: &FolderPath,
    ) -> Result<Option<MessageUid>, MailError> {
        let remote_id = self.resolve_remote_id(from, uid).await?;
        let token = self.access_token().await?;
        let url = format!(
            "{}/users/me/messages/{remote_id}/modify",
            self.config.api_base
        );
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
        let token = self.access_token().await?;
        let ids = self.list_message_ids(folder, 50).await?;
        let mut new_messages = Vec::new();

        for remote_id in ids {
            let uid = self.id_map.uid_for_remote_id(&remote_id);
            if self.id_map.seen_ids.contains(&remote_id) {
                continue;
            }
            if let Ok(detail) = self
                .fetch_raw_detail(&token, folder, &remote_id, uid, Vec::new())
                .await
            {
                self.id_map.seen_ids.insert(remote_id);
                new_messages.push(detail);
            }
        }

        let max_uid = new_messages
            .iter()
            .map(|m| m.summary.uid.get())
            .max()
            .and_then(|u| u.checked_add(1))
            .unwrap_or_else(|| cursor.map_or(1, |c| c.uid_next.get()));
        Ok(SyncReport {
            folder: folder.clone(),
            new_messages,
            uid_validity_reset: false,
            cursor: SyncCursor {
                folder: folder.clone(),
                uid_validity: cursor.map_or_else(|| UidValidity::new(1), |c| Ok(c.uid_validity))?,
                uid_next: MessageUid::new(max_uid.max(1))?,
                highest_modseq: None,
            },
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

    async fn search_messages(
        &mut self,
        folder: &FolderPath,
        query: &str,
        limit: u32,
    ) -> Result<Vec<MessageSummary>, MailError> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Err(MailError::InvalidInput {
                field: "query",
                reason: "search query must not be empty".to_owned(),
            });
        }
        if limit == 0 {
            return Ok(Vec::new());
        }
        let token = self.access_token().await?;
        let url = format!("{}/users/me/messages", self.config.api_base);
        let mut params = vec![("q", trimmed.to_owned()), ("maxResults", limit.to_string())];
        if !folder.as_str().eq_ignore_ascii_case("ALL") {
            params.push(("labelIds", folder.as_str().to_owned()));
        }
        let resp = self
            .http
            .get(url)
            .bearer_auth(token.expose())
            .query(&params)
            .send()
            .await
            .map_err(conn_err)?;
        if !resp.status().is_success() {
            return Err(http_err("search messages", resp.status()));
        }
        let list: MessagesListResponse = resp.json().await.map_err(proto_err)?;
        let mut summaries = Vec::new();
        for item in list.messages {
            let uid = self.id_map.uid_for_remote_id(&item.id);
            if let Ok(detail) = self
                .fetch_raw_detail(&token, folder, &item.id, uid, Vec::new())
                .await
            {
                summaries.push(detail.summary);
            }
        }
        Ok(summaries)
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
    use std::fs;
    use std::sync::{Arc, Mutex};

    use mail_oauth::{OAuthClientConfig, OAuthProvider, OAuthTokenSet};
    use time::OffsetDateTime;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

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

    async fn read_http_request(stream: &mut tokio::net::TcpStream) -> String {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let mut header_end = None;
        let mut content_len = 0usize;

        loop {
            let n = stream.read(&mut chunk).await.unwrap();
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if header_end.is_none()
                && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
            {
                let end = pos + 4;
                header_end = Some(end);
                let headers = String::from_utf8_lossy(&buf[..end]);
                for line in headers.lines() {
                    if let Some((k, v)) = line.split_once(':')
                        && k.trim().eq_ignore_ascii_case("content-length")
                    {
                        content_len = v.trim().parse().unwrap_or(0);
                    }
                }
            }
            if let Some(end) = header_end
                && buf.len() >= end + content_len
            {
                break;
            }
        }
        String::from_utf8_lossy(&buf).into_owned()
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn gmail_backend_roundtrips_with_mock_http_and_real_remote_ids() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen_paths = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_paths_srv = Arc::clone(&seen_paths);

        let raw_mail = encode_gmail_raw(
            b"From: bob@example.com\r\nTo: alice@gmail.com\r\nSubject: Hello Remote\r\nMessage-ID: <gm1@example.com>\r\n\r\nBody text",
        );

        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let req = read_http_request(&mut stream).await;
                let first_line = req.lines().next().unwrap_or("");
                seen_paths_srv.lock().unwrap().push(first_line.to_owned());

                let body = if first_line.starts_with("GET /users/me/labels") {
                    json!({
                        "labels": [
                            { "id": "INBOX", "name": "INBOX" },
                            { "id": "DRAFT", "name": "DRAFT" }
                        ]
                    })
                    .to_string()
                } else if first_line.starts_with("GET /users/me/messages?") {
                    json!({
                        "messages": [
                            { "id": "18f9a2b3c4d5" }
                        ]
                    })
                    .to_string()
                } else if first_line.starts_with("GET /users/me/messages/18f9a2b3c4d5") {
                    json!({ "raw": raw_mail, "sizeEstimate": 120 }).to_string()
                } else if first_line.starts_with("POST /users/me/messages/18f9a2b3c4d5/modify") {
                    json!({ "id": "18f9a2b3c4d5" }).to_string()
                } else if first_line.starts_with("POST /users/me/drafts") {
                    json!({ "id": "r-draft-1", "message": { "id": "18f9draft01" } }).to_string()
                } else if first_line.starts_with("POST /users/me/messages/send") {
                    json!({ "id": "18f9sent01" }).to_string()
                } else {
                    json!({ "error": "unexpected path" }).to_string()
                };

                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.flush().await;
            }
        });

        let token_file = PathBuf::from(format!("/tmp/pigeon-gmail-t-{}.json", std::process::id()));
        let acc = AccountId::new("gmail-test").unwrap();
        OAuthTokenSet {
            access_token: SecretValue::new("ya29.valid"),
            refresh_token: Some(SecretValue::new("1//ref")),
            expires_at: OffsetDateTime::now_utc() + time::Duration::hours(1),
        }
        .save_to_file(&token_file)
        .unwrap();

        let oauth = OAuthClient::new(OAuthClientConfig {
            provider: OAuthProvider::Google,
            client_id: "cid".to_owned(),
            client_secret: None,
        })
        .unwrap();
        let cfg = GmailConfig {
            account_id: acc,
            email: EmailAddress::address_only("alice@gmail.com").unwrap(),
            token_file: token_file.clone(),
            api_base: format!("http://{addr}"),
        };
        let mut backend = GmailBackend::new(cfg, oauth).unwrap();
        let inbox = FolderPath::new("INBOX").unwrap();
        let archive = FolderPath::new("ARCHIVE").unwrap();

        let folders = backend.list_folders().await.unwrap();
        assert_eq!(folders.len(), 2);

        let summaries = backend.fetch_summaries(&inbox, 10, 0).await.unwrap();
        assert_eq!(summaries.len(), 1);
        let uid = summaries[0].uid;
        assert_eq!(summaries[0].subject, "Hello Remote");

        let detail = backend.fetch_message(&inbox, uid).await.unwrap();
        assert!(detail.text_body.unwrap().contains("Body text"));

        assert_eq!(
            backend.move_message(&inbox, uid, &archive).await.unwrap(),
            Some(uid)
        );

        let out_msg = OutgoingMessage {
            from: None,
            to: vec![EmailAddress::address_only("bob@example.com").unwrap()],
            cc: vec![],
            bcc: vec![],
            subject: "Draft Test".to_owned(),
            text_body: Some("hi".to_owned()),
            html_body: None,
            in_reply_to: None,
            references: vec![],
            attachments: vec![],
            save_to: None,
        };
        let (draft_folder, draft_uid) = backend.save_draft(None, &out_msg).await.unwrap();
        assert_eq!(draft_folder.as_str(), "DRAFT");
        assert!(draft_uid.get() >= 1);

        let report = backend.sync_folder(&inbox, None).await.unwrap();
        assert_eq!(report.new_messages.len(), 1);

        let search_hits = backend
            .search_messages(&FolderPath::new("ALL").unwrap(), "from:bob", 10)
            .await
            .unwrap();
        assert_eq!(search_hits.len(), 1);
        assert_eq!(search_hits[0].subject, "Hello Remote");

        let sent_raw = MailSender::send(&backend, &out_msg).await.unwrap();
        assert_ne!(sent_raw, [] as [u8; 0]);

        server.abort();
        let _ = fs::remove_file(&token_file);

        let recorded = seen_paths.lock().unwrap();
        assert!(
            recorded
                .iter()
                .any(|p| p.starts_with("GET /users/me/messages/18f9a2b3c4d5")),
            "expected real remote ID fetch, got: {recorded:?}"
        );
        assert!(
            recorded
                .iter()
                .any(|p| p.starts_with("POST /users/me/messages/18f9a2b3c4d5/modify")),
            "expected real remote ID modify, got: {recorded:?}"
        );
    }
}
