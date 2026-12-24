//! 通过本机 Unix Domain Socket 或远程 `HTTP` `JSON` + `SSE` 连接 Daemon 的极薄异步客户端。

use std::fs;
use std::path::{Path, PathBuf};

use mail_core::{AccountId, AttachmentInput, FolderPath, MailError, MessageUid, SecretValue};
use mail_protocol::{
    Event, EventEnvelope, Request, RequestEnvelope, Response, ResponseEnvelope, ResponseResult,
    decode_line,
};
#[cfg(unix)]
use mail_protocol::{MAX_FRAME_BYTES, encode_line};
#[cfg(unix)]
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
#[cfg(unix)]
use tokio::net::UnixStream;

use crate::config::ClientTarget;
use crate::error::CliError;

/// `HTTP` 临时附件上传响应体。
#[derive(serde::Deserialize)]
struct UploadResp {
    upload_id: String,
    filename: String,
    content_type: String,
}

/// 内部传输层枚举：本机 Unix Socket 或远程 `HTTP` + `SSE`。
#[derive(Debug, Clone)]
enum ClientTransport {
    Unix(PathBuf),
    Http {
        base_url: String,
        token: Option<SecretValue>,
        http: reqwest::Client,
    },
}

/// `mail-daemon` 统一客户端（透明支持本机 Socket 与远程 `HTTP`）。
#[derive(Debug, Clone)]
pub struct DaemonClient {
    transport: ClientTransport,
}

impl DaemonClient {
    /// 构造指向本机 Unix Domain Socket 的客户端。
    #[must_use]
    pub fn new(socket_path: PathBuf) -> Self {
        Self {
            transport: ClientTransport::Unix(socket_path),
        }
    }

    /// 构造指向远程 `HTTP` Daemon 的客户端。
    pub fn new_http(base_url: &str, token: Option<SecretValue>) -> Result<Self, CliError> {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = reqwest::Client::builder().build().map_err(|err| {
            CliError::Local(MailError::Internal(format!(
                "failed to build CLI HTTP client: {err}"
            )))
        })?;
        Ok(Self {
            transport: ClientTransport::Http {
                base_url: base_url.trim_end_matches('/').to_owned(),
                token,
                http,
            },
        })
    }

    /// 根据解析后的 [`ClientTarget`] 构造客户端。
    pub fn from_target(target: ClientTarget) -> Result<Self, CliError> {
        match target {
            ClientTarget::Unix(socket_path) => Ok(Self::new(socket_path)),
            ClientTarget::Http { base_url, token } => Self::new_http(&base_url, token),
        }
    }

    /// 返回当前客户端是否使用远程 `HTTP` 传输模式。
    #[must_use]
    pub fn is_http(&self) -> bool {
        matches!(self.transport, ClientTransport::Http { .. })
    }

    /// 发送单次请求并等待对应响应。
    pub async fn request(&self, req: Request) -> Result<Response, CliError> {
        match &self.transport {
            ClientTransport::Unix(socket_path) => unix_request(socket_path, req).await,
            ClientTransport::Http {
                base_url,
                token,
                http,
            } => http_request(http, base_url, token.as_ref(), req).await,
        }
    }

