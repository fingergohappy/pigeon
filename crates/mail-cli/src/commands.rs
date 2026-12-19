//! CLI 子命令定义与输出渲染。

use std::io::{self, Write};
use std::path::PathBuf;

use clap::Subcommand;
use mail_core::AccountId;
use mail_protocol::{EventEnvelope, Request, Response};

use crate::client::DaemonClient;
use crate::error::CliError;

/// 面向 Daemon 的薄客户端子命令。
#[derive(Debug, Subcommand)]
pub enum ClientCommand {
    /// 探测 Daemon 是否存活。
    Ping,
    /// 查看 Daemon 与账号运行状态。
    Status,
    /// 请求 Daemon 优雅退出。
    Shutdown,
    /// 订阅 Daemon 实时事件流。
    Watch {
        /// 仅监听指定账号的事件（省略时监听全部）。
        #[arg(long)]
        account: Option<String>,
    },
}

/// 执行客户端子命令并将结果输出至 `stdout`。
///
/// 这里只做参数校验、转发请求和渲染输出，不包含任何邮件业务逻辑。
pub async fn execute(socket_path: PathBuf, json: bool, cmd: ClientCommand) -> Result<(), CliError> {
    let client = DaemonClient::new(socket_path);
    match cmd {
        ClientCommand::Ping => {
            let resp = client.request(Request::Ping).await?;
            print_response(&resp, json)
        }
        ClientCommand::Status => {
            let resp = client.request(Request::Status).await?;
            print_response(&resp, json)
        }
        ClientCommand::Shutdown => {
            let resp = client.request(Request::Shutdown).await?;
            print_response(&resp, json)
        }
        ClientCommand::Watch { account } => {
            // 若指定了 `--account`，先在本地通过 `AccountId::new` 拦截空串或控制字符。
            let filter = match account {
                Some(raw) => Some(AccountId::new(raw)?),
                None => None,
            };
            client
                .watch(filter, |event_env| print_event(event_env, json))
                .await
        }
    }
}

/// 将单次 RPC 响应打印到 `stdout`（支持纯净 JSON 或简洁人类可读文本）。
fn print_response(resp: &Response, json: bool) -> Result<(), CliError> {
    // 提前获取 `stdout` 排他锁，避免连续多次 `writeln!` 反复加解锁。
    let mut stdout = io::stdout().lock();
    if json {
        let encoded = serde_json::to_string(resp).map_err(mail_protocol::CodecError::from)?;
        writeln!(stdout, "{encoded}")?;
        // 立刻 flush，保证管道下游（如 `jq` 或 AI Agent）马上拿到完整输出。
        stdout.flush()?;
        return Ok(());
    }

    match resp {
        Response::Pong {
            pid,
            protocol_version,
        } => {
            writeln!(stdout, "pong (pid={pid}, protocol=v{protocol_version})")?;
        }
        Response::Status(status) => {
            writeln!(
                stdout,
                "pid={} uptime={}s socket={} accounts={}",
                status.pid,
                status.uptime_secs,
                status.socket_path,
                status.accounts.len()
            )?;
            for acc in &status.accounts {
                writeln!(stdout, "  - {}: {:?}", acc.account, acc.state)?;
            }
        }
        Response::ShutdownAck => {
            writeln!(stdout, "shutdown acknowledged")?;
        }
        other => {
            let encoded = serde_json::to_string(other).map_err(mail_protocol::CodecError::from)?;
            writeln!(stdout, "{encoded}")?;
        }
    }
    stdout.flush()?;
    Ok(())
}

/// 将一条 `watch` 实时事件打印到 `stdout`（`--json` 模式下为单行 NDJSON）。
fn print_event(event_env: &EventEnvelope, json: bool) -> Result<(), CliError> {
    let mut stdout = io::stdout().lock();
    if json {
        let encoded = serde_json::to_string(event_env).map_err(mail_protocol::CodecError::from)?;
        writeln!(stdout, "{encoded}")?;
    } else {
        writeln!(
            stdout,
            "[{}] {} {:?}",
            event_env.seq, event_env.timestamp, event_env.event
        )?;
    }
    stdout.flush()?;
    Ok(())
}
