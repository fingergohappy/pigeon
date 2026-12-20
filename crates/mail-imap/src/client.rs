//! 基于 `async-imap` + 纯 `rustls` 的异步 IMAP 后端实现（零 OpenSSL）。
//!
//! [`ImapBackend`] 独占一个可选的 `ImapSession` 连接，外部通过 `AccountActor`
//! 以 `&mut self` 串行访问，因此完全不需要 `Arc<Mutex<...>>`。

use std::sync::Arc;
use std::time::Duration;

use async_imap::Session;
use async_imap::types::Fetch;
use futures_util::TryStreamExt;
use mail_core::{
    AccountId, Folder, FolderPath, MailBackend, MailError, MessageDetail, MessageSummary,
    MessageUid, OutgoingMessage, SecretValue,
};
use rustls::ClientConfig;
use rustls::RootCertStore;
use rustls_pki_types::ServerName;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tracing::{debug, info};

use crate::config::{ImapConfig, ImapSecurity};
use crate::draft::build_raw_draft;
use crate::parser::{map_imap_flag, parse_raw_message};
use crate::special_use::{detect_special_use, find_drafts_folder, find_sent_folder};

/// 内部传输层会话枚举：按配置选择隐式 TLS 或明文 TCP。
enum ImapSession {
    Tls(Box<Session<TlsStream<TcpStream>>>),
    Plain(Box<Session<TcpStream>>),
}

/// 实现 [`MailBackend`] 的纯原生异步 IMAP 客户端。
pub struct ImapBackend {
    account_id: AccountId,
    config: ImapConfig,
    secret: SecretValue,
    session: Option<ImapSession>,
}

impl ImapBackend {
    /// 创建 IMAP 后端实例（采用懒连接，首次调用业务方法时才真正建连并认证）。
    #[must_use]
    pub fn new(account_id: AccountId, config: ImapConfig, secret: SecretValue) -> Self {
        Self {
            account_id,
            config,
            secret,
            session: None,
        }
    }

    /// 确保当前持有已认证的 IMAP 会话；若尚未连接则按配置建立 TLS/TCP 并执行 `LOGIN`。
    async fn ensure_connected(&mut self) -> Result<&mut ImapSession, MailError> {
        if self.session.is_none() {
            let new_session = self.connect_and_login().await?;
            self.session = Some(new_session);
        }
        // 上面已经保证 `self.session` 为 `Some`。
        self.session
            .as_mut()
            .ok_or_else(|| MailError::Internal("imap session missing after connect".to_owned()))
    }

    /// 实际执行 TCP 建连、可选 rustls 握手以及 IMAP `LOGIN`。
    async fn connect_and_login(&self) -> Result<ImapSession, MailError> {
        let addr = format!("{}:{}", self.config.host, self.config.port);
        let timeout = Duration::from_secs(self.config.connect_timeout_secs);

        let tcp = tokio::time::timeout(timeout, TcpStream::connect(&addr))
            .await
            .map_err(|_| MailError::ConnectionFailed {
                reason: format!("imap connect timeout to `{addr}`"),
            })?
            .map_err(|err| MailError::ConnectionFailed {
                reason: format!("imap tcp connect to `{addr}` failed: {err}"),
            })?;

        match self.config.security {
            ImapSecurity::Tls => {
                let tls_config = build_tls_client_config()?;
                let connector = TlsConnector::from(tls_config);
                let server_name =
                    ServerName::try_from(self.config.host.clone()).map_err(|err| {
                        MailError::InvalidInput {
                            field: "imap.host",
                            reason: format!(
                                "invalid TLS server name `{}`: {err}",
                                self.config.host
                            ),
                        }
                    })?;
                let tls_stream = tokio::time::timeout(timeout, connector.connect(server_name, tcp))
                    .await
                    .map_err(|_| MailError::ConnectionFailed {
                        reason: format!("imap TLS handshake timeout to `{addr}`"),
                    })?
                    .map_err(|err| MailError::ConnectionFailed {
                        reason: format!("imap TLS handshake failed: {err}"),
                    })?;

                let mut client = async_imap::Client::new(tls_stream);
                let _greeting =
                    client
                        .read_response()
                        .await
                        .map_err(|err| MailError::ProtocolError {
                            protocol: "imap",
                            reason: format!("failed to read server greeting: {err}"),
                        })?;
                let session = client
                    .login(&self.config.username, self.secret.expose())
                    .await
                    .map_err(|(err, _)| MailError::AuthFailed {
                        account: self.account_id.clone(),
                        reason: err.to_string(),
                    })?;
                info!(account = %self.account_id, host = %self.config.host, "imap TLS login ok");
                Ok(ImapSession::Tls(Box::new(session)))
            }
            ImapSecurity::Plaintext => {
                let mut client = async_imap::Client::new(tcp);
                let _greeting =
                    client
                        .read_response()
                        .await
                        .map_err(|err| MailError::ProtocolError {
                            protocol: "imap",
                            reason: format!("failed to read server greeting: {err}"),
                        })?;
                let session = client
                    .login(&self.config.username, self.secret.expose())
                    .await
                    .map_err(|(err, _)| MailError::AuthFailed {
                        account: self.account_id.clone(),
                        reason: err.to_string(),
                    })?;
                info!(account = %self.account_id, host = %self.config.host, "imap plaintext login ok");
                Ok(ImapSession::Plain(Box::new(session)))
            }
        }
    }

