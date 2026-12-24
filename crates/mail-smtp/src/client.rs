//! 基于 `lettre`（纯 `rustls` + `ring`）的异步 SMTP 发送器实现。

use std::fs;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use lettre::message::{
    Attachment, Mailbox, MessageBuilder, MultiPart, SinglePart, header::ContentType,
};
use lettre::transport::smtp::authentication::{Credentials, Mechanism};
use lettre::transport::smtp::client::{AsyncSmtpConnection, AsyncTokioStream, Tls, TlsParameters};
use lettre::transport::smtp::extension::ClientId;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use mail_core::{
    AccessTokenProvider, AttachmentInput, EmailAddress, MailError, MailSender, OutgoingMessage,
    SecretValue, connect_tcp_maybe_proxy,
};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tracing::info;

use crate::config::{SmtpAuthMethod, SmtpConfig};

/// 静态 token 包装器，用于兼容 [`SmtpSender::new`] 的 `XOAUTH2` 调用。
struct StaticTokenProvider(SecretValue);

impl AccessTokenProvider for StaticTokenProvider {
    fn get_access_token(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<SecretValue, MailError>> + Send + '_>> {
        let token = self.0.clone();
        Box::pin(async move { Ok(token) })
    }
}

/// SMTP 内部认证模式（静态密码 / App Password 或动态 `OAuth2` 令牌提供者）。
#[derive(Clone)]
pub enum SmtpAuth {
    /// 传统密码 / App Password。
    Password(SecretValue),
    /// 动态 `XOAUTH2` `access_token` 提供者（每次发信前按需刷新）。
    XOAuth2(Arc<dyn AccessTokenProvider>),
}

/// 实现 [`MailSender`] 的纯原生异步 SMTP 发信客户端。
#[derive(Clone)]
pub struct SmtpSender {
    config: SmtpConfig,
    auth: SmtpAuth,
}

impl SmtpSender {
    /// 创建 SMTP 发送器（支持密码 / App Password 与静态 `XOAUTH2`）。
    #[must_use]
    pub fn new(config: SmtpConfig, secret: SecretValue) -> Self {
        let auth = match config.auth_method {
            SmtpAuthMethod::Password => SmtpAuth::Password(secret),
            SmtpAuthMethod::XOAuth2 => SmtpAuth::XOAuth2(Arc::new(StaticTokenProvider(secret))),
        };
        Self { config, auth }
    }

    /// 使用动态 [`AccessTokenProvider`]（`XOAUTH2`）创建 SMTP 发送器。
    #[must_use]
    pub fn new_with_xoauth2_provider(
        config: SmtpConfig,
        provider: Arc<dyn AccessTokenProvider>,
    ) -> Self {
        Self {
            config,
            auth: SmtpAuth::XOAuth2(provider),
        }
    }

    /// 获取当前发信所需的凭证字符串（`OAuth2` 模式下动态刷新）。
    pub async fn resolve_token(&self) -> Result<SecretValue, MailError> {
        match &self.auth {
            SmtpAuth::Password(secret) => Ok(secret.clone()),
            SmtpAuth::XOAuth2(provider) => provider.get_access_token().await,
        }
    }

