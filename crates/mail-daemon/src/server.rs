//! Unix Domain Socket IPC 服务端与生命周期管理。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mail_core::{AccountId, MailError};
use mail_protocol::{
    CodecError, DaemonStatus, Event, EventEnvelope, PROTOCOL_VERSION, Request, RequestEnvelope,
    Response, ResponseEnvelope, RpcError, decode_line, encode_line,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast::error::RecvError;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tracing::{debug, info, warn};

use crate::config::DaemonConfig;
use crate::event_bus::EventBus;

/// 优雅退出时等待在途连接排空的超时时间。
const SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

/// RAII 守卫：在 Daemon 退出或任务被 Drop 时自动清理 Socket 文件。
struct SocketGuard {
    path: PathBuf,
}

impl SocketGuard {
    fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl Drop for SocketGuard {
    fn drop(&mut self) {
        if let Err(err) = fs::remove_file(&self.path)
            && err.kind() != io::ErrorKind::NotFound
        {
            warn!(path = %self.path.display(), error = %err, "failed to remove socket file");
        }
    }
}

/// 服务端共享只读状态（全部字段天然无锁或内部异步同步）。
struct ServerState {
    pid: u32,
    started_at: Instant,
    socket_path: String,
    event_bus: EventBus,
    shutdown: CancellationToken,
}

/// 已启动的 Daemon 实例句柄，便于嵌入调用与异步集成测试。
pub struct DaemonHandle {
    socket_path: PathBuf,
    event_bus: EventBus,
    shutdown: CancellationToken,
    accept_task: JoinHandle<()>,
}

impl DaemonHandle {
    /// 返回正在监听的 Unix Domain Socket 路径。
    #[must_use]
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// 返回事件总线克隆句柄，供外部模块或测试发布事件。
    #[must_use]
    pub fn event_bus(&self) -> EventBus {
        self.event_bus.clone()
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

/// 绑定 Unix Domain Socket 并立即在后台启动 accept 循环。
///
/// 返回前已完成 Socket 权限设置（`0600`）并发布了 `Event::DaemonReady`。
pub async fn start(config: DaemonConfig) -> Result<DaemonHandle, MailError> {
    prepare_socket_path(&config.socket_path).await?;
    let listener = UnixListener::bind(&config.socket_path).map_err(|err| {
        MailError::Internal(format!(
            "failed to bind socket `{}`: {err}",
            config.socket_path.display()
        ))
    })?;
    restrict_socket_permissions(&config.socket_path)?;

    let pid = process::id();
    let event_bus = EventBus::new(config.event_bus_capacity);
    let shutdown = CancellationToken::new();
    let socket_path_str = config.socket_path.display().to_string();

    let state = Arc::new(ServerState {
        pid,
        started_at: Instant::now(),
        socket_path: socket_path_str,
        event_bus: event_bus.clone(),
        shutdown: shutdown.clone(),
    });

    let guard = SocketGuard::new(config.socket_path.clone());
    event_bus.publish(Event::DaemonReady { pid });
    info!(
        pid,
        socket = %config.socket_path.display(),
        "pigeon daemon listening"
    );

    let accept_task = tokio::spawn(accept_loop(listener, state, guard));
    Ok(DaemonHandle {
        socket_path: config.socket_path,
        event_bus,
        shutdown,
        accept_task,
    })
}

/// 启动 Daemon 并阻塞直到收到 `SIGINT`、`SIGTERM` 或 `Request::Shutdown`。
pub async fn run(config: DaemonConfig) -> Result<(), MailError> {
    let handle = start(config).await?;
    let shutdown_token = handle.shutdown_token();

    tokio::select! {
        () = shutdown_token.cancelled() => {
            info!("shutdown requested via IPC");
        }
        () = wait_for_termination_signal() => {
            info!("termination signal received, shutting down gracefully");
            handle.shutdown();
        }
    }

    handle.wait().await
}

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
        // 先探测是否已有存活 Daemon 占用此 Socket。
        if UnixStream::connect(socket_path).await.is_ok() {
            return Err(MailError::Conflict {
                reason: format!(
                    "another daemon instance is already listening at `{}`",
                    socket_path.display()
                ),
            });
        }
        // 连接失败说明是上次异常退出的残留死文件，安全清理。
        fs::remove_file(socket_path).map_err(|err| {
            MailError::Internal(format!(
                "failed to remove stale socket `{}`: {err}",
                socket_path.display()
            ))
        })?;
    }

    Ok(())
}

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

async fn accept_loop(listener: UnixListener, state: Arc<ServerState>, _guard: SocketGuard) {
    let tracker = TaskTracker::new();

    loop {
        tokio::select! {
            () = state.shutdown.cancelled() => {
                debug!("accept loop stopping due to shutdown");
                break;
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _addr)) => {
                        let conn_state = Arc::clone(&state);
                        tracker.spawn(async move {
                            if let Err(err) = handle_connection(stream, conn_state).await {
                                debug!(error = %err, "client connection closed with error");
                            }
                        });
                    }
                    Err(err) => {
                        warn!(error = %err, "failed to accept client connection");
                    }
                }
            }
        }
    }

    tracker.close();
    if tokio::time::timeout(SHUTDOWN_DRAIN_TIMEOUT, tracker.wait())
        .await
        .is_err()
    {
        warn!(
            timeout_secs = SHUTDOWN_DRAIN_TIMEOUT.as_secs(),
            "timed out waiting for active client connections to drain"
        );
    }
}

