//! Unix Domain Socket IPC 服务端与生命周期管理。

use std::collections::HashMap;
use std::fs;
#[cfg(unix)]
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use mail_core::{AccountId, MailError, ProtocolKind, ProxyConfig, SecretStore, SecretValue};
use mail_gmail::{GmailBackend, GmailConfig};
use mail_graph::{GraphBackend, GraphConfig};
use mail_imap::ImapBackend;
use mail_jmap::{JmapBackend, JmapConfig};
use mail_oauth::{FileOAuthTokenProvider, OAuthClient, OAuthClientConfig};
#[cfg(unix)]
use mail_protocol::EventEnvelope;
use mail_protocol::{
    AccountConnectionState, AccountRuntimeStatus, CodecError, DaemonStatus, Event, OutboxItem,
    PROTOCOL_VERSION, Request, Response, ResponseEnvelope, RpcError,
};
#[cfg(unix)]
use mail_protocol::{RequestEnvelope, decode_line, encode_line};
use mail_smtp::{SmtpAuthMethod, SmtpSecurity, SmtpSender};
use mail_store::AsyncMailStore;
#[cfg(unix)]
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
#[cfg(unix)]
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Notify;
#[cfg(unix)]
use tokio::sync::broadcast::error::RecvError;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
#[cfg(unix)]
use tracing::debug;
use tracing::{info, warn};

use crate::accounts_config::{
    AccountConfig, ImapAccountConfig, JmapAccountConfig, SecretSourceConfig, ServerTransportMode,
    SmtpAccountConfig, load_config_or_default, save_config_atomic, write_secret_file_0600,
};
use crate::actor::{ActorOptions, ActorRegistry, spawn_account_actor_with_options};
use crate::config::{DEFAULT_HTTP_LISTEN, DaemonConfig, StoreLocation};
use crate::event_bus::EventBus;
use crate::http_server::{HttpServerOptions, http_accept_loop, validate_http_bind_security};
use crate::outbox_worker::{AccountSenderEntry, SenderRegistry, spawn_outbox_worker_with_uploads};
use crate::secret_store::MultiBackendSecretStore;
use crate::uploads::{UploadStore, sanitize_filename};

static MEM_UPLOAD_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

/// 优雅退出时等待在途连接排空的超时时间。
const SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
/// 单条 Unix Socket 请求行读取超时。
#[cfg(unix)]
const UNIX_READ_TIMEOUT: Duration = Duration::from_secs(15);
/// `accept()` 失败时的退避时间（防止 `EMFILE` 等错误触发零延迟空转打满 CPU）。
#[cfg(unix)]
const ACCEPT_ERROR_BACKOFF: Duration = Duration::from_millis(100);

/// RAII 守卫：在 Daemon 退出或任务被 Drop 时自动清理 Socket 文件。
#[cfg(unix)]
struct SocketGuard {
    path: PathBuf,
}

#[cfg(unix)]
impl SocketGuard {
    /// 记录需要由本守卫负责清理的 Socket 文件路径。
    fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

#[cfg(unix)]
impl Drop for SocketGuard {
    /// Rust 的 RAII 机制：守卫变量离开作用域（无论是正常退出还是出错/panic 展开）时，
    /// 编译器会自动调用 `drop`，把遗留的 `.sock` 文件删掉。
    fn drop(&mut self) {
        if let Err(err) = fs::remove_file(&self.path)
            // 文件如果已被外部提前删掉（NotFound），不算异常，避免无意义告警。
            && err.kind() != io::ErrorKind::NotFound
        {
            warn!(path = %self.path.display(), error = %err, "failed to remove socket file");
        }
    }
}

/// 服务端共享状态（只读字段直接访问，可变热更新字段通过短期 `RwLock` 保护且不跨 `.await`）。
pub(crate) struct ServerState {
    pub(crate) pid: u32,
    pub(crate) started_at: Instant,
    pub(crate) socket_path: String,
    pub(crate) event_bus: EventBus,
    pub(crate) store: AsyncMailStore,
    pub(crate) actors: ActorRegistry,
    pub(crate) senders: SenderRegistry,
    pub(crate) tracker: TaskTracker,
    pub(crate) config_path: Option<PathBuf>,
    pub(crate) account_configs: Arc<RwLock<HashMap<AccountId, AccountConfig>>>,
    pub(crate) outbox_notify: Arc<Notify>,
    pub(crate) uploads: UploadStore,
    pub(crate) shutdown: CancellationToken,
}

/// 已启动的 Daemon 实例句柄，便于嵌入调用与异步集成测试。
pub struct DaemonHandle {
    socket_path: PathBuf,
    http_addr: Option<SocketAddr>,
    event_bus: EventBus,
    store: AsyncMailStore,
    shutdown: CancellationToken,
    accept_task: JoinHandle<()>,
}

impl DaemonHandle {
    /// 返回正在监听的 Unix Domain Socket 路径。
    #[must_use]
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// 若开启了 `HTTP` 监听，返回实际绑定的 `SocketAddr`。
    #[must_use]
    pub fn http_addr(&self) -> Option<SocketAddr> {
        self.http_addr
    }

    /// 返回事件总线克隆句柄，供外部模块或测试发布事件。
    #[must_use]
    pub fn event_bus(&self) -> EventBus {
        self.event_bus.clone()
    }

    /// 返回异步存储克隆句柄，供外部模块或集成测试写入/查询数据。
    #[must_use]
    pub fn store(&self) -> AsyncMailStore {
        self.store.clone()
    }

    /// 返回取消令牌克隆句柄。
    #[must_use]
    pub fn shutdown_token(&self) -> CancellationToken {
        self.shutdown.clone()
    }

    /// 触发优雅退出（可安全重复调用）。
    pub fn shutdown(&self) {
        if !self.shutdown.is_cancelled() {
            self.event_bus.publish(Event::DaemonShuttingDown);
            self.shutdown.cancel();
        }
    }