    /// 按当前配置构造带指定凭证的底层 `AsyncSmtpTransport`。
    fn build_transport(
        &self,
        token: &str,
    ) -> Result<AsyncSmtpTransport<Tokio1Executor>, MailError> {
        let mut builder = match self.config.security {
            crate::config::SmtpSecurity::ImplicitTls => {
                AsyncSmtpTransport::<Tokio1Executor>::relay(&self.config.host)
                    .map_err(|err| smtp_err("init implicit TLS relay", err))?
            }
            crate::config::SmtpSecurity::StartTls => {
                AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&self.config.host)
                    .map_err(|err| smtp_err("init STARTTLS relay", err))?
            }
            crate::config::SmtpSecurity::Plaintext => {
                AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&self.config.host)
                    .tls(Tls::None)
            }
        };

        builder = builder
            .port(self.config.port)
            .timeout(Some(Duration::from_secs(self.config.connect_timeout_secs)));

        match self.config.auth_method {
            SmtpAuthMethod::Password => {
                let creds = Credentials::new(self.config.username.clone(), token.to_owned());
                builder = builder.credentials(creds);
            }
            SmtpAuthMethod::XOAuth2 => {
                // `lettre` 原生支持 `Mechanism::Xoauth2`，自动按 RFC 标准编码 SASL token。
                let creds = Credentials::new(self.config.username.clone(), token.to_owned());
                builder = builder
                    .credentials(creds)
                    .authentication(vec![Mechanism::Xoauth2]);
            }
        }

        Ok(builder.build())
    }

    /// 经由 `HTTP CONNECT` / `SOCKS5` 代理隧道发送邮件（支持 Implicit TLS / STARTTLS / Plaintext）。
    async fn send_via_proxy(
        &self,
        email: &Message,
        raw_bytes: &[u8],
        token: &str,
    ) -> Result<(), MailError> {
        let timeout = Duration::from_secs(self.config.connect_timeout_secs);
        let tcp = connect_tcp_maybe_proxy(
            &self.config.host,
            self.config.port,
            self.config.proxy.as_ref(),
            timeout,
        )
        .await?;

        let hello = ClientId::default();
        let mut conn = tokio::time::timeout(timeout, async {
            match self.config.security {
                crate::config::SmtpSecurity::ImplicitTls => {
                    let tls_cfg = build_smtp_tls_config();
                    let connector = TlsConnector::from(tls_cfg);
                    let server_name =
                        ServerName::try_from(self.config.host.clone()).map_err(|err| {
                            MailError::InvalidInput {
                                field: "smtp.host",
                                reason: format!(
                                    "invalid TLS server name `{}`: {err}",
                                    self.config.host
                                ),
                            }
                        })?;
                    let tls = connector.connect(server_name, tcp).await.map_err(|err| {
                        MailError::ConnectionFailed {
                            reason: format!("smtp TLS handshake over proxy failed: {err}"),
                        }
                    })?;
                    AsyncSmtpConnection::connect_with_transport(
                        Box::new(ProxiedTlsStream(tls)),
                        &hello,
                    )
                    .await
                    .map_err(|err| smtp_err("init proxied implicit TLS connection", err))
                }
                crate::config::SmtpSecurity::StartTls => {
                    let mut c = AsyncSmtpConnection::connect_with_transport(Box::new(tcp), &hello)
                        .await
                        .map_err(|err| smtp_err("init proxied STARTTLS connection", err))?;
                    let params = TlsParameters::new(self.config.host.clone())
                        .map_err(|err| smtp_err("init STARTTLS TLS parameters", err))?;
                    c.starttls(params, &hello)
                        .await
                        .map_err(|err| smtp_err("STARTTLS upgrade over proxy", err))?;
                    Ok(c)
                }
                crate::config::SmtpSecurity::Plaintext => {
                    AsyncSmtpConnection::connect_with_transport(Box::new(tcp), &hello)
                        .await
                        .map_err(|err| smtp_err("init proxied plaintext connection", err))
                }
            }
        })
        .await
        .map_err(|_| MailError::ConnectionFailed {
            reason: format!(
                "smtp handshake timeout over proxy to `{}:{}`",
                self.config.host, self.config.port
            ),
        })??;

        let creds = Credentials::new(self.config.username.clone(), token.to_owned());
        let mechanisms: &[Mechanism] = match self.config.auth_method {
            SmtpAuthMethod::Password => &[Mechanism::Plain, Mechanism::Login],
            SmtpAuthMethod::XOAuth2 => &[Mechanism::Xoauth2],
        };
        tokio::time::timeout(timeout, conn.auth(mechanisms, &creds))
            .await
            .map_err(|_| MailError::ConnectionFailed {
                reason: "smtp auth timeout over proxy".to_owned(),
            })?
            .map_err(|err| smtp_err("smtp auth over proxy", err))?;

        tokio::time::timeout(timeout, conn.send(email.envelope(), raw_bytes))
            .await
            .map_err(|_| MailError::ConnectionFailed {
                reason: "smtp send timeout over proxy".to_owned(),
            })?
            .map_err(|err| smtp_err("send email over proxy", err))?;

        let _ = tokio::time::timeout(Duration::from_secs(5), conn.quit()).await;
        Ok(())
    }
}

/// 适配 `tokio_rustls::client::TlsStream<TcpStream>` 给 `lettre::AsyncTokioStream`。
#[derive(Debug)]
struct ProxiedTlsStream(TlsStream<TcpStream>);

