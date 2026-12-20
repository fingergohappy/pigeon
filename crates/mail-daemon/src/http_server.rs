//! 纯 Tokio 实现的轻量 `HTTP` `JSON` `/rpc` + `SSE` `/events` 远程服务端（零额外依赖）。
//!
//! 复用 [`crate::server::dispatch_request`]，确保所有 `CLI` 命令在远程 `HTTP` 与本机 Unix Socket 下语义完全一致。

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;

use mail_core::{AccountId, MailError, SecretValue};
use mail_protocol::{
    Event, MAX_FRAME_BYTES, PROTOCOL_VERSION, Request, RequestEnvelope, Response, ResponseEnvelope,
    RpcError, encode_line,
};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast::error::RecvError;
use tokio_util::task::TaskTracker;
use tracing::{debug, warn};

use crate::server::{ServerState, codec_error_to_rpc_error, dispatch_request};

/// `HTTP` 请求头最大字节数（16 KiB，防止恶意慢速大头撑爆内存）。
const MAX_HEADER_BYTES: usize = 16 * 1024;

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
    token: Option<SecretValue>,
    tracker: TaskTracker,
) {
    let shared_token = Arc::new(token);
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
                        let conn_token = Arc::clone(&shared_token);
                        tracker.spawn(async move {
                            if let Err(err) = handle_http_connection(stream, conn_state, conn_token.as_ref().as_ref()).await {
                                debug!(error = %err, "http connection closed with error");
                            }
                        });
                    }
                    Err(err) => {
                        warn!(error = %err, "failed to accept http connection");
                    }
                }
            }
        }
    }
}