    /// 等待服务端 accept 循环与所有连接任务结束。
    pub async fn wait(self) -> Result<(), MailError> {
        self.accept_task
            .await
            .map_err(|err| MailError::Internal(format!("daemon accept task panicked: {err}")))
    }
}

/// 绑定 Unix Domain Socket 并根据配置拉起所有 `AccountActor`。
///
/// 返回前已完成数据库打开、Socket 权限设置（`0600`）并发布了 `Event::DaemonReady`。
pub async fn start(config: DaemonConfig) -> Result<DaemonHandle, MailError> {
    let store = match &config.store {
        StoreLocation::File(path) => AsyncMailStore::open(path.clone()).await?,
        StoreLocation::Memory => AsyncMailStore::open_in_memory().await?,
    };
    let event_bus = EventBus::new(config.event_bus_capacity);
    let shutdown = CancellationToken::new();
    let tracker = TaskTracker::new();

    // 根据 TOML 配置构建跨平台 SecretStore 并拉起对应账号 Actor 与 SMTP Sender（每账号独立子令牌便于热重载取消）。
    let secret_store = MultiBackendSecretStore::from_accounts(&config.accounts);
    let actors = ActorRegistry::default();
    let mut sender_entries = HashMap::new();

    for acc in &config.accounts {
        store.upsert_account(acc.to_summary()).await?;
        let mut temp_handles = HashMap::new();
        let child_cancel = shutdown.child_token();
        let outcome = start_account_backend(
            acc,
            &secret_store,
            &store,
            &event_bus,
            &child_cancel,
            &tracker,
            &mut temp_handles,
            &mut sender_entries,
        )
        .await;
        match outcome {
            Ok(()) => {
                if let Some((_k, handle)) = temp_handles.into_iter().next() {
                    actors.upsert(&acc.id, handle, child_cancel);
                }
            }
            Err(err) => {
                child_cancel.cancel();
                warn!(account = %acc.id, error = %err, "account stays offline");
                actors.set_offline_error(AccountRuntimeStatus {
                    account: acc.id.clone(),
                    state: AccountConnectionState::Error,
                    last_error: Some(err.to_string()),
                });
            }
        }
    }

    let senders = SenderRegistry::new(sender_entries);
    start_inner(config, store, event_bus, shutdown, tracker, actors, senders).await
}

/// 按账号协议（`imap_smtp` / `gmail_api` / `jmap` / `microsoft_graph`）拉起 Actor 与 Sender。
#[allow(clippy::too_many_arguments)]
async fn start_account_backend(
    acc: &AccountConfig,
    secret_store: &MultiBackendSecretStore,
    store: &AsyncMailStore,
    event_bus: &EventBus,
    shutdown: &CancellationToken,
    tracker: &TaskTracker,
    handles: &mut HashMap<AccountId, crate::actor::AccountHandle>,
    sender_entries: &mut HashMap<AccountId, AccountSenderEntry>,
) -> Result<(), MailError> {
    let actor_opts = ActorOptions {
        idle_enabled: true,
        initial_sync: acc.sync_on_start,
        ..ActorOptions::default()
    };
    match acc.protocol {
        ProtocolKind::ImapSmtp => {
            let (backend, sender_entry) = build_imap_smtp_account(acc, secret_store)?;
            if let Some(entry) = sender_entry {
                sender_entries.insert(acc.id.clone(), entry);
            }
            let handle = spawn_account_actor_with_options(
                acc.id.clone(),
                backend,
                store.clone(),
                event_bus.clone(),
                shutdown.clone(),
                tracker,
                actor_opts,
            );
            handles.insert(acc.id.clone(), handle);
            Ok(())
        }
        ProtocolKind::GmailApi => {
            let backend = build_gmail_backend(acc)?;
            sender_entries.insert(
                acc.id.clone(),
                AccountSenderEntry {
                    sender: Arc::new(backend.clone()),
                    rate_limit: Duration::from_millis(500),
                },
            );
            let handle = spawn_account_actor_with_options(
                acc.id.clone(),
                backend,
                store.clone(),
                event_bus.clone(),
                shutdown.clone(),
                tracker,
                actor_opts,
            );
            handles.insert(acc.id.clone(), handle);
            Ok(())
        }
        ProtocolKind::Jmap => {
            let jmap_cfg = acc.jmap.as_ref().ok_or_else(|| MailError::InvalidInput {
                field: "accounts.jmap",
                reason: format!("jmap account `{}` requires [accounts.jmap]", acc.id),
            })?;
            let (token, _) = resolve_account_secret(acc, secret_store).await?;
            let backend = JmapBackend::new(JmapConfig {
                server_url: jmap_cfg.server_url.clone(),
                token,
            })?;
            sender_entries.insert(
                acc.id.clone(),
                AccountSenderEntry {
                    sender: Arc::new(backend.clone()),
                    rate_limit: Duration::from_millis(500),
                },
            );
            let handle = spawn_account_actor_with_options(
                acc.id.clone(),
                backend,
                store.clone(),
                event_bus.clone(),
                shutdown.clone(),
                tracker,
                actor_opts,
            );
            handles.insert(acc.id.clone(), handle);
            Ok(())
        }
        ProtocolKind::MicrosoftGraph => {
            let backend = build_graph_backend(acc)?;
            sender_entries.insert(
                acc.id.clone(),
                AccountSenderEntry {
                    sender: Arc::new(backend.clone()),
                    rate_limit: Duration::from_millis(500),
                },
            );
            let handle = spawn_account_actor_with_options(
                acc.id.clone(),
                backend,
                store.clone(),
                event_bus.clone(),
                shutdown.clone(),
                tracker,
                actor_opts,
            );
            handles.insert(acc.id.clone(), handle);
            Ok(())
        }
    }
}

/// 构建 `imap_smtp` 后端与可选发信器；`OAuth2` 模式下注入动态 [`FileOAuthTokenProvider`] 自动续期。
fn build_imap_smtp_account(
    acc: &AccountConfig,
    secret_store: &MultiBackendSecretStore,
) -> Result<(ImapBackend, Option<AccountSenderEntry>), MailError> {
    let proxy = acc.parsed_proxy()?;
    let mut imap_cfg = acc
        .to_imap_config()
        .ok_or_else(|| MailError::InvalidInput {
            field: "accounts.imap",
            reason: format!("account `{}` requires [accounts.imap]", acc.id),
        })?;
    imap_cfg.proxy.clone_from(&proxy);
    if let SecretSourceConfig::OAuth2 {
        provider,
        client_id,
        client_secret_var,
        token_file,
    } = &acc.secret
    {
        let oauth = build_oauth_client(provider.clone(), client_id, client_secret_var.as_deref())?;
        let token_provider = Arc::new(FileOAuthTokenProvider::new(
            acc.id.clone(),
            token_file.clone(),
            oauth,
        ));
        let sender_entry = acc
            .to_smtp_config(SmtpAuthMethod::XOAuth2)
            .map(|mut smtp_cfg| {
                smtp_cfg.proxy.clone_from(&proxy);
                let rate_limit = Duration::from_millis(smtp_cfg.rate_limit_ms);
                let sender = Arc::new(SmtpSender::new_with_xoauth2_provider(
                    smtp_cfg,
                    token_provider.clone(),
                ));
                AccountSenderEntry { sender, rate_limit }
            });
        let backend =
            ImapBackend::new_with_xoauth2_provider(acc.id.clone(), imap_cfg, token_provider);
        return Ok((backend, sender_entry));
    }

    let secret = secret_store
        .get_secret(&acc.id)?
        .ok_or_else(|| MailError::AuthFailed {
            account: acc.id.clone(),
            reason: "secret not found".to_owned(),
        })?;
    let sender_entry = acc
        .to_smtp_config(SmtpAuthMethod::Password)
        .map(|mut smtp_cfg| {
            smtp_cfg.proxy.clone_from(&proxy);
            let rate_limit = Duration::from_millis(smtp_cfg.rate_limit_ms);
            let sender = Arc::new(SmtpSender::new(smtp_cfg, secret.clone()));
            AccountSenderEntry { sender, rate_limit }
        });
    let backend = ImapBackend::new(acc.id.clone(), imap_cfg, secret);
    Ok((backend, sender_entry))
}

/// 根据账号 `OAuth2` 配置构建 [`GraphBackend`]。
fn build_graph_backend(acc: &AccountConfig) -> Result<GraphBackend, MailError> {
    let SecretSourceConfig::OAuth2 {
        provider,
        client_id,
        client_secret_var,
        token_file,
    } = &acc.secret
    else {
        return Err(MailError::InvalidInput {
            field: "accounts.secret",
            reason: format!(
                "microsoft_graph account `{}` requires oauth2 secret",
                acc.id
            ),
        });
    };
    let oauth = build_oauth_client(provider.clone(), client_id, client_secret_var.as_deref())?;
    let graph_cfg = GraphConfig::new(acc.id.clone(), acc.email.clone(), token_file.clone());
    GraphBackend::new(graph_cfg, oauth)
}

/// 根据账号 `OAuth2` 配置构建 [`GmailBackend`]。
fn build_gmail_backend(acc: &AccountConfig) -> Result<GmailBackend, MailError> {
    let SecretSourceConfig::OAuth2 {
        provider,
        client_id,
        client_secret_var,
        token_file,
    } = &acc.secret
    else {
        return Err(MailError::InvalidInput {
            field: "accounts.secret",
            reason: format!("gmail_api account `{}` requires oauth2 secret", acc.id),
        });
    };
    let oauth = build_oauth_client(provider.clone(), client_id, client_secret_var.as_deref())?;
    let gmail_cfg = GmailConfig::new(acc.id.clone(), acc.email.clone(), token_file.clone());
    GmailBackend::new(gmail_cfg, oauth)
}

/// 解析账号凭证并返回 `(SecretValue, 是否为 OAuth2 token)`；`OAuth2` 过期时自动静默刷新。
async fn resolve_account_secret(
    acc: &AccountConfig,
    secret_store: &MultiBackendSecretStore,
) -> Result<(SecretValue, bool), MailError> {
    if let SecretSourceConfig::OAuth2 {
        provider,
        client_id,
        client_secret_var,
        token_file,
    } = &acc.secret
    {
        let oauth = build_oauth_client(provider.clone(), client_id, client_secret_var.as_deref())?;
        let token = oauth.get_valid_access_token(&acc.id, token_file).await?;
        return Ok((token, true));
    }

    let secret = secret_store
        .get_secret(&acc.id)?
        .ok_or_else(|| MailError::AuthFailed {
            account: acc.id.clone(),
            reason: "secret not found".to_owned(),
        })?;
    Ok((secret, false))
}

/// 构造 `OAuthClient`（可选从环境变量读取 `client_secret`，不在配置文件中存明文）。
fn build_oauth_client(
    provider: mail_oauth::OAuthProvider,
    client_id: &str,
    client_secret_var: Option<&str>,
) -> Result<OAuthClient, MailError> {
    let client_secret = client_secret_var
        .and_then(|var| std::env::var(var).ok())
        .filter(|v| !v.is_empty())
        .map(SecretValue::new);
    OAuthClient::new(OAuthClientConfig {
        provider,
        client_id: client_id.to_owned(),
        client_secret,
    })
}

/// 允许集成测试注入自定义的 `AccountHandle`（如内存 `FakeMailBackend`），跳过真实网络。
pub async fn start_with_registry<F>(
    config: DaemonConfig,
    build_actors: F,
) -> Result<DaemonHandle, MailError>
where
    F: FnOnce(&AsyncMailStore, &EventBus, &CancellationToken, &TaskTracker) -> ActorRegistry,
{
    let store = match &config.store {
        StoreLocation::File(path) => AsyncMailStore::open(path.clone()).await?,
        StoreLocation::Memory => AsyncMailStore::open_in_memory().await?,
    };
    let event_bus = EventBus::new(config.event_bus_capacity);
    let shutdown = CancellationToken::new();
    let tracker = TaskTracker::new();
    let actors = build_actors(&store, &event_bus, &shutdown, &tracker);
    start_inner(
        config,
        store,
        event_bus,
        shutdown,
        tracker,
        actors,
        SenderRegistry::default(),
    )
    .await
}

/// 允许集成测试同时注入自定义 Actor 注册表与发信器注册表。
pub async fn start_with_actors_and_senders<F>(
    config: DaemonConfig,
    build: F,
) -> Result<DaemonHandle, MailError>
where
    F: FnOnce(
        &AsyncMailStore,
        &EventBus,
        &CancellationToken,
        &TaskTracker,
    ) -> (ActorRegistry, SenderRegistry),
{
    let store = match &config.store {
        StoreLocation::File(path) => AsyncMailStore::open(path.clone()).await?,
        StoreLocation::Memory => AsyncMailStore::open_in_memory().await?,
    };
    let event_bus = EventBus::new(config.event_bus_capacity);
    let shutdown = CancellationToken::new();
    let tracker = TaskTracker::new();
    let (actors, senders) = build(&store, &event_bus, &shutdown, &tracker);
    start_inner(config, store, event_bus, shutdown, tracker, actors, senders).await
}

/// 完成传输层准备（本机 Unix Socket / `HTTP` / 双栈）、Outbox Worker 与监听循环启动。
#[allow(clippy::too_many_lines)]
async fn start_inner(
    config: DaemonConfig,
    store: AsyncMailStore,
    event_bus: EventBus,
    shutdown: CancellationToken,
    tracker: TaskTracker,
    actors: ActorRegistry,
    senders: SenderRegistry,
) -> Result<DaemonHandle, MailError> {
    #[cfg(unix)]
    let (enable_unix, enable_http) = (
        matches!(
            config.transport_mode,
            ServerTransportMode::Local | ServerTransportMode::Both
        ),
        matches!(
            config.transport_mode,
            ServerTransportMode::Http | ServerTransportMode::Both
        ),
    );
    #[cfg(not(unix))]
    let (enable_unix, enable_http) = {
        if matches!(
            config.transport_mode,
            ServerTransportMode::Local | ServerTransportMode::Both
        ) {
            info!(
                "Unix Domain Socket is unavailable on this platform; enabling loopback HTTP listener instead"
            );
        }
        (false, true)
    };

    let http_listener = if enable_http {
        let listen_str = config.http_listen.as_deref().unwrap_or(DEFAULT_HTTP_LISTEN);
        let listener = tokio::net::TcpListener::bind(listen_str)
            .await
            .map_err(|err| {
                MailError::Internal(format!("failed to bind HTTP `{listen_str}`: {err}"))
            })?;
        let local_addr = listener.local_addr().map_err(|err| {
            MailError::Internal(format!("failed to inspect HTTP local_addr: {err}"))
        })?;
        validate_http_bind_security(&local_addr, config.http_token.is_some())?;
        Some((listener, local_addr))
    } else {
        None
    };

    #[cfg(unix)]
    let unix_listener = if enable_unix {
        prepare_socket_path(&config.socket_path).await?;
        let listener = UnixListener::bind(&config.socket_path).map_err(|err| {
            MailError::Internal(format!(
                "failed to bind socket `{}`: {err}",
                config.socket_path.display()
            ))
        })?;
        restrict_socket_permissions(&config.socket_path)?;
        Some((listener, SocketGuard::new(config.socket_path.clone())))
    } else {
        None
    };

    let (upload_dir, cleanup_uploads_on_exit) = match &config.store {
        StoreLocation::File(db_path) => {
            let parent = db_path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            (parent.join("tmp").join("uploads"), false)
        }
        StoreLocation::Memory => {
            let seq = MEM_UPLOAD_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            (
                std::env::temp_dir().join(format!("pigeon-uploads-{}-{seq}", process::id())),
                true,
            )
        }
    };
    let uploads = UploadStore::new(upload_dir.clone());

    let outbox_notify = spawn_outbox_worker_with_uploads(
        store.clone(),
        actors.clone(),
        senders.clone(),
        event_bus.clone(),
        Some(uploads.clone()),
        shutdown.clone(),
        &tracker,
    );

    let pid = process::id();
    let http_addr = http_listener.as_ref().map(|(_, addr)| *addr);
    let socket_path_str = if enable_unix {
        config.socket_path.display().to_string()
    } else {
        String::new()
    };
    let account_map: HashMap<AccountId, AccountConfig> = config
        .accounts
        .iter()
        .cloned()
        .map(|a| (a.id.clone(), a))
        .collect();

    let state = Arc::new(ServerState {
        pid,
        started_at: Instant::now(),
        socket_path: socket_path_str,
        event_bus: event_bus.clone(),
        store: store.clone(),
        actors,
        senders,
        tracker: tracker.clone(),
        config_path: config.config_path.clone(),
        account_configs: Arc::new(RwLock::new(account_map)),
        outbox_notify,
        uploads,
        shutdown: shutdown.clone(),
    });

    event_bus.publish(Event::DaemonReady { pid });
    info!(
        pid,
        mode = ?config.transport_mode,
        socket = if enable_unix {
            config.socket_path.display().to_string()
        } else {
            "-".to_owned()
        },
        http = http_addr.map_or_else(|| "-".to_owned(), |a| a.to_string()),
        "pigeon daemon listening"
    );

    #[cfg(unix)]
    let unix_task = unix_listener.map(|(listener, guard)| {
        let s = Arc::clone(&state);
        let t = tracker.clone();
        tokio::spawn(accept_loop(listener, s, guard, t))
    });
    let http_task = http_listener.map(|(listener, _addr)| {
        let s = Arc::clone(&state);
        let t = tracker.clone();
        let opts = HttpServerOptions {
            token: config.http_token.clone(),
            external_ui: config.external_ui.clone(),
            cors_origins: config.cors_origins.clone(),
        };
        tokio::spawn(http_accept_loop(listener, s, opts, t))
    });

    let accept_task = tokio::spawn(async move {
        #[cfg(unix)]
        if let Some(task) = unix_task {
            let _ = task.await;
        }
        if let Some(task) = http_task {
            let _ = task.await;
        }
        // 所有监听循环停止后，统一关闭 TaskTracker 并有界排空全部在途任务。
        tracker.close();
        if tokio::time::timeout(SHUTDOWN_DRAIN_TIMEOUT, tracker.wait())
            .await
            .is_err()
        {
            warn!(
                timeout_secs = SHUTDOWN_DRAIN_TIMEOUT.as_secs(),
                "timed out waiting for active tasks to drain"
            );
        }
        if cleanup_uploads_on_exit {
            let _ = fs::remove_dir_all(&upload_dir);
        }
    });

    Ok(DaemonHandle {
        socket_path: config.socket_path,
        http_addr,
        event_bus,
        store,
        shutdown,
        accept_task,
    })
}

/// 启动 Daemon 并阻塞直到收到 `SIGINT`、`SIGTERM` 或 `Request::Shutdown`。
pub async fn run(config: DaemonConfig) -> Result<(), MailError> {
    let handle = start(config).await?;
    let shutdown_token = handle.shutdown_token();

    // `tokio::select!` 会同时等待多个异步事件，哪个先发生就走哪条分支（其余分支自动取消）：
    // - 分支 1：有客户端发了 `pigeon shutdown`，`shutdown_token` 被 cancel
    // - 分支 2：终端按了 Ctrl+C（SIGINT）或系统发来 SIGTERM
    tokio::select! {
        () = shutdown_token.cancelled() => {
            info!("shutdown requested via IPC");
        }
        () = wait_for_termination_signal() => {
            info!("termination signal received, shutting down gracefully");
            handle.shutdown();
        }
    }

    // 等待后台 accept 循环把所有在途连接排空、并触发 SocketGuard 清理文件。
    handle.wait().await
}

/// 准备 Socket 路径：自动创建父目录、防重复启动、清理异常退出残留的死 Socket 文件。
#[cfg(unix)]
async fn prepare_socket_path(socket_path: &Path) -> Result<(), MailError> {
    if let Some(parent) = socket_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|err| {
            MailError::Internal(format!(
                "failed to create socket directory `{}`: {err}",
                parent.display()
            ))
        })?;
    }

    if socket_path.exists() {
        // 先试着连一下：能连上说明真的有另一个存活 Daemon 正在监听，必须拒绝启动。
        if UnixStream::connect(socket_path).await.is_ok() {
            return Err(MailError::Conflict {
                reason: format!(
                    "another daemon instance is already listening at `{}`",
                    socket_path.display()
                ),
            });
        }
        // 连不上说明是上次进程崩溃（如 SIGKILL）留下的残留死文件，安全删除即可。
        fs::remove_file(socket_path).map_err(|err| {
            MailError::Internal(format!(
                "failed to remove stale socket `{}`: {err}",
                socket_path.display()
            ))
        })?;
    }

    Ok(())
}

