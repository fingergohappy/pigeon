//! 原生 `JMAP` (RFC 8620 / RFC 8621) 异步后端与发信器实现（适配 Fastmail / Stalwart / Cyrus）。

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use mail_core::{
    AttachmentMeta, EmailAddress, Folder, FolderPath, IdleWakeup, MailBackend, MailError,
    MailSender, MessageDetail, MessageFlag, MessageId, MessageSummary, MessageUid, OutgoingMessage,
    SecretValue, SpecialUse, SyncCursor, SyncReport, UidValidity,
};
use mail_imap::build_raw_draft;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// `JMAP` Core / Mail / Submission 能力 URI。
const JMAP_CAP_CORE: &str = "urn:ietf:params:jmap:core";
const JMAP_CAP_MAIL: &str = "urn:ietf:params:jmap:mail";
const JMAP_CAP_SUBMISSION: &str = "urn:ietf:params:jmap:submission";

#[derive(Debug, Clone, Deserialize)]
struct JmapSession {
    #[serde(rename = "apiUrl")]
    api_url: String,
    #[serde(rename = "primaryAccounts")]
    primary_accounts: serde_json::Map<String, Value>,
}

/// 无锁双向 ID 映射表（`AccountActor` 通过 `&mut self` 独占访问，无需 `Arc<Mutex<...>>`）。
#[derive(Debug, Default, Clone)]
struct JmapIdMap {
    uid_to_id: HashMap<MessageUid, String>,
    id_to_uid: HashMap<String, MessageUid>,
    seen_ids: HashSet<String>,
}

impl JmapIdMap {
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

/// `JMAP` 后端配置。
#[derive(Debug, Clone)]
pub struct JmapConfig {
    /// 服务根 URL（如 `https://api.fastmail.com`），自动拼接 `/.well-known/jmap`。
    pub server_url: String,
    /// Bearer Token（如 Fastmail API Token）。
    pub token: SecretValue,
}

/// 实现 [`MailBackend`] 与 [`MailSender`] 的原生 `JMAP` 客户端。
#[derive(Debug, Clone)]
pub struct JmapBackend {
    config: JmapConfig,
    http: reqwest::Client,
    session: Option<JmapSession>,
    id_map: JmapIdMap,
}

impl JmapBackend {
    /// 创建 `JMAP` 后端实例（采用懒发现 Session）。
    pub fn new(config: JmapConfig) -> Result<Self, MailError> {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = reqwest::Client::builder().build().map_err(|err| {
            MailError::Internal(format!("failed to build JMAP HTTP client: {err}"))
        })?;
        Ok(Self {
            config,
            http,
            session: None,
            id_map: JmapIdMap::default(),
        })
    }

    /// 发现并缓存 `JMAP` Session（返回 `(apiUrl, primaryAccountId)`）。
    async fn fetch_session(
        http: &reqwest::Client,
        config: &JmapConfig,
    ) -> Result<(String, String, JmapSession), MailError> {
        let url = format!(
            "{}/.well-known/jmap",
            config.server_url.trim_end_matches('/')
        );
        let resp = http
            .get(url)
            .bearer_auth(config.token.expose())
            .send()
            .await
            .map_err(conn_err)?;
        if !resp.status().is_success() {
            return Err(MailError::ProtocolError {
                protocol: "jmap",
                reason: format!("session discovery returned HTTP {}", resp.status()),
            });
        }
        let session: JmapSession = resp.json().await.map_err(proto_err)?;
        let account_id = session
            .primary_accounts
            .get(JMAP_CAP_MAIL)
            .and_then(Value::as_str)
            .ok_or_else(|| MailError::ProtocolError {
                protocol: "jmap",
                reason: "primaryAccounts missing urn:ietf:params:jmap:mail".to_owned(),
            })?
            .to_owned();
        let api_url = session.api_url.clone();
        Ok((api_url, account_id, session))
    }

    /// 访问 `/.well-known/jmap` 发现 `apiUrl` 与默认邮箱 `accountId`。
    async fn ensure_session(&mut self) -> Result<(String, String), MailError> {
        if self.session.is_none() {
            let (_api_url, _account_id, session) =
                Self::fetch_session(&self.http, &self.config).await?;
            self.session = Some(session);
        }
        let s = self
            .session
            .as_ref()
            .ok_or_else(|| MailError::Internal("jmap session missing".to_owned()))?;
        let account_id = s
            .primary_accounts
            .get(JMAP_CAP_MAIL)
            .and_then(Value::as_str)
            .ok_or_else(|| MailError::ProtocolError {
                protocol: "jmap",
                reason: "primaryAccounts missing urn:ietf:params:jmap:mail".to_owned(),
            })?;
        Ok((s.api_url.clone(), account_id.to_owned()))
    }