/// 已解析的最小 `HTTP/1.1` 请求。
struct HttpRequest {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

/// 请求解析失败对应的 `HTTP` 状态码。
enum ParseError {
    Eof,
    BadRequest(&'static str),
    PayloadTooLarge,
}

/// 处理单条 `HTTP/1.1` 连接并路由到 `/healthz`、`/rpc`、`/events`。
async fn handle_http_connection(
    stream: TcpStream,
    state: Arc<ServerState>,
    expected_token: Option<&SecretValue>,
) -> io::Result<()> {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    let req = match read_http_request(&mut reader).await? {
        Ok(r) => r,
        Err(ParseError::Eof) => return Ok(()),
        Err(ParseError::PayloadTooLarge) => {
            let err = RpcError {
                code: "FRAME_TOO_LARGE".to_owned(),
                message: format!("request body exceeds maximum {MAX_FRAME_BYTES} bytes"),
                exit_code: 2,
                retryable: false,
            };
            let body = serde_json::to_vec(&ResponseEnvelope::err(0, err))
                .unwrap_or_else(|_| b"{}".to_vec());
            return write_json_response(&mut write_half, "413 Payload Too Large", &body).await;
        }
        Err(ParseError::BadRequest(msg)) => {
            let err = RpcError {
                code: "BAD_REQUEST".to_owned(),
                message: msg.to_owned(),
                exit_code: 2,
                retryable: false,
            };
            let body = serde_json::to_vec(&ResponseEnvelope::err(0, err))
                .unwrap_or_else(|_| b"{}".to_vec());
            return write_json_response(&mut write_half, "400 Bad Request", &body).await;
        }
    };

    let (path, query) = req
        .target
        .split_once('?')
        .map_or((req.target.as_str(), ""), |(p, q)| (p, q));

    match (req.method.as_str(), path) {
        ("GET", "/healthz") => {
            let body = serde_json::to_vec(&json!({ "status": "ok", "pid": state.pid }))
                .unwrap_or_else(|_| b"{}".to_vec());
            write_json_response(&mut write_half, "200 OK", &body).await
        }
        ("POST", "/rpc") => {
            if !check_bearer_auth(&req.headers, expected_token) {
                return write_unauthorized(&mut write_half).await;
            }
            handle_rpc(&mut write_half, &req.body, &state).await
        }
        ("GET", "/events") => {
            if !check_bearer_auth(&req.headers, expected_token) {
                return write_unauthorized(&mut write_half).await;
            }
            let account = parse_query_account(query);
            handle_sse_events(&mut write_half, account, &state).await
        }
        _ => {
            let err = RpcError {
                code: "NOT_FOUND".to_owned(),
                message: format!("unknown endpoint: {} {path}", req.method),
                exit_code: 4,
                retryable: false,
            };
            let body = serde_json::to_vec(&ResponseEnvelope::err(0, err))
                .unwrap_or_else(|_| b"{}".to_vec());
            write_json_response(&mut write_half, "404 Not Found", &body).await
        }
    }
}

/// 处理 `POST /rpc`：兼容完整的 [`RequestEnvelope`] 与裸 [`Request`] `JSON`（方便 `curl` 调用）。
async fn handle_rpc(
    write_half: &mut tokio::net::tcp::OwnedWriteHalf,
    body: &[u8],
    state: &ServerState,
) -> io::Result<()> {
    let envelope = if let Ok(env) = serde_json::from_slice::<RequestEnvelope>(body) {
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
        return write_json_response(write_half, "400 Bad Request", &encoded).await;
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
        return write_json_response(write_half, "400 Bad Request", &encoded).await;
    }

    if matches!(envelope.request, Request::Shutdown) {
        let resp = ResponseEnvelope::ok(envelope.id, Response::ShutdownAck);
        let encoded = serde_json::to_vec(&resp).unwrap_or_else(|_| b"{}".to_vec());
        write_json_response(write_half, "200 OK", &encoded).await?;
        if !state.shutdown.is_cancelled() {
            state.event_bus.publish(Event::DaemonShuttingDown);
            state.shutdown.cancel();
        }
        return Ok(());
    }

    let reply = dispatch_request(envelope.id, envelope.request, state).await;
    let encoded = serde_json::to_vec(&reply).unwrap_or_else(|_| b"{}".to_vec());
    write_json_response(write_half, "200 OK", &encoded).await
}

/// 处理 `GET /events`：以标准 `SSE` (`text/event-stream`) 实时推送事件流。
async fn handle_sse_events(
    write_half: &mut tokio::net::tcp::OwnedWriteHalf,
    account_filter: Option<AccountId>,
    state: &ServerState,
) -> io::Result<()> {
    // 先订阅再写响应头，杜绝握手瞬间丢事件。
    let mut rx = state.event_bus.subscribe();
    let header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n: connected\n\n";
    write_half.write_all(header.as_bytes()).await?;
    write_half.flush().await?;

    loop {
        tokio::select! {
            () = state.shutdown.cancelled() => {
                // 排空关停前已发布进缓冲区的尾事件（如 `DaemonShuttingDown`）。
                while let Ok(ev) = rx.try_recv() {
                    if matches_filter(&ev, account_filter.as_ref()) {
                        let _ = write_sse_event(write_half, &ev).await;
                    }
                }
                break;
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
    // `encode_line` 自带单个 `\n`，再补一个 `\n` 构成标准 SSE 帧分隔。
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

fn parse_query_account(query: &str) -> Option<AccountId> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        if k == "account" && !v.is_empty() {
            AccountId::new(v).ok()
        } else {
            None
        }
    })
}

/// 常量时间比对 Bearer Token，避免通过响应耗时做时序探测。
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
    let a = presented.as_bytes();
    let b = expected_tok.expose().as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

async fn write_unauthorized(write_half: &mut tokio::net::tcp::OwnedWriteHalf) -> io::Result<()> {
    let err = RpcError {
        code: "UNAUTHORIZED".to_owned(),
        message: "missing or invalid Bearer API token".to_owned(),
        exit_code: 3,
        retryable: false,
    };
    let body =
        serde_json::to_vec(&ResponseEnvelope::err(0, err)).unwrap_or_else(|_| b"{}".to_vec());
    write_json_response(write_half, "401 Unauthorized", &body).await
}

async fn write_json_response(
    write_half: &mut tokio::net::tcp::OwnedWriteHalf,
    status: &str,
    body: &[u8],
) -> io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    write_half.write_all(head.as_bytes()).await?;
    write_half.write_all(body).await?;
    write_half.flush().await
}

/// 读取并解析最小 `HTTP/1.1` 请求（带请求头和请求体上限防护）。
async fn read_http_request<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
) -> io::Result<Result<HttpRequest, ParseError>> {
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

    if content_len > MAX_FRAME_BYTES {
        return Ok(Err(ParseError::PayloadTooLarge));
    }

    let mut body = buf[header_end..].to_vec();
    while body.len() < content_len {
        let remaining = content_len - body.len();
        let to_read = tmp.len().min(remaining);
        let n = reader.read(&mut tmp[..to_read]).await?;
        if n == 0 {
            return Ok(Err(ParseError::BadRequest("truncated HTTP body")));
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(content_len);

    Ok(Ok(HttpRequest {
        method: method.to_owned(),
        target: target.to_owned(),
        headers,
        body,
    }))
}
