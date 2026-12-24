//! 纯 Tokio 实现的轻量 `HTTP` `JSON` `/rpc` + `SSE` `/events` + Mihomo 风格外置 `external_ui` 服务端。
//!
//! 复用 [`crate::server::dispatch_request`]，确保所有 `CLI` 与 `WebUI` 命令和本机 Unix Socket 语义完全一致。

use std::fs;
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use mail_core::{AccountId, FolderPath, MailError, MessageUid, SecretValue};
use mail_protocol::{
    Event, MAX_FRAME_BYTES, PROTOCOL_VERSION, Request, RequestEnvelope, Response, ResponseEnvelope,
    RpcError, encode_line,
};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc;
use tokio_util::task::TaskTracker;
use tracing::{debug, warn};

use crate::server::{ServerState, codec_error_to_rpc_error, dispatch_request};
use crate::uploads::{MAX_UPLOAD_BYTES, is_valid_upload_id, sanitize_filename};

/// `HTTP` 请求头最大字节数（16 KiB，防止恶意慢速大头撑爆内存）。
const MAX_HEADER_BYTES: usize = 16 * 1024;
/// 单条 `HTTP` 请求头/JSON 读取超时（防止慢连接/半开连接永久占住 FD 和任务）。
const HTTP_READ_TIMEOUT: Duration = Duration::from_secs(15);
/// 单次附件上传流读取超时（大文件在较慢链路上放宽至 120 秒）。
const HTTP_UPLOAD_READ_TIMEOUT: Duration = Duration::from_secs(120);
/// 附件上传流式分块大小（64 KiB）。
const UPLOAD_CHUNK_BYTES: usize = 64 * 1024;
/// `SSE` 心跳保活间隔（主动探测已断开的远端 TCP 连接并及时释放 FD）。
const SSE_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(30);
/// `accept()` 失败时的退避时间（防止 `EMFILE` 等错误触发零延迟空转打满 CPU）。
const ACCEPT_ERROR_BACKOFF: Duration = Duration::from_millis(100);

/// `HTTP` 服务端运行时选项。
#[derive(Debug, Clone)]
pub(crate) struct HttpServerOptions {
    pub(crate) token: Option<SecretValue>,
    pub(crate) external_ui: Option<PathBuf>,
    pub(crate) cors_origins: Vec<String>,
}

/// 安全校验：绑定非回环地址（如 `0.0.0.0` 或 Tailscale IP）时强制要求配置 API Token。
pub(crate) fn validate_http_bind_security(
    addr: &SocketAddr,
    has_token: bool,
) -> Result<(), MailError> {
    if !addr.ip().is_loopback() && !has_token {
        return Err(MailError::InvalidInput {
            field: "server.api_token",
            reason: "non-loopback HTTP listener requires an API token (api_token_file / api_token_env / --api-token)".to_owned(),
        });
    }
    Ok(())
}

/// `HTTP` 监听循环：接收 TCP 连接并派发给独立异步任务，退出时立即停止接收新连接。
pub(crate) async fn http_accept_loop(
    listener: TcpListener,
    state: Arc<ServerState>,
    options: HttpServerOptions,
    tracker: TaskTracker,
) {
    let shared_opts = Arc::new(options);
    loop {
        tokio::select! {
            () = state.shutdown.cancelled() => {
                debug!("http accept loop stopping due to shutdown");
                break;
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _addr)) => {
                        let conn_state = Arc::clone(&state);
                        let conn_opts = Arc::clone(&shared_opts);
                        tracker.spawn(async move {
                            if let Err(err) = handle_http_connection(stream, conn_state, &conn_opts).await {
                                debug!(error = %err, "http connection closed with error");
                            }
                        });
                    }
                    Err(err) => {
                        warn!(error = %err, "failed to accept http connection");
                        tokio::time::sleep(ACCEPT_ERROR_BACKOFF).await;
                    }
                }
            }
        }
    }
}

struct HttpHead {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    content_len: usize,
    leftover: Vec<u8>,
}

