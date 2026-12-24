//! 基于 `async-imap` + 纯 `rustls` 的异步 IMAP 后端实现（零 OpenSSL）。
//!
//! [`ImapBackend`] 独占一个可选的 `ImapSession` 连接，外部通过 `AccountActor`
//! 以 `&mut self` 串行访问，因此完全不需要 `Arc<Mutex<...>>`。

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use async_imap::Session;
use async_imap::extensions::idle::IdleResponse;
use async_imap::types::Fetch;
use futures_util::TryStreamExt;
use mail_core::{
    AccessTokenProvider, AccountId, AttachmentData, Folder, FolderPath, IdleWakeup, MailBackend,
    MailError, MessageDetail, MessageSummary, MessageUid, ModSeq, OutgoingMessage, SecretValue,
    SyncCursor, SyncReport, UidValidity,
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
use crate::parser::{
    extract_attachment_from_raw, map_imap_flag, parse_header_summary, parse_raw_message,
};
use crate::special_use::{detect_special_use, find_drafts_folder, find_sent_folder};
use crate::utf7::decode_modified_utf7;

/// 内部传输层会话枚举：按配置选择隐式 TLS 或明文 TCP。
enum ImapSession {
    Tls(Box<Session<TlsStream<TcpStream>>>),
    Plain(Box<Session<TcpStream>>),
}

/// 静态 token 包装器，用于兼容 [`ImapBackend::new_with_xoauth2`] 调用。
struct StaticTokenProvider(SecretValue);

impl AccessTokenProvider for StaticTokenProvider {
    fn get_access_token(
        &self,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<SecretValue, MailError>> + Send + '_>,
    > {
        let token = self.0.clone();
        Box::pin(async move { Ok(token) })
    }
}

/// IMAP 认证方式（静态密码 / App Password 或动态 `OAuth2` `XOAUTH2` 提供者）。
#[derive(Clone)]
pub enum ImapAuth {
    /// 传统 `LOGIN` 密码 / App Password。
    Password(SecretValue),
    /// `AUTHENTICATE XOAUTH2`（每次建连/重连动态向提供者获取有效 `access_token`）。
    XOAuth2(Arc<dyn AccessTokenProvider>),
}

/// 实现 `async_imap::Authenticator` 的 `XOAUTH2` SASL 认证器。
struct XOAuth2Authenticator {
    payload: String,
}

impl async_imap::Authenticator for XOAuth2Authenticator {
    type Response = String;

    fn process(&mut self, _data: &[u8]) -> Self::Response {
        self.payload.clone()
    }
}

/// 列表/搜索精简头字段查询（剔除冗长 `Received`/`DKIM`/`ARC` 头，显著减少跨境流量）。
const SUMMARY_FETCH_QUERY: &str = "(UID FLAGS RFC822.SIZE BODY.PEEK[HEADER.FIELDS (FROM TO SUBJECT DATE MESSAGE-ID CONTENT-TYPE)])";

/// 单个常规 IMAP 读写/同步操作默认超时时间（防止半开连接永久挂死 Actor）。
const IMAP_OP_TIMEOUT: Duration = Duration::from_secs(45);
/// 单次附件按需拉取超时（大附件适当放宽至 90 秒）。
const IMAP_ATTACHMENT_TIMEOUT: Duration = Duration::from_secs(90);
/// 轻量控制指令（`EXAMINE` / `NOOP` / `IDLE init` / `DONE`）默认超时时间。
const IMAP_QUICK_TIMEOUT: Duration = Duration::from_secs(15);

/// 为 IMAP 异步操作统一包装超时保护。
async fn with_imap_timeout<T>(
    dur: Duration,
    op: &'static str,
    fut: impl Future<Output = Result<T, MailError>>,
) -> Result<T, MailError> {
    match tokio::time::timeout(dur, fut).await {
        Ok(res) => res,
        Err(_) => Err(MailError::ConnectionFailed {
            reason: format!("imap `{op}` timed out after {}s", dur.as_secs()),
        }),
    }
}

/// 实现 [`MailBackend`] 的纯原生异步 IMAP 客户端。
pub struct ImapBackend {
    account_id: AccountId,
    config: ImapConfig,
    auth: ImapAuth,
    session: Option<ImapSession>,
    /// 当前会话已选中的目录及是否为读写模式（`(folder, read_write)`），避免重复发送 `EXAMINE`/`SELECT`。
    selected_folder: Option<(FolderPath, bool)>,
}

impl ImapBackend {
    /// 使用密码 / App Password 创建 IMAP 后端实例（懒连接）。
    #[must_use]
    pub fn new(account_id: AccountId, config: ImapConfig, secret: SecretValue) -> Self {
        Self {
            account_id,
            config,
            auth: ImapAuth::Password(secret),
            session: None,
            selected_folder: None,
        }
    }

    /// 使用静态 `OAuth2` `access_token`（`AUTHENTICATE XOAUTH2`）创建 IMAP 后端实例。
    #[must_use]
    pub fn new_with_xoauth2(
        account_id: AccountId,
        config: ImapConfig,
        access_token: SecretValue,
    ) -> Self {
        Self::new_with_xoauth2_provider(
            account_id,
            config,
            Arc::new(StaticTokenProvider(access_token)),
        )
    }

    /// 使用动态 [`AccessTokenProvider`]（`AUTHENTICATE XOAUTH2`）创建 IMAP 后端实例。
    ///
    /// 每次建连或重连都会重新调用 `provider.get_access_token()`，防止长跑 Daemon 令牌过期。
    #[must_use]
    pub fn new_with_xoauth2_provider(
        account_id: AccountId,
        config: ImapConfig,
        provider: Arc<dyn AccessTokenProvider>,
    ) -> Self {
        Self {
            account_id,
            config,
            auth: ImapAuth::XOAuth2(provider),
            session: None,
            selected_folder: None,
        }
    }

    /// 确保当前持有已认证的 IMAP 会话；若尚未连接则按配置建立 TLS/TCP 并执行 `LOGIN`。
    async fn ensure_connected(&mut self) -> Result<&mut ImapSession, MailError> {
        if self.session.is_none() {
            let new_session = self.connect_and_login().await?;
            self.session = Some(new_session);
            self.selected_folder = None;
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
                let _greeting = tokio::time::timeout(timeout, client.read_response())
                    .await
                    .map_err(|_| MailError::ConnectionFailed {
                        reason: format!("imap TLS greeting timeout from `{addr}`"),
                    })?
                    .map_err(|err| MailError::ProtocolError {
                        protocol: "imap",
                        reason: format!("failed to read server greeting: {err}"),
                    })?;
                let session = tokio::time::timeout(
                    timeout,
                    authenticate_client(
                        client,
                        &self.account_id,
                        &self.config.username,
                        &self.auth,
                    ),
                )
                .await
                .map_err(|_| MailError::ConnectionFailed {
                    reason: format!("imap TLS auth timeout to `{addr}`"),
                })??;
                info!(account = %self.account_id, host = %self.config.host, "imap TLS login ok");
                Ok(ImapSession::Tls(Box::new(session)))
            }
            ImapSecurity::Plaintext => {
                let mut client = async_imap::Client::new(tcp);
                let _greeting = tokio::time::timeout(timeout, client.read_response())
                    .await
                    .map_err(|_| MailError::ConnectionFailed {
                        reason: format!("imap plaintext greeting timeout from `{addr}`"),
                    })?
                    .map_err(|err| MailError::ProtocolError {
                        protocol: "imap",
                        reason: format!("failed to read server greeting: {err}"),
                    })?;
                let session = tokio::time::timeout(
                    timeout,
                    authenticate_client(
                        client,
                        &self.account_id,
                        &self.config.username,
                        &self.auth,
                    ),
                )
                .await
                .map_err(|_| MailError::ConnectionFailed {
                    reason: format!("imap plaintext auth timeout to `{addr}`"),
                })??;
                info!(account = %self.account_id, host = %self.config.host, "imap plaintext login ok");
                Ok(ImapSession::Plain(Box::new(session)))
            }
        }
    }

    /// 丢弃当前可能已损坏的会话，使下次操作自动重新建连。
    fn reset_session(&mut self) {
        self.session = None;
        self.selected_folder = None;
    }
}

impl MailBackend for ImapBackend {
    async fn list_folders(&mut self) -> Result<Vec<Folder>, MailError> {
        let session = self.ensure_connected().await?;
        let res = match session {
            ImapSession::Tls(s) => {
                with_imap_timeout(IMAP_OP_TIMEOUT, "list_folders", list_folders_inner(s)).await
            }
            ImapSession::Plain(s) => {
                with_imap_timeout(IMAP_OP_TIMEOUT, "list_folders", list_folders_inner(s)).await
            }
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
            ImapSession::Tls(s) => {
                with_imap_timeout(
                    IMAP_OP_TIMEOUT,
                    "fetch_summaries",
                    fetch_summaries_inner(s, folder, limit, offset),
                )
                .await
            }
            ImapSession::Plain(s) => {
                with_imap_timeout(
                    IMAP_OP_TIMEOUT,
                    "fetch_summaries",
                    fetch_summaries_inner(s, folder, limit, offset),
                )
                .await
            }
        };
        if res.is_ok() {
            self.selected_folder = Some((folder.clone(), false));
        } else {
            self.reset_session();
        }
        res
    }

    async fn fetch_message(
        &mut self,
        folder: &FolderPath,
        uid: MessageUid,
    ) -> Result<MessageDetail, MailError> {
        let _ = self.ensure_connected().await?;
        let Some(session) = self.session.as_mut() else {
            return Err(MailError::Internal(
                "imap session missing after connect".to_owned(),
            ));
        };
        let selected = &mut self.selected_folder;
        let res = match session {
            ImapSession::Tls(s) => {
                with_imap_timeout(
                    IMAP_OP_TIMEOUT,
                    "fetch_message",
                    fetch_message_inner(s, selected, folder, uid),
                )
                .await
            }
            ImapSession::Plain(s) => {
                with_imap_timeout(
                    IMAP_OP_TIMEOUT,
                    "fetch_message",
                    fetch_message_inner(s, selected, folder, uid),
                )
                .await
            }
        };
        if res.is_err() {
            self.reset_session();
        }
        res
    }

    async fn fetch_attachment(
        &mut self,
        folder: &FolderPath,
        uid: MessageUid,
        part_id: &str,
    ) -> Result<AttachmentData, MailError> {
        let _ = self.ensure_connected().await?;
        let Some(session) = self.session.as_mut() else {
            return Err(MailError::Internal(
                "imap session missing after connect".to_owned(),
            ));
        };
        let selected = &mut self.selected_folder;
        let res = match session {
            ImapSession::Tls(s) => {
                with_imap_timeout(
                    IMAP_ATTACHMENT_TIMEOUT,
                    "fetch_attachment",
                    fetch_attachment_inner(s, selected, folder, uid, part_id),
                )
                .await
            }
            ImapSession::Plain(s) => {
                with_imap_timeout(
                    IMAP_ATTACHMENT_TIMEOUT,
                    "fetch_attachment",
                    fetch_attachment_inner(s, selected, folder, uid, part_id),
                )
                .await
            }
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
            ImapSession::Tls(s) => {
                with_imap_timeout(
                    IMAP_OP_TIMEOUT,
                    "save_draft",
                    append_draft_inner(s, &target_folder, &raw_draft),
                )
                .await
            }
            ImapSession::Plain(s) => {
                with_imap_timeout(
                    IMAP_OP_TIMEOUT,
                    "save_draft",
                    append_draft_inner(s, &target_folder, &raw_draft),
                )
                .await
            }
        };
        if res.is_ok() {
            self.selected_folder = Some((target_folder.clone(), false));
        } else {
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
            ImapSession::Tls(s) => {
                with_imap_timeout(
                    IMAP_OP_TIMEOUT,
                    "move_message",
                    move_message_inner(s, from, uid, to),
                )
                .await
            }
            ImapSession::Plain(s) => {
                with_imap_timeout(
                    IMAP_OP_TIMEOUT,
                    "move_message",
                    move_message_inner(s, from, uid, to),
                )
                .await
            }
        };
        if res.is_ok() {
            self.selected_folder = Some((from.clone(), true));
        } else {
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
                with_imap_timeout(
                    IMAP_OP_TIMEOUT,
                    "append_message",
                    append_with_flags_inner(s, &target_folder, "(\\Seen)", raw_rfc5322),
                )
                .await
            }
            ImapSession::Plain(s) => {
                with_imap_timeout(
                    IMAP_OP_TIMEOUT,
                    "append_message",
                    append_with_flags_inner(s, &target_folder, "(\\Seen)", raw_rfc5322),
                )
                .await
            }
        };
        if res.is_ok() {
            self.selected_folder = Some((target_folder.clone(), false));
        } else {
            self.reset_session();
        }
        res.map(|uid| (target_folder, uid))
    }

    async fn sync_folder(
        &mut self,
        folder: &FolderPath,
        cursor: Option<&SyncCursor>,
    ) -> Result<SyncReport, MailError> {
        let session = self.ensure_connected().await?;
        let res = match session {
            ImapSession::Tls(s) => {
                with_imap_timeout(
                    IMAP_OP_TIMEOUT,
                    "sync_folder",
                    sync_folder_inner(s, folder, cursor),
                )
                .await
            }
            ImapSession::Plain(s) => {
                with_imap_timeout(
                    IMAP_OP_TIMEOUT,
                    "sync_folder",
                    sync_folder_inner(s, folder, cursor),
                )
                .await
            }
        };
        if res.is_ok() {
            self.selected_folder = Some((folder.clone(), false));
        } else {
            self.reset_session();
        }
        res
    }

    async fn idle_once(
        &mut self,
        folder: &FolderPath,
        timeout: Duration,
    ) -> Result<IdleWakeup, MailError> {
        self.idle_once_with_cancel(folder, timeout, Box::pin(std::future::pending()))
            .await
    }

    async fn idle_once_with_cancel(
        &mut self,
        folder: &FolderPath,
        timeout: Duration,
        cancel: Pin<Box<dyn Future<Output = ()> + Send>>,
    ) -> Result<IdleWakeup, MailError> {
        // 先确保已连接，再用 `Option::take()` 取出会话所有权交给 `session.idle()`，
        // 结束后通过带超时的 `done().await` 再把会话放回 `self.session`，实现无重连复用。
        let _ = self.ensure_connected().await?;
        let Some(owned_session) = self.session.take() else {
            self.selected_folder = None;
            return Ok(IdleWakeup::Disconnected);
        };
        let already_selected = self
            .selected_folder
            .as_ref()
            .is_some_and(|(f, _)| f == folder);
        let next_rw = self
            .selected_folder
            .as_ref()
            .filter(|(f, _)| f == folder)
            .is_some_and(|(_, rw)| *rw);

        match owned_session {
            ImapSession::Tls(mut s) => {
                if !already_selected {
                    let examined =
                        tokio::time::timeout(IMAP_QUICK_TIMEOUT, s.examine(folder.as_str())).await;
                    if !matches!(examined, Ok(Ok(_))) {
                        self.selected_folder = None;
                        return Ok(IdleWakeup::Disconnected);
                    }
                }
                match run_idle_inner(*s, timeout, cancel).await {
                    Ok((maybe_session, wakeup)) => {
                        if let Some(session) = maybe_session {
                            self.session = Some(ImapSession::Tls(Box::new(session)));
                            self.selected_folder = Some((folder.clone(), next_rw));
                        } else {
                            self.selected_folder = None;
                        }
                        Ok(wakeup)
                    }
                    Err(err) => {
                        self.selected_folder = None;
                        debug!(account = %self.account_id, error = %err, "imap IDLE failed");
                        Err(err)
                    }
                }
            }
            ImapSession::Plain(mut s) => {
                if !already_selected {
                    let examined =
                        tokio::time::timeout(IMAP_QUICK_TIMEOUT, s.examine(folder.as_str())).await;
                    if !matches!(examined, Ok(Ok(_))) {
                        self.selected_folder = None;
                        return Ok(IdleWakeup::Disconnected);
                    }
                }
                match run_idle_inner(*s, timeout, cancel).await {
                    Ok((maybe_session, wakeup)) => {
                        if let Some(session) = maybe_session {
                            self.session = Some(ImapSession::Plain(Box::new(session)));
                            self.selected_folder = Some((folder.clone(), next_rw));
                        } else {
                            self.selected_folder = None;
                        }
                        Ok(wakeup)
                    }
                    Err(err) => {
                        self.selected_folder = None;
                        debug!(account = %self.account_id, error = %err, "imap IDLE failed");
                        Err(err)
                    }
                }
            }
        }
    }

    async fn noop(&mut self) -> Result<(), MailError> {
        let session = self.ensure_connected().await?;
        let res = match session {
            ImapSession::Tls(s) => {
                with_imap_timeout(IMAP_QUICK_TIMEOUT, "noop", async {
                    s.noop().await.map_err(imap_err)
                })
                .await
            }
            ImapSession::Plain(s) => {
                with_imap_timeout(IMAP_QUICK_TIMEOUT, "noop", async {
                    s.noop().await.map_err(imap_err)
                })
                .await
            }
        };
        if res.is_err() {
            self.reset_session();
        }
        res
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
        let _ = self.ensure_connected().await?;
        let Some(session) = self.session.as_mut() else {
            return Err(MailError::Internal(
                "imap session missing after connect".to_owned(),
            ));
        };
        let selected = &mut self.selected_folder;
        let res = match session {
            ImapSession::Tls(s) => {
                with_imap_timeout(
                    IMAP_OP_TIMEOUT,
                    "search_messages",
                    search_messages_inner(s, selected, folder, trimmed, limit),
                )
                .await
            }
            ImapSession::Plain(s) => {
                with_imap_timeout(
                    IMAP_OP_TIMEOUT,
                    "search_messages",
                    search_messages_inner(s, selected, folder, trimmed, limit),
                )
                .await
            }
        };
        if res.is_err() {
            self.reset_session();
        }
        res
    }

    async fn set_flags(
        &mut self,
        folder: &FolderPath,
        uid: MessageUid,
        seen: Option<bool>,
        flagged: Option<bool>,
    ) -> Result<(), MailError> {
        if seen.is_none() && flagged.is_none() {
            return Ok(());
        }
        let _ = self.ensure_connected().await?;
        let Some(session) = self.session.as_mut() else {
            return Err(MailError::Internal(
                "imap session missing after connect".to_owned(),
            ));
        };
        let selected = &mut self.selected_folder;
        let res = match session {
            ImapSession::Tls(s) => {
                with_imap_timeout(
                    IMAP_QUICK_TIMEOUT,
                    "set_flags",
                    set_flags_inner(s, selected, folder, uid, seen, flagged),
                )
                .await
            }
            ImapSession::Plain(s) => {
                with_imap_timeout(
                    IMAP_QUICK_TIMEOUT,
                    "set_flags",
                    set_flags_inner(s, selected, folder, uid, seen, flagged),
                )
                .await
            }
        };
        if res.is_err() {
            self.reset_session();
        }
        res
    }

    async fn delete_message(
        &mut self,
        folder: &FolderPath,
        uid: MessageUid,
    ) -> Result<(), MailError> {
        let _ = self.ensure_connected().await?;
        let Some(session) = self.session.as_mut() else {
            return Err(MailError::Internal(
                "imap session missing after connect".to_owned(),
            ));
        };
        let selected = &mut self.selected_folder;
        let res = match session {
            ImapSession::Tls(s) => {
                with_imap_timeout(
                    IMAP_QUICK_TIMEOUT,
                    "delete_message",
                    delete_message_inner(s, selected, folder, uid),
                )
                .await
            }
            ImapSession::Plain(s) => {
                with_imap_timeout(
                    IMAP_QUICK_TIMEOUT,
                    "delete_message",
                    delete_message_inner(s, selected, folder, uid),
                )
                .await
            }
        };
        if res.is_err() {
            self.reset_session();
        }
        res
    }
}