    /// 按需懒加载远端邮件附件并保存到本机路径（`Unix` 模式走 `SaveAttachment` RPC，`HTTP` 模式走 `GET /api/attachments`）。
    pub async fn download_attachment(
        &self,
        account: &AccountId,
        folder: &FolderPath,
        uid: MessageUid,
        part_id: &str,
        dest_path: &Path,
    ) -> Result<Response, CliError> {
        match &self.transport {
            ClientTransport::Unix(_) => {
                self.request(Request::SaveAttachment {
                    account: account.clone(),
                    folder: folder.clone(),
                    uid,
                    part_id: part_id.to_owned(),
                    dest_path: dest_path.to_path_buf(),
                })
                .await
            }
            ClientTransport::Http {
                base_url,
                token,
                http,
            } => {
                let url = format!("{base_url}/api/attachments");
                let mut builder = http.get(&url).query(&[
                    ("account", account.as_str()),
                    ("folder", folder.as_str()),
                    ("uid", &uid.get().to_string()),
                    ("part_id", part_id),
                ]);
                if let Some(tok) = token {
                    builder = builder.bearer_auth(tok.expose());
                }
                let resp = builder.send().await.map_err(|err| {
                    CliError::Local(MailError::DaemonUnavailable {
                        socket_path: url.clone(),
                        reason: err.to_string(),
                    })
                })?;
                if !resp.status().is_success() {
                    let status = resp.status();
                    let bytes = resp.bytes().await.unwrap_or_default();
                    if let Ok(env) = serde_json::from_slice::<ResponseEnvelope>(&bytes)
                        && let ResponseResult::Err { error } = env.result
                    {
                        return Err(CliError::Rpc(error));
                    }
                    return Err(CliError::Local(MailError::ProtocolError {
                        protocol: "pigeon-http",
                        reason: format!("GET /api/attachments returned HTTP {status}"),
                    }));
                }
                let content_type = resp
                    .headers()
                    .get(reqwest::header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("application/octet-stream")
                    .to_owned();
                let filename = resp
                    .headers()
                    .get(reqwest::header::CONTENT_DISPOSITION)
                    .and_then(|v| v.to_str().ok())
                    .and_then(parse_content_disposition_filename)
                    .unwrap_or_else(|| "attachment".to_owned());
                let bytes = resp.bytes().await.map_err(|err| {
                    CliError::Local(MailError::ConnectionFailed {
                        reason: format!("failed to read attachment body: {err}"),
                    })
                })?;
                let safe_name = sanitize_cli_filename(&filename);
                let final_path = if dest_path.is_dir() {
                    dest_path.join(&safe_name)
                } else {
                    dest_path.to_path_buf()
                };
                if let Some(parent) = final_path.parent().filter(|p| !p.as_os_str().is_empty()) {
                    fs::create_dir_all(parent).map_err(|err| {
                        CliError::Local(MailError::Internal(format!(
                            "failed to create destination directory `{}`: {err}",
                            parent.display()
                        )))
                    })?;
                }
                fs::write(&final_path, &bytes).map_err(|err| {
                    CliError::Local(MailError::Internal(format!(
                        "failed to write attachment `{}`: {err}",
                        final_path.display()
                    )))
                })?;
                Ok(Response::AttachmentSaved {
                    path: final_path,
                    filename: safe_name,
                    content_type,
                    size_bytes: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                })
            }
        }
    }

    /// 上传本机附件文件到远程 `HTTP` Daemon 临时存储（`Unix` 模式直接返回本地路径引用，不复制）。
    pub async fn upload_attachment(&self, path: &Path) -> Result<AttachmentInput, CliError> {
        const MAX_UPLOAD_BYTES: u64 = 25 * 1024 * 1024;
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("attachment")
            .to_owned();
        match &self.transport {
            ClientTransport::Unix(_) => Ok(AttachmentInput {
                path: path.to_path_buf(),
                upload_id: None,
                filename: None,
                content_type: None,
            }),
            ClientTransport::Http {
                base_url,
                token,
                http,
            } => {
                let meta = fs::metadata(path).map_err(|err| {
                    CliError::Local(MailError::InvalidInput {
                        field: "attachment",
                        reason: format!("failed to stat `{}`: {err}", path.display()),
                    })
                })?;
                if meta.len() > MAX_UPLOAD_BYTES {
                    return Err(CliError::Local(MailError::InvalidInput {
                        field: "attachment",
                        reason: format!(
                            "attachment `{}` exceeds maximum {MAX_UPLOAD_BYTES} bytes",
                            path.display()
                        ),
                    }));
                }
                let bytes = fs::read(path).map_err(|err| {
                    CliError::Local(MailError::InvalidInput {
                        field: "attachment",
                        reason: format!("failed to read `{}`: {err}", path.display()),
                    })
                })?;
                let url = format!("{base_url}/api/attachments/upload");
                let mut builder = http
                    .post(&url)
                    .query(&[("filename", filename.as_str())])
                    .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
                    .body(bytes);
                if let Some(tok) = token {
                    builder = builder.bearer_auth(tok.expose());
                }
                let resp = builder.send().await.map_err(|err| {
                    CliError::Local(MailError::DaemonUnavailable {
                        socket_path: url.clone(),
                        reason: err.to_string(),
                    })
                })?;
                if !resp.status().is_success() {
                    let status = resp.status();
                    let body = resp.bytes().await.unwrap_or_default();
                    if let Ok(env) = serde_json::from_slice::<ResponseEnvelope>(&body)
                        && let ResponseResult::Err { error } = env.result
                    {
                        return Err(CliError::Rpc(error));
                    }
                    return Err(CliError::Local(MailError::ProtocolError {
                        protocol: "pigeon-http",
                        reason: format!("POST /api/attachments/upload returned HTTP {status}"),
                    }));
                }
                let parsed: UploadResp = resp.json().await.map_err(|err| {
                    CliError::Local(MailError::ProtocolError {
                        protocol: "pigeon-http",
                        reason: format!("invalid upload response JSON: {err}"),
                    })
                })?;
                Ok(AttachmentInput {
                    path: PathBuf::new(),
                    upload_id: Some(parsed.upload_id),
                    filename: Some(parsed.filename),
                    content_type: Some(parsed.content_type),
                })
            }
        }
    }

    /// 订阅实时事件流，逐条交给 `on_event` 回调处理。
    ///
    /// 收到 `Ctrl+C`、`Event::DaemonShuttingDown` 或服务端 EOF 时优雅返回 `Ok(())`。
    pub async fn watch<F>(&self, account: Option<AccountId>, on_event: F) -> Result<(), CliError>
    where
        F: FnMut(&EventEnvelope) -> Result<(), CliError>,
    {
        match &self.transport {
            ClientTransport::Unix(socket_path) => unix_watch(socket_path, account, on_event).await,
            ClientTransport::Http {
                base_url,
                token,
                http,
            } => http_watch(http, base_url, token.as_ref(), account, on_event).await,
        }
    }
}

#[cfg(unix)]
async fn unix_request(socket_path: &PathBuf, req: Request) -> Result<Response, CliError> {
    let mut stream = unix_connect(socket_path).await?;
    let payload = encode_line(&RequestEnvelope::new(1, req))?;
    stream.write_all(&payload).await?;
    stream.flush().await?;

    let mut reader = BufReader::new(stream);
    let line = read_bounded_line(&mut reader).await?.ok_or_else(|| {
        CliError::Local(MailError::DaemonUnavailable {
            socket_path: socket_path.display().to_string(),
            reason: "connection closed before response".to_owned(),
        })
    })?;

    let envelope: ResponseEnvelope = decode_line(&line)?;
    match envelope.result {
        ResponseResult::Ok { data } => Ok(data),
        ResponseResult::Err { error } => Err(CliError::Rpc(error)),
    }
}

#[cfg(not(unix))]
#[allow(clippy::unused_async)]
async fn unix_request(_socket_path: &PathBuf, _req: Request) -> Result<Response, CliError> {
    Err(CliError::Local(MailError::InvalidInput {
        field: "socket",
        reason: "Unix Domain Socket is not supported on this platform; use HTTP mode (default http://127.0.0.1:7878 or --url)".to_owned(),
    }))
}

async fn http_request(
    http: &reqwest::Client,
    base_url: &str,
    token: Option<&SecretValue>,
    req: Request,
) -> Result<Response, CliError> {
    let url = format!("{base_url}/rpc");
    let mut builder = http.post(&url).json(&RequestEnvelope::new(1, req));
    if let Some(tok) = token {
        builder = builder.bearer_auth(tok.expose());
    }
    let resp = builder.send().await.map_err(|err| {
        CliError::Local(MailError::DaemonUnavailable {
            socket_path: url.clone(),
            reason: err.to_string(),
        })
    })?;
    let status = resp.status();
    let bytes = resp.bytes().await.map_err(|err| {
        CliError::Local(MailError::ConnectionFailed {
            reason: format!("failed to read HTTP response: {err}"),
        })
    })?;
    let envelope: ResponseEnvelope = serde_json::from_slice(&bytes).map_err(|err| {
        CliError::Local(MailError::ProtocolError {
            protocol: "pigeon-http",
            reason: format!("HTTP {status} invalid JSON response: {err}"),
        })
    })?;
    match envelope.result {
        ResponseResult::Ok { data } => Ok(data),
        ResponseResult::Err { error } => Err(CliError::Rpc(error)),
    }
}

#[cfg(unix)]
async fn unix_watch<F>(
    socket_path: &PathBuf,
    account: Option<AccountId>,
    mut on_event: F,
) -> Result<(), CliError>
where
    F: FnMut(&EventEnvelope) -> Result<(), CliError>,
{
    let mut stream = unix_connect(socket_path).await?;
    let payload = encode_line(&RequestEnvelope::new(1, Request::Watch { account }))?;
    stream.write_all(&payload).await?;
    stream.flush().await?;

    let mut reader = BufReader::new(stream);
    let ack_line = read_bounded_line(&mut reader).await?.ok_or_else(|| {
        CliError::Local(MailError::DaemonUnavailable {
            socket_path: socket_path.display().to_string(),
            reason: "connection closed before watch acknowledgement".to_owned(),
        })
    })?;

    let ack: ResponseEnvelope = decode_line(&ack_line)?;
    match ack.result {
        ResponseResult::Ok {
            data: Response::WatchStarted { .. },
        } => {}
        ResponseResult::Err { error } => return Err(CliError::Rpc(error)),
        ResponseResult::Ok { data } => {
            return Err(CliError::Local(MailError::ProtocolError {
                protocol: "pigeon-ipc",
                reason: format!("expected watch_started response, got {data:?}"),
            }));
        }
    }

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            line_res = read_bounded_line(&mut reader) => {
                let Some(line) = line_res? else {
                    break;
                };
                let event_env: EventEnvelope = decode_line(&line)?;
                let shutting_down = matches!(event_env.event, Event::DaemonShuttingDown);
                on_event(&event_env)?;
                if shutting_down {
                    break;
                }
            }
        }
    }

    Ok(())
}