enum ParseError {
    Eof,
    BadRequest(&'static str),
}

/// 处理单条 `HTTP/1.1` 连接并路由到 `CORS` 预检、`/healthz`、`/rpc`、`/events`、`/api/attachments*` 与 `/ui/*`。
#[allow(clippy::too_many_lines)]
async fn handle_http_connection(
    stream: TcpStream,
    state: Arc<ServerState>,
    opts: &HttpServerOptions,
) -> io::Result<()> {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    let Ok(res) = tokio::time::timeout(HTTP_READ_TIMEOUT, read_http_head(&mut reader)).await else {
        debug!("http request head read timed out");
        return Ok(());
    };
    let head = match res? {
        Ok(h) => h,
        Err(ParseError::Eof) => return Ok(()),
        Err(ParseError::BadRequest(msg)) => {
            let err = RpcError {
                code: "BAD_REQUEST".to_owned(),
                message: msg.to_owned(),
                exit_code: 2,
                retryable: false,
            };
            let body = serde_json::to_vec(&ResponseEnvelope::err(0, err))
                .unwrap_or_else(|_| b"{}".to_vec());
            return write_json_response(&mut write_half, "400 Bad Request", &body, Some("*")).await;
        }
    };

    let cors_origin = resolve_cors_origin(&head.headers, &opts.cors_origins).map(str::to_owned);
    let cors_ref = cors_origin.as_deref();
    if head.method == "OPTIONS" {
        return write_cors_preflight(&mut write_half, cors_ref).await;
    }

    let (path, query) = head
        .target
        .split_once('?')
        .map_or((head.target.as_str(), ""), |(p, q)| (p, q));

    match (head.method.as_str(), path) {
        ("GET", "/healthz") => {
            let body = serde_json::to_vec(&json!({ "status": "ok", "pid": state.pid }))
                .unwrap_or_else(|_| b"{}".to_vec());
            write_json_response(&mut write_half, "200 OK", &body, cors_ref).await
        }
        ("POST", "/rpc") => {
            if !check_bearer_auth(&head.headers, opts.token.as_ref()) {
                return write_unauthorized(&mut write_half, cors_ref).await;
            }
            if head.content_len > MAX_FRAME_BYTES {
                let err = RpcError {
                    code: "FRAME_TOO_LARGE".to_owned(),
                    message: format!("request body exceeds maximum {MAX_FRAME_BYTES} bytes"),
                    exit_code: 2,
                    retryable: false,
                };
                let body = serde_json::to_vec(&ResponseEnvelope::err(0, err))
                    .unwrap_or_else(|_| b"{}".to_vec());
                return write_json_response(
                    &mut write_half,
                    "413 Payload Too Large",
                    &body,
                    cors_ref,
                )
                .await;
            }
            let Ok(body_res) = tokio::time::timeout(
                HTTP_READ_TIMEOUT,
                read_http_body(&mut reader, head.leftover, head.content_len),
            )
            .await
            else {
                debug!("http rpc body read timed out");
                return Ok(());
            };
            let body = match body_res? {
                Ok(b) => b,
                Err(msg) => {
                    return write_bad_request(&mut write_half, msg, cors_ref).await;
                }
            };
            handle_rpc(&mut write_half, &body, &state, cors_ref).await
        }
        ("POST", "/api/attachments/upload") => {
            if !check_bearer_auth(&head.headers, opts.token.as_ref()) {
                return write_unauthorized(&mut write_half, cors_ref).await;
            }
            let query_owned = query.to_owned();
            handle_upload_attachment(
                &mut reader,
                &mut write_half,
                head,
                &query_owned,
                &state,
                cors_ref,
            )
            .await
        }
        ("DELETE", "/api/attachments/upload") => {
            if !check_bearer_auth(&head.headers, opts.token.as_ref()) {
                return write_unauthorized(&mut write_half, cors_ref).await;
            }
            handle_delete_upload(&mut write_half, query, &state, cors_ref).await
        }
        ("GET", "/api/attachments") => {
            if !check_bearer_auth(&head.headers, opts.token.as_ref()) {
                return write_unauthorized(&mut write_half, cors_ref).await;
            }
            handle_download_attachment(&mut write_half, query, &state, cors_ref).await
        }
        ("GET", "/events") => {
            if !check_sse_auth(&head.headers, query, opts.token.as_ref()) {
                return write_unauthorized(&mut write_half, cors_ref).await;
            }
            let account = parse_query_param(query, "account").and_then(|v| AccountId::new(v).ok());
            handle_sse_events(&mut reader, &mut write_half, account, &state, cors_ref).await
        }
        ("GET", "/" | "/ui") if opts.external_ui.is_some() => {
            let resp = "HTTP/1.1 302 Found\r\nLocation: /ui/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            write_half.write_all(resp.as_bytes()).await?;
            write_half.flush().await
        }
        ("GET", p) if p.starts_with("/ui/") && opts.external_ui.is_some() => {
            let root = opts.external_ui.as_deref().unwrap_or_else(|| Path::new(""));
            let rel = &p["/ui/".len()..];
            serve_static_ui(&mut write_half, root, rel).await
        }
        _ => {
            let err = RpcError {
                code: "NOT_FOUND".to_owned(),
                message: format!("unknown endpoint: {} {path}", head.method),
                exit_code: 4,
                retryable: false,
            };
            let body = serde_json::to_vec(&ResponseEnvelope::err(0, err))
                .unwrap_or_else(|_| b"{}".to_vec());
            write_json_response(&mut write_half, "404 Not Found", &body, cors_ref).await
        }
    }
}

/// 托管外置 `WebUI` 静态资源，严格防止路径穿越并支持 SPA fallback。
async fn serve_static_ui(
    write_half: &mut tokio::net::tcp::OwnedWriteHalf,
    root: &Path,
    rel: &str,
) -> io::Result<()> {
    if rel.contains('\0') {
        return write_plain_status(write_half, "400 Bad Request", "invalid path").await;
    }
    let decoded = percent_decode(rel);
    if decoded.contains('\0') || decoded.starts_with('/') {
        return write_plain_status(write_half, "400 Bad Request", "invalid path").await;
    }
    for comp in Path::new(&decoded).components() {
        if matches!(
            comp,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            return write_plain_status(write_half, "403 Forbidden", "forbidden path").await;
        }
    }

    let Ok(canon_root) = fs::canonicalize(root) else {
        return write_plain_status(
            write_half,
            "404 Not Found",
            "external_ui directory not found",
        )
        .await;
    };

    let candidate = if decoded.is_empty() {
        canon_root.join("index.html")
    } else {
        let target = canon_root.join(&decoded);
        match fs::canonicalize(&target) {
            Ok(c) if c.starts_with(&canon_root) && c.is_file() => c,
            Ok(c) if !c.starts_with(&canon_root) => {
                return write_plain_status(write_half, "403 Forbidden", "forbidden path").await;
            }
            // 无后缀路径回退到 SPA `index.html`。
            _ => canon_root.join("index.html"),
        }
    };

    let Ok(bytes) = fs::read(&candidate) else {
        return write_plain_status(write_half, "404 Not Found", "UI asset not found").await;
    };

    let mime = guess_mime_type(&candidate);
    let cache = if decoded.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nCache-Control: {cache}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        bytes.len()
    );
    write_half.write_all(head.as_bytes()).await?;
    write_half.write_all(&bytes).await?;
    write_half.flush().await
}