    /// 执行一次标准 `JMAP` `POST /jmap/api` 方法调用。
    async fn call_api_with_caps(
        http: &reqwest::Client,
        config: &JmapConfig,
        api_url: &str,
        caps: &[&str],
        method_calls: &Value,
    ) -> Result<Value, MailError> {
        let payload = json!({
            "using": caps,
            "methodCalls": method_calls,
        });
        let resp = http
            .post(api_url)
            .bearer_auth(config.token.expose())
            .json(&payload)
            .send()
            .await
            .map_err(conn_err)?;
        if !resp.status().is_success() {
            return Err(MailError::ProtocolError {
                protocol: "jmap",
                reason: format!("jmap call returned HTTP {}", resp.status()),
            });
        }
        resp.json().await.map_err(proto_err)
    }

    /// 使用默认 Core + Mail 能力执行 `JMAP` 请求。
    async fn call_api(&mut self, method_calls: Value) -> Result<Value, MailError> {
        let (api_url, _account_id) = self.ensure_session().await?;
        let payload = build_jmap_request(&method_calls);
        let resp = self
            .http
            .post(api_url)
            .bearer_auth(self.config.token.expose())
            .json(&payload)
            .send()
            .await
            .map_err(conn_err)?;
        if !resp.status().is_success() {
            return Err(MailError::ProtocolError {
                protocol: "jmap",
                reason: format!("jmap call returned HTTP {}", resp.status()),
            });
        }
        resp.json().await.map_err(proto_err)
    }

    /// 根据 `SpecialUse` 查找对应邮箱 ID。
    async fn find_mailbox_by_role(
        &mut self,
        role: SpecialUse,
        fallback: &str,
    ) -> Result<FolderPath, MailError> {
        let folders = self.list_folders().await?;
        if let Some(f) = folders.into_iter().find(|f| f.special_use == Some(role)) {
            return Ok(f.path);
        }
        FolderPath::new(fallback)
    }