/// 将 Unix Domain Socket 文件权限设为 `0600`（仅文件所有者可读写）。
///
/// 这是本地多用户系统的安全边界：只有当前账号启动的 CLI 才能连接本 Daemon。
#[cfg(unix)]
fn restrict_socket_permissions(socket_path: &Path) -> Result<(), MailError> {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(socket_path, fs::Permissions::from_mode(0o600)).map_err(|err| {
        MailError::Internal(format!(
            "failed to set 0600 permissions on `{}`: {err}",
            socket_path.display()
        ))
    })
}

/// 挂起等待操作系统终止信号（Unix 下同时监听 `SIGINT`/`Ctrl+C` 和 `SIGTERM`）。
async fn wait_for_termination_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};

        let mut sigterm = signal(SignalKind::terminate());
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            () = async {
                if let Ok(ref mut stream) = sigterm {
                    let _ = stream.recv().await;
                } else {
                    // 注册 SIGTERM 失败时用一个永远不会完成的 Future 占位，
                    // 这样 `select!` 仍能继续等待上面的 Ctrl+C，而不会立刻误退出。
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }

    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// 主监听循环：不断接收新客户端连接，并为每条连接派发独立异步任务。
///
/// 参数 `_guard` 的所有权被移动到这里，循环退出时自动 Drop 删除 `.sock` 文件；
/// `tracker` 同时跟踪所有客户端连接与 `AccountActor` 任务，确保统一优雅排空。
#[cfg(unix)]
async fn accept_loop(
    listener: UnixListener,
    state: Arc<ServerState>,
    _guard: SocketGuard,
    tracker: TaskTracker,
) {
    loop {
        tokio::select! {
            () = state.shutdown.cancelled() => {
                debug!("accept loop stopping due to shutdown");
                break;
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _addr)) => {
                        // `Arc::clone` 只把引用计数 +1，并不会深拷贝整个 ServerState。
                        let conn_state = Arc::clone(&state);
                        tracker.spawn(async move {
                            if let Err(err) = handle_connection(stream, conn_state).await {
                                debug!(error = %err, "client connection closed with error");
                            }
                        });
                    }
                    Err(err) => {
                        warn!(error = %err, "failed to accept client connection");
                        tokio::time::sleep(ACCEPT_ERROR_BACKOFF).await;
                    }
                }
            }
        }
    }
}