fn guess_mime_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    }
}

/// 处理 `POST /rpc`：兼容完整的 [`RequestEnvelope`] 与裸 [`Request`] `JSON`（方便 `curl` 调用）。
async fn handle_rpc(
    write_half: &mut tokio::net::tcp::OwnedWriteHalf,
    body: &[u8],
    state: &ServerState,
    cors_origin: Option<&str>,
) -> io::Result<()> {
    let mut envelope = if let Ok(env) = serde_json::from_slice::<RequestEnvelope>(body) {
        env
    } else if let Ok(req) = serde_json::from_slice::<Request>(body) {
        RequestEnvelope::new(1, req)
    } else {
        let codec_err = serde_json::from_slice::<RequestEnvelope>(body)
            .err()
            .map_or_else(
                || mail_protocol::CodecError::EmptyFrame,
                mail_protocol::CodecError::InvalidJson,
            );
        let resp = ResponseEnvelope::err(0, codec_error_to_rpc_error(&codec_err));
        let encoded = serde_json::to_vec(&resp).unwrap_or_else(|_| b"{}".to_vec());
        return write_json_response(write_half, "400 Bad Request", &encoded, cors_origin).await;
    };

    if envelope.protocol_version != PROTOCOL_VERSION {
        let err = MailError::InvalidInput {
            field: "protocol_version",
            reason: format!(
                "unsupported protocol version {} (expected {PROTOCOL_VERSION})",
                envelope.protocol_version
            ),
        };
        let encoded = serde_json::to_vec(&ResponseEnvelope::err(envelope.id, err))
            .unwrap_or_else(|_| b"{}".to_vec());
        return write_json_response(write_half, "400 Bad Request", &encoded, cors_origin).await;
    }

    // HTTP 安全护栏：禁止远程客户端指定服务器本机任意路径读写文件。
    match &mut envelope.request {
        Request::SaveAttachment { .. } => {
            return write_bad_request(
                write_half,
                "use GET /api/attachments over HTTP",
                cors_origin,
            )
            .await;
        }
        Request::SendMessage { message, .. } | Request::SaveDraft { message, .. } => {
            for att in &mut message.attachments {
                if att.upload_id.is_none() {
                    return write_bad_request(
                        write_half,
                        "attachments over HTTP must be uploaded via POST /api/attachments/upload first",
                        cors_origin,
                    )
                    .await;
                }
                att.path = PathBuf::new();
            }
        }
        _ => {}
    }

    if matches!(envelope.request, Request::Shutdown) {
        let resp = ResponseEnvelope::ok(envelope.id, Response::ShutdownAck);
        let encoded = serde_json::to_vec(&resp).unwrap_or_else(|_| b"{}".to_vec());
        write_json_response(write_half, "200 OK", &encoded, cors_origin).await?;
        if !state.shutdown.is_cancelled() {
            state.event_bus.publish(Event::DaemonShuttingDown);
            state.shutdown.cancel();
        }
        return Ok(());
    }

    let reply = dispatch_request(envelope.id, envelope.request, state).await;
    let encoded = serde_json::to_vec(&reply).unwrap_or_else(|_| b"{}".to_vec());
    write_json_response(write_half, "200 OK", &encoded, cors_origin).await
}

