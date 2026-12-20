//! 原生 Microsoft Graph REST API v1.0 后端与发信器（纯 HTTPS 443，适配 Outlook / Microsoft 365）。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use mail_core::{
    AccountId, EmailAddress, Folder, FolderPath, IdleWakeup, MailBackend, MailError, MailSender,
    MessageDetail, MessageFlag, MessageId, MessageSummary, MessageUid, OutgoingMessage,
    SecretValue, SpecialUse, SyncCursor, SyncReport, UidValidity,
};
use mail_imap::build_raw_draft;
use mail_oauth::OAuthClient;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Microsoft Graph REST API v1.0 根地址。
const GRAPH_API_BASE: &str = "https://graph.microsoft.com/v1.0";

/// 无锁双向 ID 映射表（`AccountActor` 通过 `&mut self` 独占访问，无需 `Arc<Mutex<...>>`）。
#[derive(Debug, Default, Clone)]
struct GraphIdMap {
    uid_to_id: HashMap<MessageUid, String>,
    id_to_uid: HashMap<String, MessageUid>,
    seen_ids: HashSet<String>,
}

impl GraphIdMap {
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

#[derive(Debug, Deserialize)]
struct FoldersResponse {
    #[serde(default)]
    value: Vec<GraphFolder>,
}

#[derive(Debug, Deserialize)]
struct GraphFolder {
    id: String,
    #[serde(rename = "displayName")]
    display_name: String,
    #[serde(rename = "unreadItemCount")]
    unread_item_count: Option<u32>,
    #[serde(rename = "totalItemCount")]
    total_item_count: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct MessagesResponse {
    #[serde(default)]
    value: Vec<Value>,
}

/// Microsoft Graph 后端配置。
#[derive(Debug, Clone)]
pub struct GraphConfig {
    /// 账号唯一标识。
    pub account_id: AccountId,
    /// 主邮箱地址。
    pub email: EmailAddress,
    /// 持久化 `OAuth2` token 的 `0600` 文件路径。
    pub token_file: PathBuf,
    /// API 基地址（默认 `GRAPH_API_BASE`，测试可指向本地 mock 服务）。
    pub api_base: String,
}

impl GraphConfig {
    /// 构造指向官方 Microsoft Graph v1.0 的配置。
    #[must_use]
    pub fn new(account_id: AccountId, email: EmailAddress, token_file: PathBuf) -> Self {
        Self {
            account_id,
            email,
            token_file,
            api_base: GRAPH_API_BASE.to_owned(),
        }
    }
}

/// 实现 [`MailBackend`] 与 [`MailSender`] 的原生 Microsoft Graph 客户端。
#[derive(Debug, Clone)]
pub struct GraphBackend {
    config: GraphConfig,
    oauth: OAuthClient,
    http: reqwest::Client,
    id_map: GraphIdMap,
}

impl GraphBackend {
    /// 创建 Microsoft Graph REST API 客户端。
    pub fn new(config: GraphConfig, oauth: OAuthClient) -> Result<Self, MailError> {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = reqwest::Client::builder().build().map_err(|err| {
            MailError::Internal(format!("failed to build Graph HTTP client: {err}"))
        })?;
        Ok(Self {
            config,
            oauth,
            http,
            id_map: GraphIdMap::default(),
        })
    }

    async fn access_token(&self) -> Result<SecretValue, MailError> {
        self.oauth
            .get_valid_access_token(&self.config.account_id, &self.config.token_file)
            .await
    }

    /// 将本地 [`MessageUid`] 解析为真实 Graph Message ID，缓存未命中时刷新一次目录。
    async fn resolve_remote_id(
        &mut self,
        folder: &FolderPath,
        uid: MessageUid,
    ) -> Result<String, MailError> {
        if let Some(id) = self.id_map.remote_id_for_uid(uid) {
            return Ok(id.to_owned());
        }
        let _ = self.fetch_summaries(folder, 50, 0).await?;
        self.id_map
            .remote_id_for_uid(uid)
            .map(ToOwned::to_owned)
            .ok_or_else(|| MailError::MessageNotFound {
                folder: folder.clone(),
                uid,
            })
    }
}

impl MailBackend for GraphBackend {
    async fn list_folders(&mut self) -> Result<Vec<Folder>, MailError> {
        let token = self.access_token().await?;
        let url = format!("{}/me/mailFolders", self.config.api_base);
        let resp = self
            .http
            .get(url)
            .bearer_auth(token.expose())
            .query(&[("$top", "100")])
            .send()
            .await
            .map_err(conn_err)?;
        if !resp.status().is_success() {
            return Err(http_err("list mailFolders", resp.status()));
        }
        let body: FoldersResponse = resp.json().await.map_err(proto_err)?;
        let mut folders = Vec::with_capacity(body.value.len());
        for f in body.value {
            let Ok(path) = FolderPath::new(&f.id) else {
                continue;
            };
            let special_use = map_graph_folder_special_use(&f.id)
                .or_else(|| map_graph_folder_special_use(&f.display_name));
            folders.push(Folder {
                path,
                name: f.display_name,
                special_use,
                delimiter: Some('/'),
                selectable: true,
                unread_count: f.unread_item_count,
                total_count: f.total_item_count,
            });
        }
        Ok(folders)
    }