/// 处理单个客户端连接：有界读取一帧请求 → 解码与版本检查 → 分发到对应分支。
#[cfg(unix)]
async fn handle_connection(stream: UnixStream, state: Arc<ServerState>) -> io::Result<()> {
    // 把双向 Socket 拆成独立的“读半部”和“写半部”，方便 `watch` 模式下同时收/发而不冲突。
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    // 1. 带上限与超时地读取一行 NDJSON，防止恶意/异常大包或挂起连接占用资源。
    let raw_line =
        match tokio::time::timeout(UNIX_READ_TIMEOUT, read_bounded_line(&mut reader)).await {
            Ok(Ok(line)) => line,
            Ok(Err(err)) => return Err(err),
            Err(_) => {
                debug!("unix client request read timed out");
                return Ok(());
            }
        };
    let raw_line = match raw_line {
        ReadLine::Eof => return Ok(()),
        ReadLine::TooLarge { size } => {
            let err = RpcError {
                code: "FRAME_TOO_LARGE".to_owned(),
                message: format!(
                    "frame size {size} bytes exceeds maximum {} bytes",
                    mail_protocol::MAX_FRAME_BYTES
                ),
                exit_code: 2,
                retryable: false,
            };
            let _ = write_frame(&mut write_half, &ResponseEnvelope::err(0, err)).await;
            return Ok(());
        }
        ReadLine::Line(bytes) => bytes,
    };

    // 2. JSON 解码（内部会顺带触发 `mail-core` 所有 Newtype 的校验防线）。
    let envelope: RequestEnvelope = match decode_line(&raw_line) {
        Ok(env) => env,
        Err(codec_err) => {
            let rpc_err = codec_error_to_rpc_error(&codec_err);
            let _ = write_frame(&mut write_half, &ResponseEnvelope::err(0, rpc_err)).await;
            return Ok(());
        }
    };

    // 3. 校验 IPC 协议主版本号，防止新旧版本客户端/服务端静默误解析。
    if envelope.protocol_version != PROTOCOL_VERSION {
        let err = MailError::InvalidInput {
            field: "protocol_version",
            reason: format!(
                "unsupported protocol version {} (expected {PROTOCOL_VERSION})",
                envelope.protocol_version
            ),
        };
        write_frame(&mut write_half, &ResponseEnvelope::err(envelope.id, err)).await?;
        return Ok(());
    }

    // 4. 按请求枚举分支执行：`watch` 为长连接流模式，其余为单次请求-响应。
    match envelope.request {
        Request::Watch { account } => {
            handle_watch(envelope.id, account, reader, write_half, &state).await?;
        }
        Request::Shutdown => {
            // 先把确认回包写回给客户端并 flush，再广播退出事件并取消令牌。
            write_frame(
                &mut write_half,
                &ResponseEnvelope::ok(envelope.id, Response::ShutdownAck),
            )
            .await?;
            if !state.shutdown.is_cancelled() {
                state.event_bus.publish(Event::DaemonShuttingDown);
                state.shutdown.cancel();
            }
        }
        req => {
            let reply = dispatch_request(envelope.id, req, &state).await;
            write_frame(&mut write_half, &reply).await?;
        }
    }

    Ok(())
}