/// 处理 `POST /api/attachments/upload`：流式落盘到临时目录（限制 25 MiB），返回 `upload_id`。
#[allow(clippy::too_many_arguments)]
async fn handle_upload_attachment(
    reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
    write_half: &mut tokio::net::tcp::OwnedWriteHalf,
    head: HttpHead,
    query: &str,
    state: &ServerState,
    cors_origin: Option<&str>,
) -> io::Result<()> {
    if head.content_len == 0 {
        return write_bad_request(write_half, "empty upload body", cors_origin).await;
    }
    if head.content_len > MAX_UPLOAD_BYTES {
        let err = RpcError {
            code: "PAYLOAD_TOO_LARGE".to_owned(),
            message: format!("attachment exceeds maximum {MAX_UPLOAD_BYTES} bytes"),
            exit_code: 2,
            retryable: false,
        };
        let body =
            serde_json::to_vec(&ResponseEnvelope::err(0, err)).unwrap_or_else(|_| b"{}".to_vec());
        return write_json_response(write_half, "413 Payload Too Large", &body, cors_origin).await;
    }

    let raw_filename = parse_query_param(query, "filename")
        .or_else(|| header_value(&head.headers, "x-filename").map(percent_decode))
        .unwrap_or_else(|| "attachment".to_owned());
    let filename = sanitize_filename(&raw_filename);
    let content_type = header_value(&head.headers, "content-type")
        .map(|s| s.split(';').next().unwrap_or(s).trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "application/octet-stream".to_owned());

    let (upload_id, temp_path, file) = match state.uploads.create_upload() {
        Ok(created) => created,
        Err(err) => {
            let body = serde_json::to_vec(&ResponseEnvelope::err(0, err))
                .unwrap_or_else(|_| b"{}".to_vec());
            return write_json_response(
                write_half,
                "500 Internal Server Error",
                &body,
                cors_origin,
            )
            .await;
        }
    };

    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(4);
    let writer_task = tokio::task::spawn_blocking(move || -> io::Result<()> {
        let mut f = file;
        while let Some(chunk) = rx.blocking_recv() {
            f.write_all(&chunk)?;
        }
        f.flush()?;
        Ok(())
    });

    let stream_res = tokio::time::timeout(HTTP_UPLOAD_READ_TIMEOUT, async {
        let mut remaining = head.content_len;
        if !head.leftover.is_empty() && remaining > 0 {
            let take = remaining.min(head.leftover.len());
            let chunk = head.leftover[..take].to_vec();
            remaining -= take;
            tx.send(chunk)
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "upload writer stopped"))?;
        }
        let mut buf = vec![0u8; UPLOAD_CHUNK_BYTES];
        while remaining > 0 {
            let to_read = buf.len().min(remaining);
            let n = reader.read(&mut buf[..to_read]).await?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "truncated upload body",
                ));
            }
            remaining -= n;
            tx.send(buf[..n].to_vec())
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "upload writer stopped"))?;
        }
        Ok::<(), io::Error>(())
    })
    .await;
    drop(tx);

    let write_res = writer_task
        .await
        .unwrap_or_else(|err| Err(io::Error::other(format!("upload writer panicked: {err}"))));

    if let (Ok(Ok(())), Ok(())) = (stream_res, write_res) {
        let body = serde_json::to_vec(&json!({
            "upload_id": upload_id,
            "filename": filename,
            "content_type": content_type,
            "size_bytes": head.content_len,
        }))
        .unwrap_or_else(|_| b"{}".to_vec());
        write_json_response(write_half, "200 OK", &body, cors_origin).await
    } else {
        let _ = fs::remove_file(&temp_path);
        write_bad_request(
            write_half,
            "failed to stream attachment upload",
            cors_origin,
        )
        .await
    }
}