    async fn fetch_summaries(
        &mut self,
        folder: &FolderPath,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MessageSummary>, MailError> {
        let token = self.access_token().await?;
        let url = format!("{}/me/mailFolders/{folder}/messages", self.config.api_base);
        let resp = self
            .http
            .get(url)
            .bearer_auth(token.expose())
            .query(&[
                ("$top", limit.to_string()),
                ("$skip", offset.to_string()),
                ("$orderby", "receivedDateTime desc".to_owned()),
            ])
            .send()
            .await
            .map_err(conn_err)?;
        if !resp.status().is_success() {
            return Err(http_err("list messages", resp.status()));
        }
        let body: MessagesResponse = resp.json().await.map_err(proto_err)?;
        let mut summaries = Vec::with_capacity(body.value.len());
        for item in &body.value {
            let Some(remote_id) = item.get("id").and_then(Value::as_str) else {
                continue;
            };
            let uid = self.id_map.uid_for_remote_id(remote_id);
            summaries.push(parse_graph_summary(folder, uid, item));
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
        let url = format!("{}/me/messages/{remote_id}", self.config.api_base);
        let resp = self
            .http
            .get(url)
            .bearer_auth(token.expose())
            .send()
            .await
            .map_err(conn_err)?;
        if !resp.status().is_success() {
            return Err(http_err("fetch message", resp.status()));
        }
        let item: Value = resp.json().await.map_err(proto_err)?;
        Ok(parse_graph_detail(folder, uid, &item))
    }

    async fn save_draft(
        &mut self,
        folder: Option<&FolderPath>,
        message: &OutgoingMessage,
    ) -> Result<(FolderPath, MessageUid), MailError> {
        let token = self.access_token().await?;
        let payload = build_graph_message_payload(message);
        let url = format!("{}/me/messages", self.config.api_base);
        let resp = self
            .http
            .post(url)
            .bearer_auth(token.expose())
            .json(&payload)
            .send()
            .await
            .map_err(conn_err)?;
        if !resp.status().is_success() {
            return Err(http_err("create draft", resp.status()));
        }
        let body: Value = resp.json().await.map_err(proto_err)?;
        let remote_id = body
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("graph-draft");
        let uid = self.id_map.uid_for_remote_id(remote_id);
        let target = folder
            .cloned()
            .unwrap_or_else(|| FolderPath::new("drafts").unwrap_or_else(|_| unreachable!()));
        Ok((target, uid))
    }

    async fn move_message(
        &mut self,
        from: &FolderPath,
        uid: MessageUid,
        to: &FolderPath,
    ) -> Result<Option<MessageUid>, MailError> {
        let remote_id = self.resolve_remote_id(from, uid).await?;
        let token = self.access_token().await?;
        let url = format!("{}/me/messages/{remote_id}/move", self.config.api_base);
        let resp = self
            .http
            .post(url)
            .bearer_auth(token.expose())
            .json(&json!({ "destinationId": to.as_str() }))
            .send()
            .await
            .map_err(conn_err)?;
        if !resp.status().is_success() {
            return Err(http_err("move message", resp.status()));
        }
        let body: Value = resp.json().await.map_err(proto_err)?;
        let new_uid = body
            .get("id")
            .and_then(Value::as_str)
            .map_or(uid, |new_id| self.id_map.uid_for_remote_id(new_id));
        Ok(Some(new_uid))
    }

    fn append_message(
        &mut self,
        folder: Option<&FolderPath>,
        _raw_rfc5322: &[u8],
    ) -> impl std::future::Future<Output = Result<(FolderPath, MessageUid), MailError>> + Send {
        // `/me/sendMail` 指定 `saveToSentItems: true` 后自动归档，这里幂等返回 `sentitems`。
        let target = folder
            .cloned()
            .unwrap_or_else(|| FolderPath::new("sentitems").unwrap_or_else(|_| unreachable!()));
        std::future::ready(MessageUid::new(1).map(|uid| (target, uid)))
    }

    async fn sync_folder(
        &mut self,
        folder: &FolderPath,
        cursor: Option<&SyncCursor>,
    ) -> Result<SyncReport, MailError> {
        let summaries = self.fetch_summaries(folder, 50, 0).await?;
        let mut new_messages = Vec::new();
        for summary in summaries {
            let Some(remote_id) = self
                .id_map
                .remote_id_for_uid(summary.uid)
                .map(ToOwned::to_owned)
            else {
                continue;
            };
            if self.id_map.seen_ids.contains(&remote_id) {
                continue;
            }
            if let Ok(detail) = self.fetch_message(folder, summary.uid).await {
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
        let escaped = trimmed.replace('\\', "\\\\").replace('"', "\\\"");
        let search_expr = format!("\"{escaped}\"");
        let url = format!("{}/me/messages", self.config.api_base);
        let resp = self
            .http
            .get(url)
            .bearer_auth(token.expose())
            .header("ConsistencyLevel", "eventual")
            .query(&[("$search", search_expr), ("$top", limit.to_string())])
            .send()
            .await
            .map_err(conn_err)?;
        if !resp.status().is_success() {
            return Err(http_err("search messages", resp.status()));
        }
        let body: MessagesResponse = resp.json().await.map_err(proto_err)?;
        let mut summaries = Vec::with_capacity(body.value.len());
        for item in &body.value {
            let Some(remote_id) = item.get("id").and_then(Value::as_str) else {
                continue;
            };
            let uid = self.id_map.uid_for_remote_id(remote_id);
            summaries.push(parse_graph_summary(folder, uid, item));
        }
        Ok(summaries)
    }
}

impl MailSender for GraphBackend {
    async fn send(&self, message: &OutgoingMessage) -> Result<Vec<u8>, MailError> {
        let token = self.access_token().await?;
        let url = format!("{}/me/sendMail", self.config.api_base);
        let payload = json!({
            "message": build_graph_message_payload(message),
            "saveToSentItems": true,
        });
        let resp = self
            .http
            .post(url)
            .bearer_auth(token.expose())
            .json(&payload)
            .send()
            .await
            .map_err(conn_err)?;
        if !resp.status().is_success() {
            return Err(http_err("sendMail", resp.status()));
        }
        build_raw_draft(&self.config.email, message)
    }
}

/// 将 Microsoft Graph well-known 名称或显示名映射为 [`SpecialUse`]。
#[must_use]
pub fn map_graph_folder_special_use(name: &str) -> Option<SpecialUse> {
    match name.to_ascii_lowercase().as_str() {
        "inbox" => Some(SpecialUse::Inbox),
        "drafts" => Some(SpecialUse::Drafts),
        "sentitems" | "sent items" => Some(SpecialUse::Sent),
        "deleteditems" | "deleted items" => Some(SpecialUse::Trash),
        "junkemail" | "junk email" => Some(SpecialUse::Junk),
        "archive" => Some(SpecialUse::Archive),
        _ => None,
    }
}

fn parse_graph_summary(folder: &FolderPath, uid: MessageUid, item: &Value) -> MessageSummary {
    let subject = item
        .get("subject")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let message_id = item
        .get("internetMessageId")
        .and_then(Value::as_str)
        .and_then(|s| MessageId::new(s).ok());
    let from = parse_single_recipient(item.get("from"))
        .into_iter()
        .collect();
    let to = parse_recipients(item.get("toRecipients"));
    let date = item
        .get("receivedDateTime")
        .and_then(Value::as_str)
        .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok());
    let mut flags = Vec::new();
    if item.get("isRead").and_then(Value::as_bool).unwrap_or(false) {
        flags.push(MessageFlag::Seen);
    }
    if item
        .get("isDraft")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        flags.push(MessageFlag::Draft);
    }
    if item
        .pointer("/flag/flagStatus")
        .and_then(Value::as_str)
        .is_some_and(|s| s.eq_ignore_ascii_case("flagged"))
    {
        flags.push(MessageFlag::Flagged);
    }
    let has_attachments = item
        .get("hasAttachments")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let preview = item
        .get("bodyPreview")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);

    MessageSummary {
        folder: folder.clone(),
        uid,
        message_id,
        subject,
        from,
        to,
        date,
        flags,
        has_attachments,
        size_bytes: 0,
        preview,
    }
}

fn parse_graph_detail(folder: &FolderPath, uid: MessageUid, item: &Value) -> MessageDetail {
    let summary = parse_graph_summary(folder, uid, item);
    let cc = parse_recipients(item.get("ccRecipients"));
    let content_type = item
        .pointer("/body/contentType")
        .and_then(Value::as_str)
        .unwrap_or("text");
    let content = item
        .pointer("/body/content")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let (text_body, html_body) = if content_type.eq_ignore_ascii_case("html") {
        (None, content)
    } else {
        (content, None)
    };

    MessageDetail {
        summary,
        cc,
        in_reply_to: None,
        references: Vec::new(),
        text_body,
        html_body,
        attachments: Vec::new(),
    }
}

fn parse_single_recipient(val: Option<&Value>) -> Option<EmailAddress> {
    let addr_obj = val?.get("emailAddress")?;
    let email = addr_obj.get("address")?.as_str()?;
    let name = addr_obj
        .get("name")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    EmailAddress::new(name, email).ok()
}

fn parse_recipients(val: Option<&Value>) -> Vec<EmailAddress> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|entry| parse_single_recipient(Some(entry)))
        .collect()
}

fn build_graph_message_payload(msg: &OutgoingMessage) -> Value {
    let map_recipients = |addrs: &[EmailAddress]| -> Vec<Value> {
        addrs
            .iter()
            .map(|a| {
                json!({
                    "emailAddress": {
                        "name": a.name(),
                        "address": a.address(),
                    }
                })
            })
            .collect()
    };
    let (content_type, content) = if let Some(html) = &msg.html_body {
        ("HTML", html.as_str())
    } else {
        ("Text", msg.text_body.as_deref().unwrap_or(""))
    };
    json!({
        "subject": msg.subject,
        "body": {
            "contentType": content_type,
            "content": content,
        },
        "toRecipients": map_recipients(&msg.to),
        "ccRecipients": map_recipients(&msg.cc),
        "bccRecipients": map_recipients(&msg.bcc),
    })
}

#[allow(clippy::needless_pass_by_value)]
fn conn_err(err: reqwest::Error) -> MailError {
    MailError::ConnectionFailed {
        reason: format!("microsoft graph request failed: {err}"),
    }
}

#[allow(clippy::needless_pass_by_value)]
fn proto_err(err: reqwest::Error) -> MailError {
    MailError::ProtocolError {
        protocol: "microsoft-graph",
        reason: format!("microsoft graph decode failed: {err}"),
    }
}

fn http_err(op: &str, status: reqwest::StatusCode) -> MailError {
    MailError::ProtocolError {
        protocol: "microsoft-graph",
        reason: format!("microsoft graph {op} returned HTTP {status}"),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use mail_oauth::{OAuthClientConfig, OAuthProvider, OAuthTokenSet};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    #[test]
    fn maps_graph_folder_names() {
        assert_eq!(
            map_graph_folder_special_use("inbox"),
            Some(SpecialUse::Inbox)
        );
        assert_eq!(
            map_graph_folder_special_use("Sent Items"),
            Some(SpecialUse::Sent)
        );
        assert_eq!(
            map_graph_folder_special_use("junkemail"),
            Some(SpecialUse::Junk)
        );
        assert_eq!(map_graph_folder_special_use("CustomFolder"), None);
    }

    async fn read_http(stream: &mut tokio::net::TcpStream) -> String {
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
                for line in String::from_utf8_lossy(&buf[..end]).lines() {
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
    async fn graph_backend_full_lifecycle_against_mock_server() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let req = read_http(&mut stream).await;
                let line = req.lines().next().unwrap_or("");
                let (status, body) = if line.starts_with("GET /me/mailFolders?") {
                    (
                        "200 OK",
                        json!({
                            "value": [
                                { "id": "inbox", "displayName": "Inbox", "unreadItemCount": 1, "totalItemCount": 1 },
                                { "id": "archive", "displayName": "Archive", "unreadItemCount": 0, "totalItemCount": 0 }
                            ]
                        })
                        .to_string(),
                    )
                } else if line.starts_with("GET /me/mailFolders/inbox/messages")
                    || line.starts_with("GET /me/messages?")
                {
                    (
                        "200 OK",
                        json!({
                            "value": [{
                                "id": "AAMkGraphMsg01",
                                "subject": "Graph Hello",
                                "internetMessageId": "<gr1@outlook.test>",
                                "from": { "emailAddress": { "name": "Bob", "address": "bob@outlook.test" } },
                                "toRecipients": [{ "emailAddress": { "address": "alice@outlook.test" } }],
                                "receivedDateTime": "2026-12-20T01:00:00Z",
                                "isRead": true,
                                "isDraft": false,
                                "hasAttachments": false,
                                "bodyPreview": "Preview text"
                            }]
                        })
                        .to_string(),
                    )
                } else if line.starts_with("GET /me/messages/AAMkGraphMsg01") {
                    (
                        "200 OK",
                        json!({
                            "id": "AAMkGraphMsg01",
                            "subject": "Graph Hello",
                            "from": { "emailAddress": { "address": "bob@outlook.test" } },
                            "toRecipients": [{ "emailAddress": { "address": "alice@outlook.test" } }],
                            "ccRecipients": [],
                            "isRead": true,
                            "body": { "contentType": "html", "content": "<p>Graph HTML Body</p>" }
                        })
                        .to_string(),
                    )
                } else if line.starts_with("POST /me/messages/AAMkGraphMsg01/move") {
                    ("200 OK", json!({ "id": "AAMkGraphMsg02" }).to_string())
                } else if line.starts_with("POST /me/messages") {
                    (
                        "201 Created",
                        json!({ "id": "AAMkGraphDraft01" }).to_string(),
                    )
                } else if line.starts_with("POST /me/sendMail") {
                    ("202 Accepted", String::new())
                } else {
                    ("404 Not Found", "{}".to_owned())
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.flush().await;
            }
        });

        let token_file = PathBuf::from(format!("/tmp/pigeon-graph-t-{}.json", std::process::id()));
        let acc = AccountId::new("ms-graph").unwrap();
        OAuthTokenSet {
            access_token: SecretValue::new("ey.graph.valid"),
            refresh_token: Some(SecretValue::new("ref-graph")),
            expires_at: OffsetDateTime::now_utc() + time::Duration::hours(1),
        }
        .save_to_file(&token_file)
        .unwrap();

        let oauth = OAuthClient::new(OAuthClientConfig {
            provider: OAuthProvider::MicrosoftGraph,
            client_id: "ms-cid".to_owned(),
            client_secret: None,
        })
        .unwrap();
        let mut backend = GraphBackend::new(
            GraphConfig {
                account_id: acc,
                email: EmailAddress::address_only("alice@outlook.test").unwrap(),
                token_file: token_file.clone(),
                api_base: format!("http://{addr}"),
            },
            oauth,
        )
        .unwrap();

        let inbox = FolderPath::new("inbox").unwrap();
        let archive = FolderPath::new("archive").unwrap();
        assert_eq!(backend.list_folders().await.unwrap().len(), 2);

        let summaries = backend.fetch_summaries(&inbox, 10, 0).await.unwrap();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].subject, "Graph Hello");
        let uid = summaries[0].uid;

