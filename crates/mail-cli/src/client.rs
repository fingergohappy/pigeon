//! 通过 Unix Domain Socket 连接 Daemon 的极薄异步客户端。

use std::path::PathBuf;

use mail_core::{AccountId, MailError};
use mail_protocol::{
    Event, EventEnvelope, MAX_FRAME_BYTES, Request, RequestEnvelope, Response, ResponseEnvelope,
    ResponseResult, decode_line, encode_line,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

use crate::error::CliError;

/// `mail-daemon` Unix Domain Socket 客户端。
#[derive(Debug, Clone)]
pub struct DaemonClient {
    socket_path: PathBuf,
}

impl DaemonClient {
    /// 构造指向指定 Socket 路径的客户端。
    #[must_use]
    pub fn new(socket_path: PathBuf) -> Self {
        Self { socket_path }
    }

    /// 发送单次请求并等待对应响应。
    ///
    /// 流程：连接 Daemon → 编码并发送一行 NDJSON → 有界读取一行响应 → 解包结果或错误。
    pub async fn request(&self, req: Request) -> Result<Response, CliError> {
        let mut stream = self.connect().await?;
        let payload = encode_line(&RequestEnvelope::new(1, req))?;
        stream.write_all(&payload).await?;
        stream.flush().await?;

        let mut reader = BufReader::new(stream);
        // 如果服务端什么都没回就直接断开（None），按 Daemon 不可用（退出码 6）处理。
        let line = read_bounded_line(&mut reader).await?.ok_or_else(|| {
            CliError::Local(MailError::DaemonUnavailable {
                socket_path: self.socket_path.display().to_string(),
                reason: "connection closed before response".to_owned(),
            })
        })?;

        let envelope: ResponseEnvelope = decode_line(&line)?;
        match envelope.result {
            ResponseResult::Ok { data } => Ok(data),
            // 把远端结构化错误原样包装为 `CliError::Rpc`，保留错误码与退出码。
            ResponseResult::Err { error } => Err(CliError::Rpc(error)),
        }
    }

    /// 订阅实时事件流，逐条交给 `on_event` 回调处理。
    ///
    /// 收到 `Ctrl+C`、`Event::DaemonShuttingDown` 或服务端 EOF 时优雅返回 `Ok(())`。
    pub async fn watch<F>(
        &self,
        account: Option<AccountId>,
        mut on_event: F,
    ) -> Result<(), CliError>
    where
        F: FnMut(&EventEnvelope) -> Result<(), CliError>,
    {
        // 第 1 步：建立连接并发送 `Request::Watch` 订阅请求。
        let mut stream = self.connect().await?;
        let payload = encode_line(&RequestEnvelope::new(1, Request::Watch { account }))?;
        stream.write_all(&payload).await?;
        stream.flush().await?;

        // 第 2 步：等待服务端回复握手确认 `Response::WatchStarted`。
        let mut reader = BufReader::new(stream);
        let ack_line = read_bounded_line(&mut reader).await?.ok_or_else(|| {
            CliError::Local(MailError::DaemonUnavailable {
                socket_path: self.socket_path.display().to_string(),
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

        // 第 3 步：进入长连接事件循环，同时监听终端 Ctrl+C 与服务端推送的下一行事件。
        loop {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => break,
                line_res = read_bounded_line(&mut reader) => {
                    let Some(line) = line_res? else {
                        // 服务端已关闭连接（EOF），正常结束监听。
                        break;
                    };
                    let event_env: EventEnvelope = decode_line(&line)?;
                    let shutting_down = matches!(event_env.event, Event::DaemonShuttingDown);
                    // 先把退出事件交给回调打印出去，再跳出循环。
                    on_event(&event_env)?;
                    if shutting_down {
                        break;
                    }
                }
            }
        }

        Ok(())
    }

    /// 连接本地 Unix Domain Socket。
    ///
    /// 若 Daemon 尚未启动或 Socket 文件不存在，统一映射为 `MailError::DaemonUnavailable`（退出码 `6`）。
    async fn connect(&self) -> Result<UnixStream, CliError> {
        UnixStream::connect(&self.socket_path).await.map_err(|err| {
            CliError::Local(MailError::DaemonUnavailable {
                socket_path: self.socket_path.display().to_string(),
                reason: err.to_string(),
            })
        })
    }
}

/// 带字节上限地读取一行服务端响应/事件；返回 `Ok(None)` 表示服务端正常断开（EOF）。
async fn read_bounded_line(
    reader: &mut BufReader<UnixStream>,
) -> Result<Option<Vec<u8>>, CliError> {
    // 最多多读 1 字节，用于快速发现超长帧而不消耗多余内存。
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