/// 处理 `DELETE /api/attachments/upload?upload_id=...`：主动清理未发送的临时上传文件。
async fn handle_delete_upload(
    write_half: &mut tokio::net::tcp::OwnedWriteHalf,
    query: &str,
    state: &ServerState,
    cors_origin: Option<&str>,
) -> io::Result<()> {
    let Some(upload_id) = parse_query_param(query, "upload_id") else {
        return write_bad_request(write_half, "missing upload_id query parameter", cors_origin)
            .await;
    };
    if !is_valid_upload_id(&upload_id) {
        return write_bad_request(write_half, "invalid upload_id format", cors_origin).await;
    }
    let deleted = state.uploads.delete(&upload_id);
    let body =
        serde_json::to_vec(&json!({ "deleted": deleted })).unwrap_or_else(|_| b"{}".to_vec());
    write_json_response(write_half, "200 OK", &body, cors_origin).await
}

/// 处理 `GET /api/attachments`：按需懒加载附件字节流并安全回传（不写本地 SQLite）。
async fn handle_download_attachment(
    write_half: &mut tokio::net::tcp::OwnedWriteHalf,
    query: &str,
    state: &ServerState,
    cors_origin: Option<&str>,
) -> io::Result<()> {
    let Some(account_raw) = parse_query_param(query, "account") else {
        return write_bad_request(write_half, "missing account parameter", cors_origin).await;
    };
    let Ok(account) = AccountId::new(account_raw) else {
        return write_bad_request(write_half, "invalid account parameter", cors_origin).await;
    };
    let Some(folder_raw) = parse_query_param(query, "folder") else {
        return write_bad_request(write_half, "missing folder parameter", cors_origin).await;
    };
    let Ok(folder) = FolderPath::new(folder_raw) else {
        return write_bad_request(write_half, "invalid folder parameter", cors_origin).await;
    };
    let Some(uid_raw) = parse_query_param(query, "uid") else {
        return write_bad_request(write_half, "missing uid parameter", cors_origin).await;
    };
    let Ok(uid_num) = uid_raw.parse::<u32>() else {
        return write_bad_request(write_half, "invalid uid parameter", cors_origin).await;
    };
    let Ok(uid) = MessageUid::new(uid_num) else {
        return write_bad_request(write_half, "uid must be non-zero", cors_origin).await;
    };
    let Some(part_id) = parse_query_param(query, "part_id") else {
        return write_bad_request(write_half, "missing part_id parameter", cors_origin).await;
    };
    let inline_req = parse_query_param(query, "inline")
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));

    let Some(actor) = state.actors.get(&account) else {
        let err = MailError::AccountNotFound(account);
        let body =
            serde_json::to_vec(&ResponseEnvelope::err(0, err)).unwrap_or_else(|_| b"{}".to_vec());
        return write_json_response(write_half, "404 Not Found", &body, cors_origin).await;
    };

    let data = match actor.fetch_attachment(folder, uid, part_id).await {
        Ok(d) => d,
        Err(err) => {
            let status = match err {
                MailError::AccountNotFound(_)
                | MailError::FolderNotFound(_)
                | MailError::MessageNotFound { .. } => "404 Not Found",
                MailError::InvalidInput { .. } => "400 Bad Request",
                MailError::ConnectionFailed { .. } | MailError::ProtocolError { .. } => {
                    "502 Bad Gateway"
                }
                _ => "500 Internal Server Error",
            };
            let body = serde_json::to_vec(&ResponseEnvelope::err(0, err))
                .unwrap_or_else(|_| b"{}".to_vec());
            return write_json_response(write_half, status, &body, cors_origin).await;
        }
    };

    let mime_base = data
        .meta
        .content_type
        .split(';')
        .next()
        .unwrap_or("application/octet-stream")
        .trim()
        .to_ascii_lowercase();
    let safe_inline = inline_req
        && matches!(
            mime_base.as_str(),
            "image/png"
                | "image/jpeg"
                | "image/gif"
                | "image/webp"
                | "application/pdf"
                | "text/plain"
        );
    let disposition_kind = if safe_inline { "inline" } else { "attachment" };
    let clean_name = sanitize_filename(&data.meta.filename);
    let ascii_name = ascii_fallback_filename(&clean_name);
    let encoded_name = rfc5987_encode(&clean_name);
    let content_type = if mime_base.is_empty() || mime_base.contains(['\r', '\n']) {
        "application/octet-stream".to_owned()
    } else {
        mime_base
    };
    let cors_header = cors_origin.map_or_else(String::new, |o| {
        format!(
            "Access-Control-Allow-Origin: {o}\r\nAccess-Control-Expose-Headers: Content-Disposition\r\n"
        )
    });
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Disposition: {disposition_kind}; filename=\"{ascii_name}\"; filename*=UTF-8''{encoded_name}\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\n{cors_header}Content-Length: {}\r\nConnection: close\r\n\r\n",
        data.bytes.len()
    );
    write_half.write_all(head.as_bytes()).await?;
    write_half.write_all(&data.bytes).await?;
    write_half.flush().await
}