#[cfg(not(unix))]
#[allow(clippy::unused_async)]
async fn unix_watch<F>(
    _socket_path: &PathBuf,
    _account: Option<AccountId>,
    _on_event: F,
) -> Result<(), CliError>
where
    F: FnMut(&EventEnvelope) -> Result<(), CliError>,
{
    Err(CliError::Local(MailError::InvalidInput {
        field: "socket",
        reason: "Unix Domain Socket is not supported on this platform; use HTTP mode (default http://127.0.0.1:7878 or --url)".to_owned(),
    }))
}

async fn http_watch<F>(
    http: &reqwest::Client,
    base_url: &str,
    token: Option<&SecretValue>,
    account: Option<AccountId>,
    mut on_event: F,
) -> Result<(), CliError>
where
    F: FnMut(&EventEnvelope) -> Result<(), CliError>,
{
    let url = format!("{base_url}/events");
    let mut builder = http.get(&url);
    if let Some(tok) = token {
        builder = builder.bearer_auth(tok.expose());
    }
    if let Some(acc) = &account {
        builder = builder.query(&[("account", acc.as_str())]);
    }
    let mut resp = builder.send().await.map_err(|err| {
        CliError::Local(MailError::DaemonUnavailable {
            socket_path: url.clone(),
            reason: err.to_string(),
        })
    })?;
    if !resp.status().is_success() {
        let status = resp.status();
        let bytes = resp.bytes().await.unwrap_or_default();
        if let Ok(env) = serde_json::from_slice::<ResponseEnvelope>(&bytes)
            && let ResponseResult::Err { error } = env.result
        {
            return Err(CliError::Rpc(error));
        }
        return Err(CliError::Local(MailError::ProtocolError {
            protocol: "pigeon-http",
            reason: format!("SSE /events returned HTTP {status}"),
        }));
    }

    let mut pending = String::new();
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            chunk_res = resp.chunk() => {
                let Some(chunk) = chunk_res.map_err(|err| {
                    CliError::Local(MailError::ConnectionFailed {
                        reason: format!("SSE stream failed: {err}"),
                    })
                })? else {
                    break;
                };
                pending.push_str(&String::from_utf8_lossy(&chunk));
                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim_end_matches('\r').to_owned();
                    pending.drain(..=pos);
                    if let Some(json_str) = line.strip_prefix("data:").map(str::trim)
                        && !json_str.is_empty()
                    {
                        let event_env: EventEnvelope = decode_line(json_str.as_bytes())?;
                        let shutting_down = matches!(event_env.event, Event::DaemonShuttingDown);
                        on_event(&event_env)?;
                        if shutting_down {
                            return Ok(());
                        }
                    }
                }
            }
        }
    }

    Ok(())
}