async fn handle_connection(stream: UnixStream, state: Arc<ServerState>) -> io::Result<()> {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    let raw_line = match read_bounded_line(&mut reader).await? {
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

    let envelope: RequestEnvelope = match decode_line(&raw_line) {
        Ok(env) => env,
        Err(codec_err) => {
            let rpc_err = codec_error_to_rpc_error(&codec_err);
            let _ = write_frame(&mut write_half, &ResponseEnvelope::err(0, rpc_err)).await;
            return Ok(());
        }
    };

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

    match envelope.request {
        Request::Watch { account } => {
            handle_watch(envelope.id, account, reader, write_half, &state).await?;
        }
        Request::Ping => {
            let resp = Response::Pong {
                pid: state.pid,
                protocol_version: PROTOCOL_VERSION,
            };
            write_frame(&mut write_half, &ResponseEnvelope::ok(envelope.id, resp)).await?;
        }
        Request::Status => {
            let status = DaemonStatus {
                pid: state.pid,
                uptime_secs: state.started_at.elapsed().as_secs(),
                socket_path: state.socket_path.clone(),
                accounts: Vec::new(),
            };
            write_frame(
                &mut write_half,
                &ResponseEnvelope::ok(envelope.id, Response::Status(status)),
            )
            .await?;
        }
        Request::Shutdown => {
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
        Request::ListAccounts => {
            write_frame(
                &mut write_half,
                &ResponseEnvelope::ok(envelope.id, Response::Accounts(Vec::new())),
            )
            .await?;
        }
        unimplemented => {
            let method = request_name(&unimplemented);
            let err = MailError::Internal(format!("method `{method}` is not implemented yet"));
            write_frame(&mut write_half, &ResponseEnvelope::err(envelope.id, err)).await?;
        }
    }

    Ok(())
}

async fn handle_watch(
    req_id: u64,
    account_filter: Option<AccountId>,
    mut reader: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut write_half: tokio::net::unix::OwnedWriteHalf,
    state: &ServerState,
) -> io::Result<()> {
    // 关键顺序：先订阅再回复 WatchStarted，防止竞态丢失订阅瞬间的事件。
    let mut rx = state.event_bus.subscribe();
    let ack = Response::WatchStarted {
        account: account_filter.clone(),
    };
    write_frame(&mut write_half, &ResponseEnvelope::ok(req_id, ack)).await?;

    let mut discard = [0_u8; 64];
    loop {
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
                // 尽量把退出前已入队的事件（如 DaemonShuttingDown）冲刷给订阅者后再关闭。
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

enum ReadLine {
    Eof,
    TooLarge { size: usize },
    Line(Vec<u8>),
}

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

async fn write_frame<T: serde::Serialize>(
    writer: &mut tokio::net::unix::OwnedWriteHalf,
    value: &T,
) -> io::Result<()> {
    let bytes = encode_line(value)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
    writer.write_all(&bytes).await?;
    writer.flush().await
}

fn codec_error_to_rpc_error(err: &CodecError) -> RpcError {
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
        Request::SaveDraft { .. } => "save_draft",
        Request::SendMessage { .. } => "send_message",
        Request::MoveMessage { .. } => "move_message",
    }
}