        let detail = backend.fetch_message(&inbox, uid).await.unwrap();
        assert_eq!(detail.html_body.as_deref(), Some("<p>Graph HTML Body</p>"));

        let out_msg = OutgoingMessage {
            from: None,
            to: vec![EmailAddress::address_only("bob@outlook.test").unwrap()],
            cc: vec![],
            bcc: vec![],
            subject: "Graph Draft".to_owned(),
            text_body: Some("hello".to_owned()),
            html_body: None,
            in_reply_to: None,
            references: vec![],
            attachments: vec![],
            save_to: None,
        };
        let (draft_folder, _) = backend.save_draft(None, &out_msg).await.unwrap();
        assert_eq!(draft_folder.as_str(), "drafts");

        let moved_uid = backend.move_message(&inbox, uid, &archive).await.unwrap();
        assert!(moved_uid.is_some());
        assert_ne!(moved_uid, Some(uid));

        let report = backend.sync_folder(&inbox, None).await.unwrap();
        assert_eq!(report.new_messages.len(), 1);

        let hits = backend.search_messages(&inbox, "Graph", 10).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].subject, "Graph Hello");

        let sent_raw = MailSender::send(&backend, &out_msg).await.unwrap();
        assert_ne!(sent_raw, [] as [u8; 0]);

        server.abort();
        let _ = fs::remove_file(&token_file);
    }
}