    /// 解析本地 [`MessageUid`] 对应的真实 `JMAP` Email ID，未命中时自动刷新目录索引一次。
    async fn resolve_email_id(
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

impl MailBackend for JmapBackend {
    async fn list_folders(&mut self) -> Result<Vec<Folder>, MailError> {
        let (_api_url, account_id) = self.ensure_session().await?;
        let resp = self
            .call_api(json!([["Mailbox/get", { "accountId": account_id }, "m0"]]))
            .await?;

        let mut folders = Vec::new();
        if let Some(list) = resp
            .pointer("/methodResponses/0/1/list")
            .and_then(Value::as_array)
        {
            for item in list {
                let Some(id) = item.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let Ok(path) = FolderPath::new(id) else {
                    continue;
                };
                let name = item
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(id)
                    .to_owned();
                let role = item.get("role").and_then(Value::as_str);
                folders.push(Folder {
                    path,
                    name,
                    special_use: role.and_then(map_jmap_role),
                    delimiter: Some('/'),
                    selectable: true,
                    unread_count: item
                        .get("unreadEmails")
                        .and_then(Value::as_u64)
                        .and_then(|v| u32::try_from(v).ok()),
                    total_count: item
                        .get("totalEmails")
                        .and_then(Value::as_u64)
                        .and_then(|v| u32::try_from(v).ok()),
                });
            }
        }
        Ok(folders)
    }

    async fn fetch_summaries(
        &mut self,
        folder: &FolderPath,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MessageSummary>, MailError> {
        let (_api_url, account_id) = self.ensure_session().await?;
        // 利用 JMAP 批处理与 `#0` 结果回引，一次 HTTP 往返同时完成 `Email/query` 与 `Email/get`。
        let resp = self
            .call_api(json!([
                [
                    "Email/query",
                    {
                        "accountId": account_id,
                        "filter": { "inMailbox": folder.as_str() },
                        "sort": [{ "property": "receivedAt", "isAscending": false }],
                        "position": offset,
                        "limit": limit
                    },
                    "q0"
                ],
                [
                    "Email/get",
                    {
                        "accountId": account_id,
                        "#ids": {
                            "resultOf": "q0",
                            "name": "Email/query",
                            "path": "/ids"
                        },
                        "properties": [
                            "id", "subject", "from", "to", "receivedAt",
                            "keywords", "hasAttachment", "size", "preview", "messageId"
                        ]
                    },
                    "g0"
                ]
            ]))
            .await?;

        let list = resp
            .pointer("/methodResponses/1/1/list")
            .or_else(|| resp.pointer("/methodResponses/0/1/list"))
            .and_then(Value::as_array);
        let Some(items) = list else {
            return Ok(Vec::new());
        };

        let mut summaries = Vec::with_capacity(items.len());
        for item in items {
            let Some(remote_id) = item.get("id").and_then(Value::as_str) else {
                continue;
            };
            let uid = self.id_map.uid_for_remote_id(remote_id);
            summaries.push(parse_jmap_summary(folder, uid, item));
        }
        Ok(summaries)
    }

    async fn fetch_message(
        &mut self,
        folder: &FolderPath,
        uid: MessageUid,
    ) -> Result<MessageDetail, MailError> {
        let remote_id = self.resolve_email_id(folder, uid).await?;
        let (_api_url, account_id) = self.ensure_session().await?;
        let resp = self
            .call_api(json!([[
                "Email/get",
                {
                    "accountId": account_id,
                    "ids": [remote_id],
                    "fetchTextBodyValues": true,
                    "fetchHTMLBodyValues": true,
                    "properties": [
                        "id", "subject", "from", "to", "cc", "receivedAt",
                        "keywords", "hasAttachment", "size", "preview",
                        "messageId", "inReplyTo", "references",
                        "textBody", "htmlBody", "bodyValues", "attachments"
                    ]
                },
                "m0"
            ]]))
            .await?;

        let item = resp.pointer("/methodResponses/0/1/list/0").ok_or_else(|| {
            MailError::MessageNotFound {
                folder: folder.clone(),
                uid,
            }
        })?;
        Ok(parse_jmap_detail(folder, uid, item))
    }

    async fn save_draft(
        &mut self,
        folder: Option<&FolderPath>,
        message: &OutgoingMessage,
    ) -> Result<(FolderPath, MessageUid), MailError> {
        let (_api_url, account_id) = self.ensure_session().await?;
        let target = match folder.cloned() {
            Some(f) => f,
            None => {
                self.find_mailbox_by_role(SpecialUse::Drafts, "drafts")
                    .await?
            }
        };
        let create_obj = build_jmap_email_object(&target, message, true);
        let resp = self
            .call_api(json!([[
                "Email/set",
                { "accountId": account_id, "create": { "d1": create_obj } },
                "s0"
            ]]))
            .await?;
        let remote_id = resp
            .pointer("/methodResponses/0/1/created/d1/id")
            .and_then(Value::as_str)
            .unwrap_or("jmap-draft");
        let uid = self.id_map.uid_for_remote_id(remote_id);
        Ok((target, uid))
    }

    async fn move_message(
        &mut self,
        from: &FolderPath,
        uid: MessageUid,
        to: &FolderPath,
    ) -> Result<Option<MessageUid>, MailError> {
        let remote_id = self.resolve_email_id(from, uid).await?;
        let (_api_url, account_id) = self.ensure_session().await?;
        let _ = self
            .call_api(json!([[
                "Email/set",
                {
                    "accountId": account_id,
                    "update": {
                        remote_id: {
                            "mailboxIds": { to.as_str(): true }
                        }
                    }
                },
                "mv0"
            ]]))
            .await?;
        Ok(Some(uid))
    }

    async fn append_message(
        &mut self,
        folder: Option<&FolderPath>,
        _raw_rfc5322: &[u8],
    ) -> Result<(FolderPath, MessageUid), MailError> {
        // `MailSender::send` 已通过 `EmailSubmission/set` 的 `onSuccessUpdateEmail` 归档至 Sent。
        let target = match folder.cloned() {
            Some(f) => f,
            None => self.find_mailbox_by_role(SpecialUse::Sent, "sent").await?,
        };
        Ok((target, MessageUid::new(1)?))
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
        let _ = self.ensure_session().await?;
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
        let (_api_url, account_id) = self.ensure_session().await?;
        let mut filter = json!({ "text": trimmed });
        if !folder.as_str().is_empty() && !folder.as_str().eq_ignore_ascii_case("ALL") {
            filter["inMailbox"] = json!(folder.as_str());
        }
        let resp = self
            .call_api(json!([
                [
                    "Email/query",
                    {
                        "accountId": account_id,
                        "filter": filter,
                        "sort": [{ "property": "receivedAt", "isAscending": false }],
                        "limit": limit
                    },
                    "q0"
                ],
                [
                    "Email/get",
                    {
                        "accountId": account_id,
                        "#ids": {
                            "resultOf": "q0",
                            "name": "Email/query",
                            "path": "/ids"
                        },
                        "properties": [
                            "id", "subject", "from", "to", "receivedAt",
                            "keywords", "hasAttachment", "size", "preview", "messageId"
                        ]
                    },
                    "g0"
                ]
            ]))
            .await?;

        let list = resp
            .pointer("/methodResponses/1/1/list")
            .or_else(|| resp.pointer("/methodResponses/0/1/list"))
            .and_then(Value::as_array);
        let Some(items) = list else {
            return Ok(Vec::new());
        };
        let mut summaries = Vec::with_capacity(items.len());
        for item in items {
            let Some(remote_id) = item.get("id").and_then(Value::as_str) else {
                continue;
            };
            let uid = self.id_map.uid_for_remote_id(remote_id);
            summaries.push(parse_jmap_summary(folder, uid, item));
        }
        Ok(summaries)
    }
}

impl MailSender for JmapBackend {
    async fn send(&self, message: &OutgoingMessage) -> Result<Vec<u8>, MailError> {
        let (api_url, account_id, _session) = Self::fetch_session(&self.http, &self.config).await?;
        let meta = Self::call_api_with_caps(
            &self.http,
            &self.config,
            &api_url,
            &[JMAP_CAP_CORE, JMAP_CAP_MAIL, JMAP_CAP_SUBMISSION],
            &json!([
                ["Identity/get", { "accountId": account_id }, "id0"],
                ["Mailbox/get", { "accountId": account_id }, "mb0"]
            ]),
        )
        .await?;

        let identity_id = meta
            .pointer("/methodResponses/0/1/list/0/id")
            .and_then(Value::as_str)
            .unwrap_or("default");
        let mailboxes = meta
            .pointer("/methodResponses/1/1/list")
            .and_then(Value::as_array);
        let find_role = |role: &str, fallback: &str| -> String {
            mailboxes
                .and_then(|list| {
                    list.iter().find(|item| {
                        item.get("role")
                            .and_then(Value::as_str)
                            .is_some_and(|r| r.eq_ignore_ascii_case(role))
                    })
                })
                .and_then(|item| item.get("id").and_then(Value::as_str))
                .unwrap_or(fallback)
                .to_owned()
        };
        let drafts_id = find_role("drafts", "drafts");
        let sent_id = find_role("sent", "sent");
        let drafts_folder = FolderPath::new(&drafts_id)?;
        let email_obj = build_jmap_email_object(&drafts_folder, message, true);

        let submit_resp = Self::call_api_with_caps(
            &self.http,
            &self.config,
            &api_url,
            &[JMAP_CAP_CORE, JMAP_CAP_MAIL, JMAP_CAP_SUBMISSION],
            &json!([
                [
                    "Email/set",
                    { "accountId": account_id, "create": { "e1": email_obj } },
                    "c0"
                ],
                [
                    "EmailSubmission/set",
                    {
                        "accountId": account_id,
                        "create": {
                            "sub1": {
                                "identityId": identity_id,
                                "emailId": "#e1"
                            }
                        },
                        "onSuccessUpdateEmail": {
                            "#sub1": {
                                "mailboxIds": { sent_id: true },
                                "keywords/$draft": null
                            }
                        }
                    },
                    "s0"
                ]
            ]),
        )
        .await?;

        if submit_resp
            .pointer("/methodResponses/1/1/notCreated/sub1")
            .is_some()
        {
            return Err(MailError::ProtocolError {
                protocol: "jmap",
                reason: "EmailSubmission/set rejected message".to_owned(),
            });
        }

        let fallback_from = EmailAddress::address_only("sender@jmap.local")?;
        let from = message.from.as_ref().unwrap_or(&fallback_from);
        build_raw_draft(from, message)
    }
}

/// 将 RFC 8621 Mailbox `role` 字段映射为领域 [`SpecialUse`]。
#[must_use]
pub fn map_jmap_role(role: &str) -> Option<SpecialUse> {
    match role.to_ascii_lowercase().as_str() {
        "inbox" => Some(SpecialUse::Inbox),
        "drafts" => Some(SpecialUse::Drafts),
        "sent" => Some(SpecialUse::Sent),
        "trash" => Some(SpecialUse::Trash),
        "junk" => Some(SpecialUse::Junk),
        "archive" => Some(SpecialUse::Archive),
        "all" => Some(SpecialUse::All),
        "flagged" => Some(SpecialUse::Flagged),
        _ => None,
    }
}

/// 构造标准 `JMAP` 请求信封（携带 `using` 能力列表与 `methodCalls`）。
#[must_use]
pub fn build_jmap_request(method_calls: &Value) -> Value {
    json!({
        "using": [JMAP_CAP_CORE, JMAP_CAP_MAIL],
        "methodCalls": method_calls,
    })
}

fn parse_jmap_summary(folder: &FolderPath, uid: MessageUid, item: &Value) -> MessageSummary {
    let subject = item
        .get("subject")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let date = item
        .get("receivedAt")
        .and_then(Value::as_str)
        .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok());
    let message_id = item
        .get("messageId")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(Value::as_str)
        .and_then(|s| MessageId::new(s).ok());
    let flags = parse_jmap_keywords(item.get("keywords"));
    let has_attachments = item
        .get("hasAttachment")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let size_bytes = item.get("size").and_then(Value::as_u64).unwrap_or(0);
    let preview = item
        .get("preview")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);

    MessageSummary {
        folder: folder.clone(),
        uid,
        message_id,
        subject,
        from: parse_jmap_addresses(item.get("from")),
        to: parse_jmap_addresses(item.get("to")),
        date,
        flags,
        has_attachments,
        size_bytes,
        preview,
    }
}

fn parse_jmap_detail(folder: &FolderPath, uid: MessageUid, item: &Value) -> MessageDetail {
    let summary = parse_jmap_summary(folder, uid, item);
    let body_values = item.get("bodyValues");
    let text_body = extract_body_value(item.get("textBody"), body_values);
    let html_body = extract_body_value(item.get("htmlBody"), body_values);
    let in_reply_to = item
        .get("inReplyTo")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(Value::as_str)
        .and_then(|s| MessageId::new(s).ok());
    let references = item
        .get("references")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .filter_map(|s| MessageId::new(s).ok())
                .collect()
        });
    let attachments = item
        .get("attachments")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .map(|att| AttachmentMeta {
                    filename: att
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("attachment")
                        .to_owned(),
                    content_type: att
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or("application/octet-stream")
                        .to_owned(),
                    size_bytes: att.get("size").and_then(Value::as_u64).unwrap_or(0),
                    part_id: att
                        .get("partId")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                })
                .collect()
        });

    MessageDetail {
        summary,
        cc: parse_jmap_addresses(item.get("cc")),
        in_reply_to,
        references,
        text_body,
        html_body,
        attachments,
    }
}