    /// 丢弃当前可能已损坏的会话，使下次操作自动重新建连。
    fn reset_session(&mut self) {
        self.session = None;
    }
}

impl MailBackend for ImapBackend {
    async fn list_folders(&mut self) -> Result<Vec<Folder>, MailError> {
        let session = self.ensure_connected().await?;
        let res = match session {
            ImapSession::Tls(s) => list_folders_inner(s).await,
            ImapSession::Plain(s) => list_folders_inner(s).await,
        };
        if res.is_err() {
            self.reset_session();
        }
        res
    }

    async fn fetch_summaries(
        &mut self,
        folder: &FolderPath,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MessageSummary>, MailError> {
        let session = self.ensure_connected().await?;
        let res = match session {
            ImapSession::Tls(s) => fetch_summaries_inner(s, folder, limit, offset).await,
            ImapSession::Plain(s) => fetch_summaries_inner(s, folder, limit, offset).await,
        };
        if res.is_err() {
            self.reset_session();
        }
        res
    }

    async fn fetch_message(
        &mut self,
        folder: &FolderPath,
        uid: MessageUid,
    ) -> Result<MessageDetail, MailError> {
        let session = self.ensure_connected().await?;
        let res = match session {
            ImapSession::Tls(s) => fetch_message_inner(s, folder, uid).await,
            ImapSession::Plain(s) => fetch_message_inner(s, folder, uid).await,
        };
        if res.is_err() {
            self.reset_session();
        }
        res
    }

    async fn save_draft(
        &mut self,
        folder: Option<&FolderPath>,
        message: &OutgoingMessage,
    ) -> Result<(FolderPath, MessageUid), MailError> {
        // 先构造 MIME 草稿 bytes，再连接服务器写入，避免文件读取失败占用远端会话。
        let raw_draft = build_raw_draft(&self.config.email, message)?;
        let explicit_target = folder.or(message.save_to.as_ref()).cloned();

        let target_folder = if let Some(path) = explicit_target {
            path
        } else {
            // 未显式指定时，遵循 RFC 6154 自动发现 `\Drafts` 目录。
            let folders = self.list_folders().await?;
            find_drafts_folder(&folders).ok_or_else(|| {
                MailError::FolderNotFound(
                    FolderPath::new("Drafts").unwrap_or_else(|_| unreachable!()),
                )
            })?
        };

        let session = self.ensure_connected().await?;
        let res = match session {
            ImapSession::Tls(s) => append_draft_inner(s, &target_folder, &raw_draft).await,
            ImapSession::Plain(s) => append_draft_inner(s, &target_folder, &raw_draft).await,
        };
        if res.is_err() {
            self.reset_session();
        }
        res.map(|uid| (target_folder, uid))
    }

    async fn move_message(
        &mut self,
        from: &FolderPath,
        uid: MessageUid,
        to: &FolderPath,
    ) -> Result<Option<MessageUid>, MailError> {
        let session = self.ensure_connected().await?;
        let res = match session {
            ImapSession::Tls(s) => move_message_inner(s, from, uid, to).await,
            ImapSession::Plain(s) => move_message_inner(s, from, uid, to).await,
        };
        if res.is_err() {
            self.reset_session();
        }
        res
    }

    async fn append_message(
        &mut self,
        folder: Option<&FolderPath>,
        raw_rfc5322: &[u8],
    ) -> Result<(FolderPath, MessageUid), MailError> {
        let target_folder = if let Some(path) = folder.cloned() {
            path
        } else {
            let folders = self.list_folders().await?;
            find_sent_folder(&folders).ok_or_else(|| {
                MailError::FolderNotFound(
                    FolderPath::new("Sent").unwrap_or_else(|_| unreachable!()),
                )
            })?
        };

        let session = self.ensure_connected().await?;
        let res = match session {
            ImapSession::Tls(s) => {
                append_with_flags_inner(s, &target_folder, "(\\Seen)", raw_rfc5322).await
            }
            ImapSession::Plain(s) => {
                append_with_flags_inner(s, &target_folder, "(\\Seen)", raw_rfc5322).await
            }
        };
        if res.is_err() {
            self.reset_session();
        }
        res.map(|uid| (target_folder, uid))
    }
}

/// 构建纯 `rustls` 客户端配置（显式使用 `ring` 密码学 provider + Mozilla 根证书）。
fn build_tls_client_config() -> Result<Arc<ClientConfig>, MailError> {
    let mut root_store = RootCertStore::empty();
    root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());