#[cfg(unix)]
async fn unix_connect(socket_path: &PathBuf) -> Result<UnixStream, CliError> {
    UnixStream::connect(socket_path).await.map_err(|err| {
        CliError::Local(MailError::DaemonUnavailable {
            socket_path: socket_path.display().to_string(),
            reason: err.to_string(),
        })
    })
}

/// 带字节上限地读取一行服务端响应/事件；返回 `Ok(None)` 表示服务端正常断开（EOF）。
#[cfg(unix)]
async fn read_bounded_line(
    reader: &mut BufReader<UnixStream>,
) -> Result<Option<Vec<u8>>, CliError> {
    let limit = MAX_FRAME_BYTES + 1;
    let mut buf = Vec::new();
    let n = reader
        .take(limit as u64)
        .read_until(b'\n', &mut buf)
        .await?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() > MAX_FRAME_BYTES {
        return Err(CliError::Codec(mail_protocol::CodecError::FrameTooLarge {
            size: buf.len(),
            max: MAX_FRAME_BYTES,
        }));
    }
    Ok(Some(buf))
}

fn sanitize_cli_filename(raw: &str) -> String {
    let stripped = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
    let cleaned: String = stripped
        .chars()
        .filter(|c| !c.is_control() && *c != '"' && *c != '\'')
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        "attachment".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn parse_content_disposition_filename(header: &str) -> Option<String> {
    for part in header.split(';') {
        let trimmed = part.trim();
        if let Some(rest) = trimmed
            .strip_prefix("filename*=")
            .or_else(|| trimmed.strip_prefix("FILENAME*="))
            && let Some(encoded) = rest
                .strip_prefix("UTF-8''")
                .or_else(|| rest.strip_prefix("utf-8''"))
        {
            return Some(percent_decode_str(encoded.trim_matches('"')));
        }
    }
    for part in header.split(';') {
        let trimmed = part.trim();
        if let Some(rest) = trimmed
            .strip_prefix("filename=")
            .or_else(|| trimmed.strip_prefix("FILENAME="))
        {
            let name = rest.trim_matches('"').trim();
            if !name.is_empty() {
                return Some(name.to_owned());
            }
        }
    }
    None
}

fn percent_decode_str(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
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

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