impl AsyncRead for ProxiedTlsStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl AsyncWrite for ProxiedTlsStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }

    fn poll_flush(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

impl AsyncTokioStream for ProxiedTlsStream {
    fn peer_addr(&self) -> std::io::Result<std::net::SocketAddr> {
        self.0.get_ref().0.peer_addr()
    }
}

/// 构建纯 `rustls` + `webpki-roots` TLS 客户端配置。
fn build_smtp_tls_config() -> Arc<ClientConfig> {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    #[allow(deprecated)]
    let cfg = ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    Arc::new(cfg)
}

impl MailSender for SmtpSender {
    async fn send(&self, message: &OutgoingMessage) -> Result<Vec<u8>, MailError> {
        let email = build_lettre_message(&self.config.email, message)?;
        let raw_bytes = email.formatted();
        let token = self.resolve_token().await?;

        if self.config.proxy.is_some() {
            self.send_via_proxy(&email, &raw_bytes, token.expose())
                .await?;
            info!(host = %self.config.host, "smtp message sent via proxy");
            return Ok(raw_bytes);
        }

        let transport = self.build_transport(token.expose())?;
        transport
            .send(email)
            .await
            .map_err(|err| smtp_err("send email", err))?;
        info!(host = %self.config.host, "smtp message sent");
        Ok(raw_bytes)
    }
}

/// 将领域模型 [`OutgoingMessage`] 构造为合规的 `lettre::Message`（支持 UTF-8、HTML、附件与线程头）。
pub fn build_lettre_message(
    default_from: &EmailAddress,
    msg: &OutgoingMessage,
) -> Result<Message, MailError> {
    if msg.to.is_empty() && msg.cc.is_empty() && msg.bcc.is_empty() {
        return Err(MailError::InvalidInput {
            field: "recipients",
            reason: "at least one recipient (to, cc, or bcc) is required".to_owned(),
        });
    }

    let from = to_mailbox(msg.from.as_ref().unwrap_or(default_from))?;
    let mut builder: MessageBuilder = Message::builder().from(from).subject(&msg.subject);

    for addr in &msg.to {
        builder = builder.to(to_mailbox(addr)?);
    }
    for addr in &msg.cc {
        builder = builder.cc(to_mailbox(addr)?);
    }
    for addr in &msg.bcc {
        builder = builder.bcc(to_mailbox(addr)?);
    }
    if let Some(reply_to) = &msg.in_reply_to {
        builder = builder.in_reply_to(reply_to.as_str().to_owned());
    }
    for ref_id in &msg.references {
        builder = builder.references(ref_id.as_str().to_owned());
    }

    let text = msg.text_body.as_deref().unwrap_or("");
    let body_part = match &msg.html_body {
        Some(html) => MultiPart::alternative_plain_html(text.to_owned(), html.clone()),
        None => MultiPart::mixed().singlepart(SinglePart::plain(text.to_owned())),
    };

    if msg.attachments.is_empty() {
        if msg.html_body.is_some() {
            builder.multipart(body_part).map_err(build_err)
        } else {
            builder.body(text.to_owned()).map_err(build_err)
        }
    } else {
        let mut mixed = MultiPart::mixed().multipart(body_part);
        for att in &msg.attachments {
            mixed = mixed.singlepart(build_attachment_part(att)?);
        }
        builder.multipart(mixed).map_err(build_err)
    }
}

/// 将领域 [`EmailAddress`] 转为 `lettre::message::Mailbox`。
fn to_mailbox(addr: &EmailAddress) -> Result<Mailbox, MailError> {
    let parsed = addr
        .address()
        .parse()
        .map_err(|err| MailError::InvalidInput {
            field: "email.address",
            reason: format!("invalid mailbox `{}`: {err}", addr.address()),
        })?;
    Ok(Mailbox::new(addr.name().map(str::to_owned), parsed))
}

/// 读取本地附件文件并构造 `lettre` MIME 附件分段。
fn build_attachment_part(att: &AttachmentInput) -> Result<SinglePart, MailError> {
    let bytes = fs::read(&att.path).map_err(|err| MailError::InvalidInput {
        field: "attachment.path",
        reason: format!("failed to read `{}`: {err}", att.path.display()),
    })?;
    let filename = att.filename.clone().unwrap_or_else(|| {
        att.path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("attachment")
            .to_owned()
    });
    let ct_str = att
        .content_type
        .as_deref()
        .unwrap_or_else(|| guess_content_type(&att.path));
    let content_type = ContentType::parse(ct_str).map_err(|err| MailError::InvalidInput {
        field: "attachment.content_type",
        reason: format!("invalid MIME type `{ct_str}`: {err}"),
    })?;
    Ok(Attachment::new(filename).body(bytes, content_type))
}

/// 根据文件扩展名推断 MIME Content-Type。
fn guess_content_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("txt" | "log" | "md") => "text/plain",
        Some("html" | "htm") => "text/html",
        Some("json") => "application/json",
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("zip") => "application/zip",
        _ => "application/octet-stream",
    }
}

/// 包装 `lettre` 邮件构造错误。
#[allow(clippy::needless_pass_by_value)]
fn build_err(err: lettre::error::Error) -> MailError {
    MailError::InvalidInput {
        field: "message",
        reason: err.to_string(),
    }
}

/// 包装 SMTP 传输错误。
#[allow(clippy::needless_pass_by_value)]
fn smtp_err(op: &str, err: lettre::transport::smtp::Error) -> MailError {
    MailError::ProtocolError {
        protocol: "smtp",
        reason: format!("{op}: {err}"),
    }
}