    // 显式选用纯 Rust `ring` provider，避免 Linux 交叉编译引入 CMake/aws-lc-sys 依赖。
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|err| MailError::Internal(format!("rustls protocol config failed: {err}")))?
        .with_root_certificates(root_store)
        .with_no_client_auth();

    Ok(Arc::new(config))
}

/// 泛型实现 `LIST "" "*"` 并映射为 [`Folder`] 列表（同时复用在 TLS 与 Plain 会话上）。
async fn list_folders_inner<T>(session: &mut Session<T>) -> Result<Vec<Folder>, MailError>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + std::fmt::Debug,
{
    let names_stream = session.list(Some(""), Some("*")).await.map_err(imap_err)?;
    let names: Vec<_> = names_stream.try_collect().await.map_err(imap_err)?;

    let mut folders = Vec::with_capacity(names.len());
    for entry in names {
        let raw_name = entry.name();
        let Ok(path) = FolderPath::new(raw_name) else {
            continue;
        };
        let attrs = entry.attributes();
        let selectable = !attrs
            .iter()
            .any(|a| matches!(a, async_imap::types::NameAttribute::NoSelect));
        let special_use = detect_special_use(attrs, raw_name);
        let delimiter = entry.delimiter().and_then(|d| d.chars().next());
        let display_name = delimiter
            .and_then(|sep| raw_name.rsplit(sep).next())
            .unwrap_or(raw_name)
            .to_owned();

        folders.push(Folder {
            path,
            name: display_name,
            special_use,
            delimiter,
            selectable,
            unread_count: None,
            total_count: None,
        });
    }

    Ok(folders)
}

/// 泛型实现按 UID 倒序分页拉取邮件头摘要（使用 `BODY.PEEK[HEADER]`，绝不误标已读）。
async fn fetch_summaries_inner<T>(
    session: &mut Session<T>,
    folder: &FolderPath,
    limit: u32,
    offset: u32,
) -> Result<Vec<MessageSummary>, MailError>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + std::fmt::Debug,
{
    session.examine(folder.as_str()).await.map_err(imap_err)?;
    let all_uids = session.uid_search("ALL").await.map_err(imap_err)?;
    let mut uids: Vec<u32> = all_uids.into_iter().collect();
    // 按 UID 降序，让最新邮件排在最前面。
    uids.sort_unstable_by(|a, b| b.cmp(a));

    let start = usize::try_from(offset).unwrap_or(usize::MAX);
    if start >= uids.len() || limit == 0 {
        return Ok(Vec::new());
    }
    let end = start.saturating_add(usize::try_from(limit).unwrap_or(usize::MAX));
    let page = &uids[start..uids.len().min(end)];
    let uid_set = page
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");

    let fetches: Vec<Fetch> = session
        .uid_fetch(&uid_set, "(UID FLAGS RFC822.SIZE BODY.PEEK[HEADER])")
        .await
        .map_err(imap_err)?
        .try_collect()
        .await
        .map_err(imap_err)?;

    let mut summaries = Vec::with_capacity(fetches.len());
    for fetch in fetches {
        let Some(raw_uid) = fetch.uid else { continue };
        let Ok(uid) = MessageUid::new(raw_uid) else {
            continue;
        };
        let flags = fetch.flags().map(map_imap_flag).collect();
        let size_bytes = u64::from(fetch.size.unwrap_or(0));
        let header_bytes = fetch.header().unwrap_or(&[]);
        match parse_raw_message(folder, uid, flags, size_bytes, header_bytes) {
            Ok(detail) => summaries.push(detail.summary),
            Err(err) => {
                debug!(folder = %folder, uid = %uid, error = %err, "skipping unparseable header");
            }
        }
    }

    summaries.sort_unstable_by_key(|s| std::cmp::Reverse(s.uid));
    Ok(summaries)
}