/// 分发单次请求-响应类 RPC 命令，统一返回 [`ResponseEnvelope`]。
#[allow(clippy::too_many_lines)]
pub(crate) async fn dispatch_request(
    req_id: u64,
    request: Request,
    state: &ServerState,
) -> ResponseEnvelope {
    let result = match request {
        Request::Ping => Ok(Response::Pong {
            pid: state.pid,
            protocol_version: PROTOCOL_VERSION,
        }),
        Request::Status => Ok(Response::Status(DaemonStatus {
            pid: state.pid,
            uptime_secs: state.started_at.elapsed().as_secs(),
            socket_path: state.socket_path.clone(),
            accounts: state.actors.statuses(),
        })),
        Request::ListAccounts => state.store.list_accounts().await.map(Response::Accounts),
        Request::ListFolders { account } => match state.actors.get(&account) {
            // 有在线 Actor 时走远端同步并自动回写 SQLite 缓存；否则回退查本地缓存。
            Some(actor) => actor.list_folders().await.map(Response::Folders),
            None => state
                .store
                .list_folders(account)
                .await
                .map(Response::Folders),
        },
        Request::ListMessages {
            account,
            folder,
            limit,
            offset,
        } => match state.actors.get(&account) {
            Some(actor) => actor
                .list_messages(folder, limit, offset)
                .await
                .map(Response::Messages),
            None => state
                .store
                .list_messages(account, folder, limit, offset)
                .await
                .map(Response::Messages),
        },
        Request::ReadMessage {
            account,
            folder,
            uid,
        } => {
            // 优先命中本地 SQLite 正文缓存（支持同账号跨文件夹复用 `message_id` 正文，毫秒级秒开）。
            if let Ok(Some(cached)) = state
                .store
                .get_message_with_body_fallback(account.clone(), folder.clone(), uid)
                .await
                && (cached.text_body.is_some() || cached.html_body.is_some())
            {
                Ok(Response::Message(Box::new(cached)))
            } else {
                match state.actors.get(&account) {
                    Some(actor) => actor
                        .read_message(folder, uid)
                        .await
                        .map(|detail| Response::Message(Box::new(detail))),
                    None => Err(MailError::MessageNotFound { folder, uid }),
                }
            }
        }
        Request::SaveAttachment {
            account,
            folder,
            uid,
            part_id,
            dest_path,
        } => {
            let actor = state
                .actors
                .get(&account)
                .ok_or(MailError::AccountNotFound(account));
            match actor {
                Ok(handle) => match handle.fetch_attachment(folder, uid, part_id).await {
                    Ok(data) => {
                        let final_path = if dest_path.is_dir() {
                            dest_path.join(sanitize_filename(&data.meta.filename))
                        } else {
                            dest_path
                        };
                        if let Some(parent) =
                            final_path.parent().filter(|p| !p.as_os_str().is_empty())
                            && let Err(err) = fs::create_dir_all(parent)
                        {
                            Err(MailError::Internal(format!(
                                "failed to create destination directory `{}`: {err}",
                                parent.display()
                            )))
                        } else if let Err(err) = fs::write(&final_path, &data.bytes) {
                            Err(MailError::Internal(format!(
                                "failed to write attachment `{}`: {err}",
                                final_path.display()
                            )))
                        } else {
                            Ok(Response::AttachmentSaved {
                                path: final_path,
                                filename: data.meta.filename,
                                content_type: data.meta.content_type,
                                size_bytes: data.meta.size_bytes,
                            })
                        }
                    }
                    Err(err) => Err(err),
                },
                Err(err) => Err(err),
            }
        }
        Request::SaveDraft {
            account,
            folder,
            replace_uid,
            mut message,
        } => {
            if let Err(err) = resolve_outgoing_uploads(&state.uploads, &mut message) {
                Err(err)
            } else {
                let actor = state
                    .actors
                    .get(&account)
                    .ok_or(MailError::AccountNotFound(account));
                match actor {
                    Ok(handle) => handle.save_draft(folder, *message, replace_uid).await.map(
                        |(saved_folder, uid)| Response::DraftSaved {
                            folder: saved_folder,
                            uid,
                        },
                    ),
                    Err(err) => Err(err),
                }
            }
        }
        Request::DeleteMessage {
            account,
            folder,
            uid,
        } => match state.actors.get(&account) {
            Some(handle) => handle
                .delete_message(folder.clone(), uid)
                .await
                .map(|()| Response::MessageDeleted { folder, uid }),
            None => state
                .store
                .delete_message(account, folder.clone(), uid)
                .await
                .map(|_| Response::MessageDeleted { folder, uid }),
        },
        Request::MoveMessage {
            account,
            from,
            uid,
            to,
        } => {
            let actor = state
                .actors
                .get(&account)
                .ok_or(MailError::AccountNotFound(account));
            match actor {
                Ok(handle) => handle
                    .move_message(from.clone(), uid, to.clone())
                    .await
                    .map(|new_uid| Response::MessageMoved { from, to, new_uid }),
                Err(err) => Err(err),
            }
        }
        Request::SetFlags {
            account,
            folder,
            uid,
            seen,
            flagged,
        } => match state.actors.get(&account) {
            Some(handle) => handle
                .set_flags(folder.clone(), uid, seen, flagged)
                .await
                .map(|()| Response::FlagsUpdated { folder, uid }),
            None => state
                .store
                .update_message_flags(account, folder.clone(), uid, seen, flagged)
                .await
                .map(|_| Response::FlagsUpdated { folder, uid }),
        },
        Request::SendMessage {
            account,
            idempotency_key,
            mut message,
        } => {
            if let Err(err) = resolve_outgoing_uploads(&state.uploads, &mut message) {
                Err(err)
            } else {
                // 先幂等落盘到 Outbox，广播状态更新，再唤醒后台 OutboxWorker 立即执行外发与归档。
                state
                    .store
                    .enqueue_outbox(account.clone(), idempotency_key.clone(), *message)
                    .await
                    .map(|record| {
                        state.event_bus.publish(Event::OutboxUpdated {
                            account,
                            outbox_id: record.id,
                            status: record.status.clone(),
                        });
                        state.outbox_notify.notify_one();
                        Response::SendQueued {
                            outbox_id: record.id,
                            idempotency_key,
                            status: record.status,
                        }
                    })
            }
        }
        Request::SearchMessages {
            account,
            query,
            limit,
            remote,
            folder,
        } => {
            if remote {
                let actor = state
                    .actors
                    .get(&account)
                    .ok_or(MailError::AccountNotFound(account));
                match actor {
                    Ok(handle) => handle
                        .search_messages(folder, query, limit)
                        .await
                        .map(Response::Messages),
                    Err(err) => Err(err),
                }
            } else {
                state
                    .store
                    .search_messages(account, query, limit)
                    .await
                    .map(Response::Messages)
            }
        }
        Request::ListOutbox {
            pending_only,
            limit,
        } => state
            .store
            .list_outbox(pending_only, limit)
            .await
            .map(|rows| Response::Outbox(rows.into_iter().map(record_to_outbox_item).collect())),
        req @ Request::UpsertAccount { .. } => handle_upsert_account(req, state).await,
        Request::RenameAccount {
            account,
            display_name,
        } => handle_rename_account(account, display_name, state).await,
        Request::DeleteAccount { account } => handle_delete_account(account, state).await,
        unimplemented => {
            let method = request_name(&unimplemented);
            Err(MailError::Internal(format!(
                "method `{method}` is not implemented yet"
            )))
        }
    };

    match result {
        Ok(data) => ResponseEnvelope::ok(req_id, data),
        Err(err) => ResponseEnvelope::err(req_id, err),
    }
}