/// 处理 `GET /events`：以标准 `SSE` (`text/event-stream`) 实时推送事件流。
///
/// 同时监听 `reader` EOF 与周期性 `: keepalive\n\n` 心跳，确保客户端断开后秒级释放 TCP FD 与协程。
async fn handle_sse_events(
    reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
    write_half: &mut tokio::net::tcp::OwnedWriteHalf,
    account_filter: Option<AccountId>,
    state: &ServerState,
    cors_origin: Option<&str>,
) -> io::Result<()> {
    let mut rx = state.event_bus.subscribe();
    let cors_header = cors_origin.map_or_else(String::new, |o| {
        format!("Access-Control-Allow-Origin: {o}\r\n")
    });
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n{cors_header}\r\n: connected\n\n"
    );
    write_half.write_all(header.as_bytes()).await?;
    write_half.flush().await?;

    let mut discard = [0u8; 64];
    let mut keepalive = tokio::time::interval(SSE_KEEPALIVE_INTERVAL);
    keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // 消费 t=0 的立即 tick，避免刚发完 `: connected` 又立刻多发一次心跳。
    let _ = keepalive.tick().await;

    loop {
        tokio::select! {
            () = state.shutdown.cancelled() => {
                while let Ok(ev) = rx.try_recv() {
                    if matches_filter(&ev, account_filter.as_ref()) {
                        let _ = write_sse_event(write_half, &ev).await;
                    }
                }
                break;
            }
            read_res = reader.read(&mut discard) => {
                match read_res {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
            _ = keepalive.tick() => {
                if write_half.write_all(b": keepalive\n\n").await.is_err()
                    || write_half.flush().await.is_err()
                {
                    break;
                }
            }
            recv_res = rx.recv() => {
                match recv_res {
                    Ok(ev) => {
                        if matches_filter(&ev, account_filter.as_ref()) {
                            let is_shutdown = matches!(ev.event, Event::DaemonShuttingDown);
                            if write_sse_event(write_half, &ev).await.is_err() {
                                break;
                            }
                            if is_shutdown {
                                break;
                            }
                        }
                    }
                    Err(RecvError::Lagged(skipped)) => {
                        warn!(skipped, "sse subscriber lagged behind event bus");
                    }
                    Err(RecvError::Closed) => break,
                }
            }
        }
    }

    Ok(())
}

async fn write_sse_event(
    write_half: &mut tokio::net::tcp::OwnedWriteHalf,
    event: &mail_protocol::EventEnvelope,
) -> io::Result<()> {
    let mut line = encode_line(event)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
    line.push(b'\n');
    write_half.write_all(b"data: ").await?;
    write_half.write_all(&line).await?;
    write_half.flush().await
}

fn matches_filter(ev: &mail_protocol::EventEnvelope, filter: Option<&AccountId>) -> bool {
    match filter {
        None => true,
        Some(target) => match &ev.event {
            Event::DaemonReady { .. } | Event::DaemonShuttingDown => true,
            Event::AccountStateChanged { account, .. }
            | Event::NewMail { account, .. }
            | Event::SyncCompleted { account, .. }
            | Event::OutboxUpdated { account, .. } => account == target,
        },
    }
}

fn resolve_cors_origin<'a>(headers: &'a [(String, String)], allowed: &[String]) -> Option<&'a str> {
    if allowed.is_empty() || allowed.iter().any(|o| o.trim() == "*") {
        return Some("*");
    }
    let req_origin = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("origin"))
        .map(|(_, v)| v.as_str())?;
    allowed
        .iter()
        .any(|o| o.trim().eq_ignore_ascii_case(req_origin))
        .then_some(req_origin)
}

