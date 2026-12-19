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
    pub async fn request(&self, req: Request) -> Result<Response, CliError> {
        let mut stream = self.connect().await?;
        let payload = encode_line(&RequestEnvelope::new(1, req))?;
        stream.write_all(&payload).await?;
        stream.flush().await?;

        let mut reader = BufReader::new(stream);
        let line = read_bounded_line(&mut reader).await?.ok_or_else(|| {
            CliError::Local(MailError::DaemonUnavailable {
                socket_path: self.socket_path.display().to_string(),
                reason: "connection closed before response".to_owned(),
            })
        })?;

        let envelope: ResponseEnvelope = decode_line(&line)?;
        match envelope.result {
            ResponseResult::Ok { data } => Ok(data),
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
        let mut stream = self.connect().await?;
        let payload = encode_line(&RequestEnvelope::new(1, Request::Watch { account }))?;
        stream.write_all(&payload).await?;
        stream.flush().await?;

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

    async fn connect(&self) -> Result<UnixStream, CliError> {
        UnixStream::connect(&self.socket_path).await.map_err(|err| {
            CliError::Local(MailError::DaemonUnavailable {
                socket_path: self.socket_path.display().to_string(),
                reason: err.to_string(),
            })
        })
    }
}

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
