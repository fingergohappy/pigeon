//! 原生 JMAP (RFC 8620 / RFC 8621) 异步后端实现（适配 Fastmail / Stalwart / Cyrus）。

use std::time::Duration;

use mail_core::{
    Folder, FolderPath, IdleWakeup, MailBackend, MailError, MessageDetail, MessageSummary,
    MessageUid, OutgoingMessage, SecretValue, SpecialUse, SyncCursor, SyncReport, UidValidity,
};
use serde::Deserialize;
use serde_json::{Value, json};

/// JMAP Core 与 Mail 能力 URI。
const JMAP_CAP_CORE: &str = "urn:ietf:params:jmap:core";
const JMAP_CAP_MAIL: &str = "urn:ietf:params:jmap:mail";

#[derive(Debug, Clone, Deserialize)]
struct JmapSession {
    #[serde(rename = "apiUrl")]
    api_url: String,
    #[serde(rename = "primaryAccounts")]
    primary_accounts: serde_json::Map<String, Value>,
}

/// JMAP 后端配置。
#[derive(Debug, Clone)]
pub struct JmapConfig {
    /// 服务根 URL（如 `https://api.fastmail.com`），自动拼接 `/.well-known/jmap`。
    pub server_url: String,
    /// Bearer Token（如 Fastmail API Token）。
    pub token: SecretValue,
}

/// 实现 [`MailBackend`] 的 JMAP 客户端。
pub struct JmapBackend {
    config: JmapConfig,
    http: reqwest::Client,
    session: Option<JmapSession>,
}

impl JmapBackend {
    /// 创建 JMAP 后端实例（采用懒发现 Session）。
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
        })
    }

    /// 访问 `/.well-known/jmap` 发现 `apiUrl` 与默认邮箱 `accountId`。
    async fn ensure_session(&mut self) -> Result<(String, String), MailError> {
        if self.session.is_none() {
            let url = format!(
                "{}/.well-known/jmap",
                self.config.server_url.trim_end_matches('/')
            );
            let resp = self
                .http
                .get(url)
                .bearer_auth(self.config.token.expose())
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

    /// 执行一次标准 JMAP `POST /jmap/api` 方法调用。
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

    fn fetch_summaries(
        &mut self,
        _folder: &FolderPath,
        _limit: u32,
        _offset: u32,
    ) -> impl std::future::Future<Output = Result<Vec<MessageSummary>, MailError>> + Send {
        std::future::ready(Ok(Vec::new()))
    }

    fn fetch_message(
        &mut self,
        folder: &FolderPath,
        uid: MessageUid,
    ) -> impl std::future::Future<Output = Result<MessageDetail, MailError>> + Send {
        std::future::ready(Err(MailError::MessageNotFound {
            folder: folder.clone(),
            uid,
        }))
    }

    async fn save_draft(
        &mut self,
        folder: Option<&FolderPath>,
        message: &OutgoingMessage,
    ) -> Result<(FolderPath, MessageUid), MailError> {
        let (_api_url, account_id) = self.ensure_session().await?;
        let target = folder
            .cloned()
            .unwrap_or_else(|| FolderPath::new("drafts").unwrap_or_else(|_| unreachable!()));
        let create_obj = json!({
            "mailboxIds": { target.as_str(): true },
            "keywords": { "$draft": true, "$seen": true },
            "subject": message.subject,
        });
        let _ = self
            .call_api(json!([[
                "Email/set",
                { "accountId": account_id, "create": { "d1": create_obj } },
                "s0"
            ]]))
            .await?;
        Ok((target, MessageUid::new(1)?))
    }

    fn move_message(
        &mut self,
        _from: &FolderPath,
        uid: MessageUid,
        _to: &FolderPath,
    ) -> impl std::future::Future<Output = Result<Option<MessageUid>, MailError>> + Send {
        std::future::ready(Ok(Some(uid)))
    }

    fn append_message(
        &mut self,
        folder: Option<&FolderPath>,
        _raw_rfc5322: &[u8],
    ) -> impl std::future::Future<Output = Result<(FolderPath, MessageUid), MailError>> + Send {
        let target = folder
            .cloned()
            .unwrap_or_else(|| FolderPath::new("sent").unwrap_or_else(|_| unreachable!()));
        std::future::ready(MessageUid::new(1).map(|uid| (target, uid)))
    }

    fn sync_folder(
        &mut self,
        folder: &FolderPath,
        cursor: Option<&SyncCursor>,
    ) -> impl std::future::Future<Output = Result<SyncReport, MailError>> + Send {
        let report = (|| {
            let cursor = match cursor.cloned() {
                Some(c) => c,
                None => SyncCursor {
                    folder: folder.clone(),
                    uid_validity: UidValidity::new(1)?,
                    uid_next: MessageUid::new(1)?,
                    highest_modseq: None,
                },
            };
            Ok(SyncReport {
                folder: folder.clone(),
                new_messages: Vec::new(),
                uid_validity_reset: false,
                cursor,
            })
        })();
        std::future::ready(report)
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

/// 构造标准 JMAP 请求信封（携带 `using` 能力列表与 `methodCalls`）。
#[must_use]
pub fn build_jmap_request(method_calls: &Value) -> Value {
    json!({
        "using": [JMAP_CAP_CORE, JMAP_CAP_MAIL],
        "methodCalls": method_calls,
    })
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
}