async fn write_cors_preflight(
    write_half: &mut tokio::net::tcp::OwnedWriteHalf,
    cors_origin: Option<&str>,
) -> io::Result<()> {
    let origin_header = cors_origin.map_or_else(String::new, |o| {
        format!("Access-Control-Allow-Origin: {o}\r\n")
    });
    let resp = format!(
        "HTTP/1.1 204 No Content\r\n{origin_header}Access-Control-Allow-Methods: GET, POST, DELETE, OPTIONS\r\nAccess-Control-Allow-Headers: Authorization, Content-Type, X-Filename\r\nAccess-Control-Max-Age: 86400\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    write_half.write_all(resp.as_bytes()).await?;
    write_half.flush().await
}

fn parse_query_param(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        if k == name && !v.is_empty() {
            Some(percent_decode(v))
        } else {
            None
        }
    })
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn check_bearer_auth(headers: &[(String, String)], expected: Option<&SecretValue>) -> bool {
    let Some(expected_tok) = expected else {
        return true;
    };
    let Some((_, val)) = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
    else {
        return false;
    };
    let Some(presented) = val
        .strip_prefix("Bearer ")
        .or_else(|| val.strip_prefix("bearer "))
    else {
        return false;
    };
    constant_time_eq(presented.as_bytes(), expected_tok.expose().as_bytes())
}

/// `SSE` 鉴权：同时兼容 `Authorization: Bearer` 与浏览器 `EventSource` 使用的 `?token=` 参数。
fn check_sse_auth(
    headers: &[(String, String)],
    query: &str,
    expected: Option<&SecretValue>,
) -> bool {
    let Some(expected_tok) = expected else {
        return true;
    };
    if check_bearer_auth(headers, Some(expected_tok)) {
        return true;
    }
    parse_query_param(query, "token")
        .is_some_and(|tok| constant_time_eq(tok.as_bytes(), expected_tok.expose().as_bytes()))
}