/// 处理 `watch` 长连接：持续把匹配账号过滤条件的事件推送给客户端。
#[cfg(unix)]
async fn handle_watch(
    req_id: u64,
    account_filter: Option<AccountId>,
    mut reader: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut write_half: tokio::net::unix::OwnedWriteHalf,
    state: &ServerState,
) -> io::Result<()> {
    // 关键顺序：必须“先订阅，再回复 WatchStarted”！
    // 如果顺序反过来，客户端刚收到 WatchStarted 到服务端真正调用 subscribe() 之间
    // 发生的事件就会悄悄丢掉。
    let mut rx = state.event_bus.subscribe();
    let ack = Response::WatchStarted {
        account: account_filter.clone(),
    };
    write_frame(&mut write_half, &ResponseEnvelope::ok(req_id, ack)).await?;

    // 用于探测客户端是否断开连接的丢弃缓冲区（watch 客户端不会再发请求数据）。
    let mut discard = [0_u8; 64];
    loop {
        // 三路并发等待：
        // 1) 事件总线来新事件 → 过账号过滤后推给客户端
        // 2) 客户端关闭了连接（读到 EOF = 0 或出错） → 主动结束本协程释放资源
        // 3) Daemon 收到退出信号 → 尽量把已入队事件发完再断开
        tokio::select! {
            recv = rx.recv() => {
                match recv {
                    Ok(event_env) => {
                        if matches_account_filter(&event_env, account_filter.as_ref()) {
                            write_frame(&mut write_half, &event_env).await?;
                        }
                        if matches!(event_env.event, Event::DaemonShuttingDown) {
                            break;
                        }
                    }
                    // 该订阅者读取太慢导致环形缓冲被覆盖：记告警后继续消费最新事件。
                    Err(RecvError::Lagged(skipped)) => {
                        warn!(skipped, "watch subscriber lagged behind event bus");
                    }
                    Err(RecvError::Closed) => break,
                }
            }
            read_res = reader.read(&mut discard) => {
                match read_res {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
            () = state.shutdown.cancelled() => {
                // 修复 select! 竞态：退出瞬间 `rx.recv()` 和 `shutdown.cancelled()`
                // 可能同时就绪；若先选中了退出分支，用 `try_recv()` 把缓冲里残余的事件
                // （尤其是 `DaemonShuttingDown`）冲刷给客户端后再关闭连接。
                while let Ok(event_env) = rx.try_recv() {
                    if matches_account_filter(&event_env, account_filter.as_ref()) {
                        write_frame(&mut write_half, &event_env).await?;
                    }
                }
                break;
            }
        }
    }

    Ok(())
}

/// 判断事件是否满足 `watch --account <id>` 过滤条件。
///
/// 全局生命周期事件（`DaemonReady` / `DaemonShuttingDown`）始终放行，
/// 确保按账号过滤的订阅者也能感知 Daemon 退出。
#[cfg(unix)]
fn matches_account_filter(event_env: &EventEnvelope, filter: Option<&AccountId>) -> bool {
    let Some(expected) = filter else {
        return true;
    };
    match &event_env.event {
        Event::DaemonReady { .. } | Event::DaemonShuttingDown => true,
        Event::AccountStateChanged { account, .. }
        | Event::NewMail { account, .. }
        | Event::OutboxUpdated { account, .. }
        | Event::SyncCompleted { account, .. } => account == expected,
    }
}

/// 有界单行读取结果。
#[cfg(unix)]
enum ReadLine {
    /// 对端正常关闭连接（未读到任何字节）。
    Eof,
    /// 单行长度超过了 `MAX_FRAME_BYTES`。
    TooLarge { size: usize },
    /// 成功读取到一行字节（通常包含末尾 `\n`）。
    Line(Vec<u8>),
}

/// 带最大字节数上限地读取一行 NDJSON，防止恶意超长输入导致 OOM。
///
/// 技巧：用 `.take(MAX_FRAME_BYTES + 1)` 把读取上限多放 1 字节；
/// 只要实际读到超过 `MAX_FRAME_BYTES`，就能立刻判定超长，而不必等对端发完 `\n`。
#[cfg(unix)]
async fn read_bounded_line<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
) -> io::Result<ReadLine> {
    let limit = mail_protocol::MAX_FRAME_BYTES + 1;
    let mut buf = Vec::new();
    let n = reader
        .take(limit as u64)
        .read_until(b'\n', &mut buf)
        .await?;
    if n == 0 {
        return Ok(ReadLine::Eof);
    }
    if buf.len() > mail_protocol::MAX_FRAME_BYTES {
        return Ok(ReadLine::TooLarge { size: buf.len() });
    }
    Ok(ReadLine::Line(buf))
}

/// 将任意可序列化响应或事件编码为单行 NDJSON 写入 Socket 并立即 `flush`。
#[cfg(unix)]
async fn write_frame<T: serde::Serialize>(
    writer: &mut tokio::net::unix::OwnedWriteHalf,
    value: &T,
) -> io::Result<()> {
    let bytes = encode_line(value)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
    writer.write_all(&bytes).await?;
    writer.flush().await
}

/// 将编解码错误转换为可经由 IPC 返回的结构化 `RpcError`（统一映射为输入错误退出码 `2`）。
pub(crate) fn codec_error_to_rpc_error(err: &CodecError) -> RpcError {
    let code = match err {
        CodecError::FrameTooLarge { .. } => "FRAME_TOO_LARGE",
        CodecError::InvalidJson(_) => "INVALID_JSON",
        CodecError::EmptyFrame => "EMPTY_FRAME",
    };
    RpcError {
        code: code.to_owned(),
        message: err.to_string(),
        exit_code: 2,
        retryable: false,
    }
}

/// 将消息附件中的 `upload_id` 解析为 Daemon 临时上传文件的绝对路径。
fn resolve_outgoing_uploads(
    uploads: &UploadStore,
    message: &mut mail_core::OutgoingMessage,
) -> Result<(), MailError> {
    for att in &mut message.attachments {
        if let Some(upload_id) = att.upload_id.as_deref() {
            att.path = uploads.resolve_path(upload_id)?;
        }
    }
    Ok(())
}

/// 返回请求方法对应的稳定字符串名称，用于错误提示与日志。
const fn request_name(req: &Request) -> &'static str {
    match req {
        Request::Ping => "ping",
        Request::Status => "status",
        Request::Shutdown => "shutdown",
        Request::Watch { .. } => "watch",
        Request::ListAccounts => "list_accounts",
        Request::ListFolders { .. } => "list_folders",
        Request::ListMessages { .. } => "list_messages",
        Request::ReadMessage { .. } => "read_message",
        Request::SaveAttachment { .. } => "save_attachment",
        Request::SaveDraft { .. } => "save_draft",
        Request::DeleteMessage { .. } => "delete_message",
        Request::SendMessage { .. } => "send_message",
        Request::MoveMessage { .. } => "move_message",
        Request::SetFlags { .. } => "set_flags",
        Request::SearchMessages { .. } => "search_messages",
        Request::ListOutbox { .. } => "list_outbox",
        Request::UpsertAccount { .. } => "upsert_account",
        Request::RenameAccount { .. } => "rename_account",
        Request::DeleteAccount { .. } => "delete_account",
    }
}