fn extract_body_value(parts: Option<&Value>, body_values: Option<&Value>) -> Option<String> {
    let part_id = parts?.as_array()?.first()?.get("partId")?.as_str()?;
    body_values?
        .get(part_id)?
        .get("value")?
        .as_str()
        .map(ToOwned::to_owned)
}

fn parse_jmap_addresses(val: Option<&Value>) -> Vec<EmailAddress> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|entry| {
            let email = entry.get("email")?.as_str()?;
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            EmailAddress::new(name, email).ok()
        })
        .collect()
}

fn parse_jmap_keywords(val: Option<&Value>) -> Vec<MessageFlag> {
    let Some(map) = val.and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut flags = Vec::new();
    if map.get("$seen").and_then(Value::as_bool).unwrap_or(false) {
        flags.push(MessageFlag::Seen);
    }
    if map
        .get("$flagged")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        flags.push(MessageFlag::Flagged);
    }
    if map.get("$draft").and_then(Value::as_bool).unwrap_or(false) {
        flags.push(MessageFlag::Draft);
    }
    if map
        .get("$answered")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        flags.push(MessageFlag::Answered);
    }
    flags
}

fn build_jmap_email_object(mailbox: &FolderPath, msg: &OutgoingMessage, is_draft: bool) -> Value {
    let to_json = |addrs: &[EmailAddress]| -> Vec<Value> {
        addrs
            .iter()
            .map(|a| json!({ "name": a.name(), "email": a.address() }))
            .collect()
    };
    let mut obj = json!({
        "mailboxIds": { mailbox.as_str(): true },
        "subject": msg.subject,
        "to": to_json(&msg.to),
        "cc": to_json(&msg.cc),
        "bcc": to_json(&msg.bcc),
    });
    if is_draft {
        obj["keywords"] = json!({ "$draft": true, "$seen": true });
    }
    if let Some(from) = &msg.from {
        obj["from"] = json!([{ "name": from.name(), "email": from.address() }]);
    }
    let mut body_values = serde_json::Map::new();
    if let Some(text) = &msg.text_body {
        obj["textBody"] = json!([{ "partId": "t1", "type": "text/plain" }]);
        body_values.insert("t1".to_owned(), json!({ "value": text }));
    }
    if let Some(html) = &msg.html_body {
        obj["htmlBody"] = json!([{ "partId": "h1", "type": "text/html" }]);
        body_values.insert("h1".to_owned(), json!({ "value": html }));
    }
    if !body_values.is_empty() {
        obj["bodyValues"] = Value::Object(body_values);
    }
    obj
}