fn header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn ascii_fallback_filename(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii() && !c.is_ascii_control() && c != '"' && c != '\\' && c != ';' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('_');
    if trimmed.is_empty() {
        "attachment".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn rfc5987_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        let is_attr_char = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'!' | b'#' | b'$' | b'&' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'
            );
        if is_attr_char {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

async fn write_bad_request(
    write_half: &mut tokio::net::tcp::OwnedWriteHalf,
    msg: &str,
    cors_origin: Option<&str>,
) -> io::Result<()> {
    let err = RpcError {
        code: "BAD_REQUEST".to_owned(),
        message: msg.to_owned(),
        exit_code: 2,
        retryable: false,
    };
    let body =
        serde_json::to_vec(&ResponseEnvelope::err(0, err)).unwrap_or_else(|_| b"{}".to_vec());
    write_json_response(write_half, "400 Bad Request", &body, cors_origin).await
}

async fn write_unauthorized(
    write_half: &mut tokio::net::tcp::OwnedWriteHalf,
    cors_origin: Option<&str>,
) -> io::Result<()> {
    let err = RpcError {
        code: "UNAUTHORIZED".to_owned(),
        message: "missing or invalid Bearer API token".to_owned(),
        exit_code: 3,
        retryable: false,
    };
    let body =
        serde_json::to_vec(&ResponseEnvelope::err(0, err)).unwrap_or_else(|_| b"{}".to_vec());
    write_json_response(write_half, "401 Unauthorized", &body, cors_origin).await
}

async fn write_plain_status(
    write_half: &mut tokio::net::tcp::OwnedWriteHalf,
    status: &str,
    msg: &str,
) -> io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{msg}",
        msg.len()
    );
    write_half.write_all(head.as_bytes()).await?;
    write_half.flush().await
}

async fn write_json_response(
    write_half: &mut tokio::net::tcp::OwnedWriteHalf,
    status: &str,
    body: &[u8],
    cors_origin: Option<&str>,
) -> io::Result<()> {
    let cors_header = cors_origin.map_or_else(String::new, |o| {
        format!("Access-Control-Allow-Origin: {o}\r\n")
    });
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{cors_header}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    write_half.write_all(head.as_bytes()).await?;
    write_half.write_all(body).await?;
    write_half.flush().await
}

/// 第一阶段：仅读取并解析 `HTTP/1.1` 请求头（带请求头大小上限），返回尚未消费的剩余字节。
async fn read_http_head<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
) -> io::Result<Result<HttpHead, ParseError>> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() >= MAX_HEADER_BYTES {
            return Ok(Err(ParseError::BadRequest("HTTP headers too large")));
        }
        let n = reader.read(&mut tmp).await?;
        if n == 0 {
            return Ok(Err(ParseError::Eof));
        }
        buf.extend_from_slice(&tmp[..n]);
    };

    let head = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = head.lines();
    let Some(req_line) = lines.next() else {
        return Ok(Err(ParseError::BadRequest("empty HTTP request")));
    };
    let mut parts = req_line.split_whitespace();
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        return Ok(Err(ParseError::BadRequest("invalid HTTP request line")));
    };

    let mut headers = Vec::new();
    let mut content_len = 0usize;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_owned();
            let val = v.trim().to_owned();
            if key.eq_ignore_ascii_case("content-length") {
                content_len = match val.parse::<usize>() {
                    Ok(len) => len,
                    Err(_) => return Ok(Err(ParseError::BadRequest("invalid Content-Length"))),
                };
            }
            headers.push((key, val));
        }
    }

    Ok(Ok(HttpHead {
        method: method.to_owned(),
        target: target.to_owned(),
        headers,
        content_len,
        leftover: buf[header_end..].to_vec(),
    }))
}

/// 第二阶段：读取指定长度的 `HTTP` 请求体（用于 `/rpc` 等有界小载荷端点）。
async fn read_http_body<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    mut body: Vec<u8>,
    content_len: usize,
) -> io::Result<Result<Vec<u8>, &'static str>> {
    let mut tmp = [0u8; 4096];
    while body.len() < content_len {
        let remaining = content_len - body.len();
        let to_read = tmp.len().min(remaining);
        let n = reader.read(&mut tmp[..to_read]).await?;
        if n == 0 {
            return Ok(Err("truncated HTTP body"));
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(content_len);
    Ok(Ok(body))
}