/// 热新增或更新账号：校验参数、以 `0600` 写入凭证、原子更新 `config.toml` 并重启对应 `AccountActor`。
#[allow(clippy::too_many_lines)]
async fn handle_upsert_account(req: Request, state: &ServerState) -> Result<Response, MailError> {
    let Request::UpsertAccount {
        id,
        display_name,
        email,
        protocol,
        imap_host,
        imap_port,
        imap_tls,
        imap_username,
        smtp_host,
        smtp_port,
        smtp_security,
        smtp_username,
        jmap_server_url,
        secret,
        sync_on_start,
        proxy,
    } = req
    else {
        return Err(MailError::Internal("expected UpsertAccount".to_owned()));
    };

    let existing = state
        .account_configs
        .read()
        .ok()
        .and_then(|g| g.get(&id).cloned());

    let secret_updated = secret
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    let secret_source =
        match secret.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw_secret) => {
                let dir = state
                    .config_path
                    .as_deref()
                    .and_then(Path::parent)
                    .filter(|p| !p.as_os_str().is_empty())
                    .map_or_else(|| PathBuf::from("/tmp"), Path::to_path_buf);
                let secret_path = dir.join(format!("{id}.secret"));
                write_secret_file_0600(&secret_path, raw_secret)?;
                SecretSourceConfig::File { path: secret_path }
            }
            None => existing.as_ref().map(|a| a.secret.clone()).ok_or_else(|| {
                MailError::InvalidInput {
                    field: "secret",
                    reason: "secret is required when adding a new account".to_owned(),
                }
            })?,
        };

    let imap = imap_host
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .map(|host| ImapAccountConfig {
            host: host.to_owned(),
            port: imap_port.unwrap_or(993),
            username: imap_username.filter(|u| !u.trim().is_empty()),
            tls: imap_tls.unwrap_or(true),
            connect_timeout_secs: 15,
        });

    let smtp = match smtp_host
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty())
    {
        Some(host) => {
            let security = match smtp_security
                .as_deref()
                .unwrap_or("implicit_tls")
                .to_ascii_lowercase()
                .as_str()
            {
                "implicit_tls" => SmtpSecurity::ImplicitTls,
                "start_tls" | "starttls" => SmtpSecurity::StartTls,
                "plaintext" => SmtpSecurity::Plaintext,
                other => {
                    return Err(MailError::InvalidInput {
                        field: "smtp_security",
                        reason: format!("unsupported smtp_security `{other}`"),
                    });
                }
            };
            Some(SmtpAccountConfig {
                host: host.to_owned(),
                port: smtp_port.unwrap_or(match security {
                    SmtpSecurity::StartTls => 587,
                    SmtpSecurity::ImplicitTls => 465,
                    SmtpSecurity::Plaintext => 25,
                }),
                username: smtp_username.filter(|u| !u.trim().is_empty()),
                security,
                rate_limit_ms: 1000,
                connect_timeout_secs: 15,
            })
        }
        None => None,
    };

    let jmap = jmap_server_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(|url| JmapAccountConfig {
            server_url: url.to_owned(),
        });

    let resolved_proxy = match proxy.as_deref() {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                let _ = ProxyConfig::parse(trimmed)?;
                Some(trimmed.to_owned())
            }
        }
        None => existing.as_ref().and_then(|a| a.proxy.clone()),
    };

    let acc = AccountConfig {
        id: id.clone(),
        display_name: if display_name.trim().is_empty() {
            id.as_str().to_owned()
        } else {
            display_name.trim().to_owned()
        },
        email,
        protocol,
        imap,
        smtp,
        jmap,
        sync_on_start: sync_on_start.unwrap_or(true),
        proxy: resolved_proxy,
        secret: secret_source,
    };

    let summary = acc.to_summary();

    // 若仅修改显示名称等非连接参数（且凭证与代理未变更、Actor 在线），直接更新元数据避免触发重连与全量同步。
    let connection_unchanged = !secret_updated
        && state.actors.get(&id).is_some()
        && existing.as_ref().is_some_and(|old| {
            old.email == acc.email
                && old.protocol == acc.protocol
                && old.imap == acc.imap
                && old.smtp == acc.smtp
                && old.jmap == acc.jmap
                && old.proxy == acc.proxy
        });
    if connection_unchanged {
        state.store.upsert_account(summary.clone()).await?;
        if let Ok(mut g) = state.account_configs.write() {
            g.insert(id, acc);
        }
        persist_accounts_to_config(state)?;
        return Ok(Response::AccountSaved(summary));
    }

    // 校验协议必填参数后再落盘，防止写入半残配置。
    let secret_store = MultiBackendSecretStore::from_accounts(std::slice::from_ref(&acc));
    let mut temp_handles = HashMap::new();
    let mut temp_senders = HashMap::new();
    let child_cancel = state.shutdown.child_token();

    state.store.upsert_account(summary.clone()).await?;
    let outcome = start_account_backend(
        &acc,
        &secret_store,
        &state.store,
        &state.event_bus,
        &child_cancel,
        &state.tracker,
        &mut temp_handles,
        &mut temp_senders,
    )
    .await;

    if let Err(err) = outcome {
        child_cancel.cancel();
        state.actors.set_offline_error(AccountRuntimeStatus {
            account: id.clone(),
            state: AccountConnectionState::Error,
            last_error: Some(err.to_string()),
        });
        return Err(err);
    }

    if let Some((_k, handle)) = temp_handles.into_iter().next() {
        state.actors.upsert(&id, handle, child_cancel);
    }
    if let Some((_k, entry)) = temp_senders.into_iter().next() {
        state.senders.insert(id.clone(), entry);
    } else {
        state.senders.remove(&id);
    }
    if let Ok(mut g) = state.account_configs.write() {
        g.insert(id, acc);
    }
    persist_accounts_to_config(state)?;
    Ok(Response::AccountSaved(summary))
}