/// 按认证模式执行 `LOGIN` 或 `AUTHENTICATE XOAUTH2`（同时复用在 TLS 与 Plain 流上）。
async fn authenticate_client<T>(
    client: async_imap::Client<T>,
    account_id: &AccountId,
    username: &str,
    auth: &ImapAuth,
) -> Result<Session<T>, MailError>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + std::fmt::Debug,
{
    match auth {
        ImapAuth::Password(secret) => {
            client
                .login(username, secret.expose())
                .await
                .map_err(|(err, _)| MailError::AuthFailed {
                    account: account_id.clone(),
                    reason: err.to_string(),
                })
        }
        ImapAuth::XOAuth2(provider) => {
            let token = provider.get_access_token().await?;
            let authenticator = XOAuth2Authenticator {
                payload: format!("user={username}\x01auth=Bearer {}\x01\x01", token.expose()),
            };
            client
                .authenticate("XOAUTH2", authenticator)
                .await
                .map_err(|(err, _)| MailError::AuthFailed {
                    account: account_id.clone(),
                    reason: format!("XOAUTH2 auth failed: {err}"),
                })
        }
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
        let raw_leaf = delimiter
            .and_then(|sep| raw_name.rsplit(sep).next())
            .unwrap_or(raw_name);
        // `path` 保留原始 IMAP wire 名称用于 SELECT/APPEND/MOVE，`name` 解码 Modified UTF-7 便于展示与匹配。
        let display_name = decode_modified_utf7(raw_leaf);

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

/// 泛型实现按序列号倒序分页拉取精简邮件头摘要（免去 `UID SEARCH ALL`，显著提速）。
async fn fetch_summaries_inner<T>(
    session: &mut Session<T>,
    folder: &FolderPath,
    limit: u32,
    offset: u32,
) -> Result<Vec<MessageSummary>, MailError>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + std::fmt::Debug,
{
    let mailbox = session.examine(folder.as_str()).await.map_err(imap_err)?;
    let total = mailbox.exists;
    if total == 0 || limit == 0 || offset >= total {
        return Ok(Vec::new());
    }
    let end = total.saturating_sub(offset);
    let start = end.saturating_sub(limit.saturating_sub(1)).max(1);
    let seq_set = format!("{start}:{end}");

    let fetches: Vec<Fetch> = session
        .fetch(&seq_set, SUMMARY_FETCH_QUERY)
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
        match parse_header_summary(folder, uid, flags, size_bytes, header_bytes) {
            Ok(summary) => summaries.push(summary),
            Err(err) => {
                debug!(folder = %folder, uid = %uid, error = %err, "skipping unparseable header");
            }
        }
    }

    summaries.sort_unstable_by_key(|s| std::cmp::Reverse(s.uid));
    Ok(summaries)
}

/// 仅在目标目录变化或需要从只读升级为读写时才发送 `EXAMINE` / `SELECT`，减少一次跨境 RTT。
async fn ensure_selected<T>(
    session: &mut Session<T>,
    current: &mut Option<(FolderPath, bool)>,
    folder: &FolderPath,
    read_write: bool,
) -> Result<(), MailError>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + std::fmt::Debug,
{
    if current
        .as_ref()
        .is_some_and(|(f, rw)| f == folder && (!read_write || *rw))
    {
        return Ok(());
    }
    if read_write {
        session.select(folder.as_str()).await.map_err(imap_err)?;
    } else {
        session.examine(folder.as_str()).await.map_err(imap_err)?;
    }
    *current = Some((folder.clone(), read_write));
    Ok(())
}

/// 泛型实现读取单封完整邮件（`BODY.PEEK[]` 不修改 `\Seen` 状态）。
async fn fetch_message_inner<T>(
    session: &mut Session<T>,
    selected: &mut Option<(FolderPath, bool)>,
    folder: &FolderPath,
    uid: MessageUid,
) -> Result<MessageDetail, MailError>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + std::fmt::Debug,
{
    ensure_selected(session, selected, folder, false).await?;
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

/// 泛型实现按需懒加载附件（`BODY.PEEK[]` 不修改 `\Seen` 状态，也不写本地 SQLite）。
async fn fetch_attachment_inner<T>(
    session: &mut Session<T>,
    selected: &mut Option<(FolderPath, bool)>,
    folder: &FolderPath,
    uid: MessageUid,
    part_id: &str,
) -> Result<AttachmentData, MailError>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + std::fmt::Debug,
{
    ensure_selected(session, selected, folder, false).await?;
    let fetches: Vec<Fetch> = session
        .uid_fetch(uid.to_string(), "(UID BODY.PEEK[])")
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
    let raw = fetch.body().ok_or_else(|| MailError::ProtocolError {
        protocol: "imap",
        reason: format!("server returned empty body for uid={uid} in `{folder}`"),
    })?;

    extract_attachment_from_raw(folder, uid, part_id, raw)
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

/// 泛型实现 `UIDVALIDITY` 校验 + 增量 UID 拉取对账（首次同步最多取最近 50 封避免全量拉爆）。
async fn sync_folder_inner<T>(
    session: &mut Session<T>,
    folder: &FolderPath,
    cursor: Option<&SyncCursor>,
) -> Result<SyncReport, MailError>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + std::fmt::Debug,
{
    const INITIAL_SYNC_WINDOW: usize = 50;

    let mailbox = session.examine(folder.as_str()).await.map_err(imap_err)?;
    let remote_validity = UidValidity::new(mailbox.uid_validity.unwrap_or(1).max(1))?;
    let remote_next = MessageUid::new(mailbox.uid_next.unwrap_or(1).max(1))?;
    let remote_modseq = mailbox.highest_modseq.map(ModSeq::new);

    let uid_validity_reset = cursor.is_some_and(|c| c.uid_validity != remote_validity);

    let search_query = match cursor {
        Some(c) if !uid_validity_reset => format!("UID {}:*", c.uid_next.get()),
        _ => "ALL".to_owned(),
    };
    let mut uids: Vec<u32> = session
        .uid_search(&search_query)
        .await
        .map_err(imap_err)?
        .into_iter()
        .collect();
    if let Some(c) = cursor
        && !uid_validity_reset
    {
        // RFC 3501 的 `UID N:*` 在没有 >=N 的邮件时会把最大 UID 也返回，这里必须严格过滤掉旧 UID。
        uids.retain(|&u| u >= c.uid_next.get());
    }
    uids.sort_unstable();
    if (cursor.is_none() || uid_validity_reset) && uids.len() > INITIAL_SYNC_WINDOW {
        let start = uids.len() - INITIAL_SYNC_WINDOW;
        uids = uids[start..].to_vec();
    }

    let mut new_messages = Vec::with_capacity(uids.len());
    if !uids.is_empty() {
        let uid_set = uids
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let fetches: Vec<Fetch> = session
            .uid_fetch(&uid_set, "(UID FLAGS RFC822.SIZE BODY.PEEK[])")
            .await
            .map_err(imap_err)?
            .try_collect()
            .await
            .map_err(imap_err)?;
        for fetch in fetches {
            let Some(raw_uid) = fetch.uid else { continue };
            let Ok(uid) = MessageUid::new(raw_uid) else {
                continue;
            };
            let flags = fetch.flags().map(map_imap_flag).collect();
            let size_bytes = u64::from(fetch.size.unwrap_or(0));
            let Some(raw) = fetch.body() else { continue };
            if let Ok(detail) = parse_raw_message(folder, uid, flags, size_bytes, raw) {
                new_messages.push(detail);
            }
        }
    }

    let max_seen = new_messages
        .iter()
        .map(|m| m.summary.uid.get())
        .max()
        .and_then(|u| u.checked_add(1))
        .unwrap_or_else(|| remote_next.get());
    let next_uid = MessageUid::new(max_seen.max(remote_next.get()))?;

    Ok(SyncReport {
        folder: folder.clone(),
        new_messages,
        uid_validity_reset,
        cursor: SyncCursor {
            folder: folder.clone(),
            uid_validity: remote_validity,
            uid_next: next_uid,
            highest_modseq: remote_modseq,
        },
    })
}

/// 泛型执行单轮可优雅打断的 `IMAP IDLE` 等待，并尽量通过 `DONE` 归还会话所有权。
async fn run_idle_inner<T>(
    session: Session<T>,
    timeout: Duration,
    cancel: Pin<Box<dyn Future<Output = ()> + Send>>,
) -> Result<(Option<Session<T>>, IdleWakeup), MailError>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + std::fmt::Debug,
{
    let mut handle = session.idle();
    tokio::time::timeout(IMAP_QUICK_TIMEOUT, handle.init())
        .await
        .map_err(|_| MailError::ConnectionFailed {
            reason: format!(
                "imap `IDLE init` timed out after {}s",
                IMAP_QUICK_TIMEOUT.as_secs()
            ),
        })?
        .map_err(imap_err)?;

    let (wait_outcome, interrupted) = {
        let (wait_fut, interrupt) = handle.wait_with_timeout(timeout);
        tokio::select! {
            biased;
            () = cancel => {
                drop(interrupt);
                (None, true)
            }
            res = wait_fut => (Some(res), false),
        }
    };

    if interrupted {
        let done_res = tokio::time::timeout(IMAP_QUICK_TIMEOUT, handle.done()).await;
        return match done_res {
            Ok(Ok(session)) => Ok((Some(session), IdleWakeup::Interrupted)),
            _ => Ok((None, IdleWakeup::Interrupted)),
        };
    }

    let resp = match wait_outcome {
        Some(Ok(r)) => r,
        Some(Err(err)) => return Err(imap_err(err)),
        None => return Ok((None, IdleWakeup::Interrupted)),
    };

    // `async-imap` 0.12 在底层流读到 EOF 时返回 `ManualInterrupt`（我们未主动触发 stop_token），
    // 此时绝不能再对死连接发 `DONE`。
    if matches!(resp, IdleResponse::ManualInterrupt) {
        return Ok((None, IdleWakeup::Disconnected));
    }

    let wakeup = match resp {
        IdleResponse::NewData(_) => IdleWakeup::MailboxChanged,
        IdleResponse::Timeout | IdleResponse::ManualInterrupt => IdleWakeup::Timeout,
    };

    let done_res = tokio::time::timeout(IMAP_QUICK_TIMEOUT, handle.done()).await;
    match done_res {
        Ok(Ok(session)) => Ok((Some(session), wakeup)),
        _ => Ok((None, IdleWakeup::Disconnected)),
    }
}

/// 构造安全的 IMAP `UID SEARCH` 查询参数。
///
/// - 过滤 `\r`/`\n` 防止协议命令注入；
/// - 服务器支持 `X-GM-EXT-1`（Gmail / Google Workspace）时优先生成 `X-GM-RAW`，直接使用 Gmail 网页搜索语法；
/// - 含非 ASCII（如中文）时附加 `CHARSET UTF-8`，并在服务器宣告 `LITERAL+` / `LITERAL-` 时使用非同步字面量发送。
#[must_use]
pub fn build_imap_search_query(
    query: &str,
    has_x_gm_ext: bool,
    has_non_sync_literal: bool,
) -> String {
    let cleaned = query.replace(['\r', '\n'], " ").trim().to_owned();
    let escaped = cleaned.replace('\\', "\\\\").replace('"', "\\\"");
    let key = if has_x_gm_ext { "X-GM-RAW" } else { "TEXT" };

    if cleaned.is_ascii() {
        return format!("{key} \"{escaped}\"");
    }
    if has_non_sync_literal && cleaned.len() <= 4096 {
        return format!("CHARSET UTF-8 {key} {{{}+}}\r\n{cleaned}", cleaned.len());
    }
    format!("CHARSET UTF-8 {key} \"{escaped}\"")
}

/// 泛型实现远端服务端搜索（按 UID 倒序截取前 `limit` 封并仅拉取头部摘要）。
async fn search_messages_inner<T>(
    session: &mut Session<T>,
    selected: &mut Option<(FolderPath, bool)>,
    folder: &FolderPath,
    query: &str,
    limit: u32,
) -> Result<Vec<MessageSummary>, MailError>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + std::fmt::Debug,
{
    let caps = session.capabilities().await.map_err(imap_err)?;
    let has_x_gm_ext = caps.has_str("X-GM-EXT-1");
    let has_non_sync_literal = caps.has_str("LITERAL+") || caps.has_str("LITERAL-");
    let criteria = build_imap_search_query(query, has_x_gm_ext, has_non_sync_literal);

    ensure_selected(session, selected, folder, false).await?;
    let matched_uids = session.uid_search(&criteria).await.map_err(imap_err)?;
    if matched_uids.is_empty() {
        return Ok(Vec::new());
    }

    let mut uids: Vec<u32> = matched_uids.into_iter().collect();
    uids.sort_unstable_by(|a, b| b.cmp(a));
    let take = usize::try_from(limit).unwrap_or(usize::MAX);
    let page = &uids[..uids.len().min(take)];
    let uid_set = page
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");

    let fetches: Vec<Fetch> = session
        .uid_fetch(&uid_set, SUMMARY_FETCH_QUERY)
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
        match parse_header_summary(folder, uid, flags, size_bytes, header_bytes) {
            Ok(summary) => summaries.push(summary),
            Err(err) => {
                debug!(folder = %folder, uid = %uid, error = %err, "skipping unparseable header");
            }
        }
    }

    summaries.sort_unstable_by_key(|s| std::cmp::Reverse(s.uid));
    Ok(summaries)
}

/// 泛型实现修改单封邮件的远端 IMAP 标记（`\Seen` / `\Flagged`）。
async fn set_flags_inner<T>(
    session: &mut Session<T>,
    selected: &mut Option<(FolderPath, bool)>,
    folder: &FolderPath,
    uid: MessageUid,
    seen: Option<bool>,
    flagged: Option<bool>,
) -> Result<(), MailError>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + std::fmt::Debug,
{
    let mut add_flags = Vec::new();
    let mut remove_flags = Vec::new();
    if let Some(is_seen) = seen {
        if is_seen {
            add_flags.push("\\Seen");
        } else {
            remove_flags.push("\\Seen");
        }
    }
    if let Some(is_flagged) = flagged {
        if is_flagged {
            add_flags.push("\\Flagged");
        } else {
            remove_flags.push("\\Flagged");
        }
    }
    if add_flags.is_empty() && remove_flags.is_empty() {
        return Ok(());
    }

    ensure_selected(session, selected, folder, true).await?;
    let uid_str = uid.to_string();
    if !add_flags.is_empty() {
        let query = format!("+FLAGS.SILENT ({})", add_flags.join(" "));
        let _ = session
            .uid_store(&uid_str, &query)
            .await
            .map_err(imap_err)?
            .try_collect::<Vec<_>>()
            .await
            .map_err(imap_err)?;
    }
    if !remove_flags.is_empty() {
        let query = format!("-FLAGS.SILENT ({})", remove_flags.join(" "));
        let _ = session
            .uid_store(&uid_str, &query)
            .await
            .map_err(imap_err)?
            .try_collect::<Vec<_>>()
            .await
            .map_err(imap_err)?;
    }
    Ok(())
}

/// 泛型实现永久删除单封邮件（`\Deleted` + 优先 `UID EXPUNGE`，否则整箱 `EXPUNGE`）。
async fn delete_message_inner<T>(
    session: &mut Session<T>,
    selected: &mut Option<(FolderPath, bool)>,
    folder: &FolderPath,
    uid: MessageUid,
) -> Result<(), MailError>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + std::fmt::Debug,
{
    let caps = session.capabilities().await.map_err(imap_err)?;
    ensure_selected(session, selected, folder, true).await?;

    let uid_str = uid.to_string();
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
    Ok(())
}

/// 将 `async-imap` 错误统一包装为 [`MailError::ProtocolError`]。
#[allow(clippy::needless_pass_by_value)]
fn imap_err(err: async_imap::error::Error) -> MailError {
    MailError::ProtocolError {
        protocol: "imap",
        reason: err.to_string(),
    }
}