#[allow(clippy::needless_pass_by_value)]
fn conn_err(err: reqwest::Error) -> MailError {
    MailError::ConnectionFailed {
        reason: format!("jmap request failed: {err}"),
    }
}

#[allow(clippy::needless_pass_by_value)]
fn proto_err(err: reqwest::Error) -> MailError {
    MailError::ProtocolError {
        protocol: "jmap",
        reason: format!("jmap decode failed: {err}"),
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    #[test]
    fn maps_jmap_roles_and_builds_request_envelope() {
        assert_eq!(map_jmap_role("inbox"), Some(SpecialUse::Inbox));
        assert_eq!(map_jmap_role("Drafts"), Some(SpecialUse::Drafts));
        assert_eq!(map_jmap_role("sent"), Some(SpecialUse::Sent));
        assert_eq!(map_jmap_role("custom"), None);

        let req = build_jmap_request(&json!([["Mailbox/get", {}, "c0"]]));
        let using = req["using"].as_array().unwrap();
        assert_eq!(using.len(), 2);
        assert_eq!(using[0], JMAP_CAP_CORE);
        assert_eq!(using[1], JMAP_CAP_MAIL);
    }

    async fn read_http(stream: &mut tokio::net::TcpStream) -> (String, String) {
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
                let head = String::from_utf8_lossy(&buf[..end]).into_owned();
                let body = String::from_utf8_lossy(&buf[end..end + content_len]).into_owned();
                return (head, body);
            }
        }
        (String::new(), String::new())
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn jmap_backend_full_lifecycle_against_mock_server() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let api_url = format!("http://{addr}/jmap/api");

        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let (head, body) = read_http(&mut stream).await;
                let resp_json = if head.starts_with("GET /.well-known/jmap") {
                    json!({
                        "apiUrl": api_url,
                        "primaryAccounts": {
                            JMAP_CAP_MAIL: "acc-1",
                            JMAP_CAP_SUBMISSION: "acc-1"
                        }
                    })
                } else {
                    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                    let first_method = parsed
                        .pointer("/methodCalls/0/0")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    match first_method {
                        "Mailbox/get" => json!({
                            "methodResponses": [[
                                "Mailbox/get",
                                {
                                    "list": [
                                        { "id": "mb-inbox", "name": "Inbox", "role": "inbox", "unreadEmails": 1, "totalEmails": 1 },
                                        { "id": "mb-drafts", "name": "Drafts", "role": "drafts" },
                                        { "id": "mb-sent", "name": "Sent", "role": "sent" }
                                    ]
                                },
                                "m0"
                            ]]
                        }),
                        "Email/query" => json!({
                            "methodResponses": [
                                ["Email/query", { "ids": ["em-100"] }, "q0"],
                                ["Email/get", {
                                    "list": [{
                                        "id": "em-100",
                                        "subject": "JMAP Welcome",
                                        "from": [{ "name": "Bob", "email": "bob@fastmail.test" }],
                                        "to": [{ "email": "alice@fastmail.test" }],
                                        "receivedAt": "2026-12-20T00:00:00Z",
                                        "keywords": { "$seen": true },
                                        "hasAttachment": false,
                                        "size": 256,
                                        "preview": "Hello from JMAP",
                                        "messageId": ["<jm1@fastmail.test>"]
                                    }]
                                }, "g0"]
                            ]
                        }),
                        "Email/get" => json!({
                            "methodResponses": [[
                                "Email/get",
                                {
                                    "list": [{
                                        "id": "em-100",
                                        "subject": "JMAP Welcome",
                                        "from": [{ "email": "bob@fastmail.test" }],
                                        "to": [{ "email": "alice@fastmail.test" }],
                                        "receivedAt": "2026-12-20T00:00:00Z",
                                        "keywords": { "$seen": true },
                                        "hasAttachment": false,
                                        "size": 256,
                                        "preview": "Hello from JMAP",
                                        "textBody": [{ "partId": "p1" }],
                                        "bodyValues": { "p1": { "value": "Full JMAP text body" } },
                                        "attachments": []
                                    }]
                                },
                                "m0"
                            ]]
                        }),
                        "Email/set" => {
                            let is_submit =
                                parsed.pointer("/methodCalls/1/0").and_then(Value::as_str)
                                    == Some("EmailSubmission/set");
                            if is_submit {
                                json!({
                                    "methodResponses": [
                                        ["Email/set", { "created": { "e1": { "id": "em-sent" } } }, "c0"],
                                        ["EmailSubmission/set", { "created": { "sub1": { "id": "sub-1" } } }, "s0"]
                                    ]
                                })
                            } else {
                                json!({
                                    "methodResponses": [[
                                        "Email/set",
                                        { "created": { "d1": { "id": "em-draft" } } },
                                        "s0"
                                    ]]
                                })
                            }
                        }
                        "Identity/get" => json!({
                            "methodResponses": [
                                ["Identity/get", { "list": [{ "id": "id-main" }] }, "id0"],
                                ["Mailbox/get", { "list": [
                                    { "id": "mb-drafts", "role": "drafts" },
                                    { "id": "mb-sent", "role": "sent" }
                                ]}, "mb0"]
                            ]
                        }),
                        _ => json!({ "methodResponses": [] }),
                    }
                };
                let payload = resp_json.to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.flush().await;
            }
        });

        let mut backend = JmapBackend::new(JmapConfig {
            server_url: format!("http://{addr}"),
            token: SecretValue::new("jmap-tok"),
        })
        .unwrap();

        let folders = backend.list_folders().await.unwrap();
        assert_eq!(folders.len(), 3);
        let inbox = FolderPath::new("mb-inbox").unwrap();
        let sent = FolderPath::new("mb-sent").unwrap();

        let summaries = backend.fetch_summaries(&inbox, 10, 0).await.unwrap();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].subject, "JMAP Welcome");
        let uid = summaries[0].uid;

        let detail = backend.fetch_message(&inbox, uid).await.unwrap();
        assert_eq!(detail.text_body.as_deref(), Some("Full JMAP text body"));

        let out_msg = OutgoingMessage {
            from: Some(EmailAddress::address_only("alice@fastmail.test").unwrap()),
            to: vec![EmailAddress::address_only("bob@fastmail.test").unwrap()],
            cc: vec![],
            bcc: vec![],
            subject: "Reply".to_owned(),
            text_body: Some("hi".to_owned()),
            html_body: None,
            in_reply_to: None,
            references: vec![],
            attachments: vec![],
            save_to: None,
        };
        let (draft_folder, _) = backend.save_draft(None, &out_msg).await.unwrap();
        assert_eq!(draft_folder.as_str(), "mb-drafts");

        assert_eq!(
            backend.move_message(&inbox, uid, &sent).await.unwrap(),
            Some(uid)
        );

        let report = backend.sync_folder(&inbox, None).await.unwrap();
        assert_eq!(report.new_messages.len(), 1);

        let hits = backend
            .search_messages(&inbox, "Welcome", 10)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].subject, "JMAP Welcome");

        let sent_raw = MailSender::send(&backend, &out_msg).await.unwrap();
        assert_ne!(sent_raw, [] as [u8; 0]);

        server.abort();
    }
}