/// 仅更新账号显示名称 / 备注（不重建 Actor，不影响连接与凭证）。
async fn handle_rename_account(
    account: AccountId,
    display_name: String,
    state: &ServerState,
) -> Result<Response, MailError> {
    let trimmed = display_name.trim();
    if trimmed.is_empty() {
        return Err(MailError::InvalidInput {
            field: "display_name",
            reason: "display_name must not be empty".to_owned(),
        });
    }
    let mut acc = state
        .account_configs
        .read()
        .ok()
        .and_then(|g| g.get(&account).cloned())
        .ok_or_else(|| MailError::AccountNotFound(account.clone()))?;
    acc.display_name = trimmed.to_owned();
    let summary = acc.to_summary();
    state.store.upsert_account(summary.clone()).await?;
    if let Ok(mut g) = state.account_configs.write() {
        g.insert(account, acc);
    }
    persist_accounts_to_config(state)?;
    Ok(Response::AccountSaved(summary))
}

/// 热移除账号：停止后台 Actor、清理 SQLite 缓存与凭证文件并持久化 `config.toml`。
async fn handle_delete_account(
    account: AccountId,
    state: &ServerState,
) -> Result<Response, MailError> {
    state.actors.remove(&account);
    state.senders.remove(&account);
    let removed_cfg = state
        .account_configs
        .write()
        .ok()
        .and_then(|mut g| g.remove(&account));
    let _ = state.store.delete_account(account.clone()).await?;

    if let Some(cfg) = removed_cfg
        && let SecretSourceConfig::File { path } = cfg.secret
        && path.exists()
    {
        let _ = fs::remove_file(path);
    }
    persist_accounts_to_config(state)?;
    Ok(Response::AccountDeleted { account })
}

/// 原子写回 `config.toml`（仅替换 `accounts` 列表，原样保留 `[server]` 与 `[client]`）。
fn persist_accounts_to_config(state: &ServerState) -> Result<(), MailError> {
    let Some(path) = state.config_path.as_deref() else {
        return Ok(());
    };
    let mut cfg = load_config_or_default(path)?;
    let mut accounts: Vec<AccountConfig> = state
        .account_configs
        .read()
        .map_err(|_| MailError::Internal("account_configs lock poisoned".to_owned()))?
        .values()
        .cloned()
        .collect();
    accounts.sort_by(|a, b| a.id.cmp(&b.id));
    cfg.accounts = accounts;
    save_config_atomic(path, &cfg)
}

/// 将存储层的 [`mail_store::OutboxRecord`] 转为 IPC 返回的 [`OutboxItem`]。
fn record_to_outbox_item(record: mail_store::OutboxRecord) -> OutboxItem {
    OutboxItem {
        id: record.id,
        account: record.account_id,
        idempotency_key: record.idempotency_key,
        status: record.status,
        subject: record.message.subject,
        to: record.message.to,
        attempts: record.attempts,
        created_at: record.created_at,
        updated_at: record.updated_at,
    }
}