/// 泛型实现读取单封完整邮件（`BODY.PEEK[]` 不修改 `\Seen` 状态）。
async fn fetch_message_inner<T>(
    session: &mut Session<T>,
    folder: &FolderPath,
    uid: MessageUid,
) -> Result<MessageDetail, MailError>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + std::fmt::Debug,
{
    session.examine(folder.as_str()).await.map_err(imap_err)?;
    let fetches: Vec<Fetch> = session
        .uid_fetch(uid.to_string(), "(UID FLAGS RFC822.SIZE BODY.PEEK[])")
        .await
        .map_err(imap_err)?
        .try_collect()
        .await
        .map_err(imap_err)?;

    let Some(fetch) = fetches.into_iter().next() else {
        return Err(MailError::MessageNotFound {
            folder: folder.clone(),
            uid,
        });
    };
    let flags = fetch.flags().map(map_imap_flag).collect();
    let size_bytes = u64::from(fetch.size.unwrap_or(0));
    let raw = fetch.body().ok_or_else(|| MailError::ProtocolError {
        protocol: "imap",
        reason: format!("server returned empty body for uid={uid} in `{folder}`"),
    })?;

    parse_raw_message(folder, uid, flags, size_bytes, raw)
}

/// 泛型实现原位写入标准草稿：`APPEND <drafts> (\Draft \Seen) <mime bytes>`。
async fn append_draft_inner<T>(
    session: &mut Session<T>,
    folder: &FolderPath,
    raw_draft: &[u8],
) -> Result<MessageUid, MailError>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + std::fmt::Debug,
{
    append_with_flags_inner(session, folder, "(\\Draft \\Seen)", raw_draft).await
}

/// 泛型实现带自定义 IMAP Flags 的 `APPEND` 并返回写入后的 UID。
async fn append_with_flags_inner<T>(
    session: &mut Session<T>,
    folder: &FolderPath,
    flags: &str,
    raw_bytes: &[u8],
) -> Result<MessageUid, MailError>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + std::fmt::Debug,
{
    session
        .append(folder.as_str(), Some(flags), None, raw_bytes)
        .await
        .map_err(imap_err)?;

    // 兼容性最好的做法：APPEND 后检查目录内最新 UID（不强依赖服务器返回 APPENDUID）。
    let mailbox = session.examine(folder.as_str()).await.map_err(imap_err)?;
    if let Ok(uids) = session.uid_search("ALL").await
        && let Some(max_uid) = uids.into_iter().max()
        && let Ok(uid) = MessageUid::new(max_uid)
    {
        return Ok(uid);
    }

    let fallback = mailbox.uid_next.and_then(|n| n.checked_sub(1)).unwrap_or(1);
    MessageUid::new(fallback.max(1))
}

/// 泛型实现邮件移动：优先使用 RFC 6851 `UID MOVE`，否则回退到 `COPY + DELETE + EXPUNGE`。
async fn move_message_inner<T>(
    session: &mut Session<T>,
    from: &FolderPath,
    uid: MessageUid,
    to: &FolderPath,
) -> Result<Option<MessageUid>, MailError>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + std::fmt::Debug,
{
    let caps = session.capabilities().await.map_err(imap_err)?;
    let supports_move = caps.has_str("MOVE");

    session.select(from.as_str()).await.map_err(imap_err)?;
    let uid_str = uid.to_string();

    if supports_move {
        session
            .uid_mv(&uid_str, to.as_str())
            .await
            .map_err(imap_err)?;
        return Ok(None);
    }

    // 标准回退路径：复制到目标目录 → 源邮件打 `\Deleted` → 仅驱逐该 UID（若无 UIDPLUS 则整箱 expunge）。
    session
        .uid_copy(&uid_str, to.as_str())
        .await
        .map_err(imap_err)?;
    let _ = session
        .uid_store(&uid_str, "+FLAGS.SILENT (\\Deleted)")
        .await
        .map_err(imap_err)?
        .try_collect::<Vec<_>>()
        .await
        .map_err(imap_err)?;

    if caps.has_str("UIDPLUS") {
        let _ = session
            .uid_expunge(&uid_str)
            .await
            .map_err(imap_err)?
            .try_collect::<Vec<_>>()
            .await
            .map_err(imap_err)?;
    } else {
        let _ = session
            .expunge()
            .await
            .map_err(imap_err)?
            .try_collect::<Vec<_>>()
            .await
            .map_err(imap_err)?;
    }

    Ok(None)
}

/// 将 `async-imap` 错误统一包装为 [`MailError::ProtocolError`]。
#[allow(clippy::needless_pass_by_value)]
fn imap_err(err: async_imap::error::Error) -> MailError {
    MailError::ProtocolError {
        protocol: "imap",
        reason: err.to_string(),
    }
}
