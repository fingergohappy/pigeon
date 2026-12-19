//! Pigeon 单二进制入口：`pigeon daemon` 启动常驻引擎，其余子命令作为极薄 CLI 运行。

use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use mail_cli::{CliError, ClientCommand};
use mail_daemon::{DEFAULT_EVENT_BUS_CAPACITY, DaemonConfig};
use mail_protocol::default_socket_path;
use serde_json::json;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "pigeon",
    version,
    about = "Native Rust daemonized mail engine & thin CLI"
)]
struct Cli {
    /// Unix Domain Socket 路径（也可通过环境变量 `PIGEON_SOCKET` 指定）。
    #[arg(long, global = true, env = "PIGEON_SOCKET")]
    socket: Option<PathBuf>,

    /// 以结构化 JSON（`watch` 为 NDJSON）输出到 stdout。
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: TopCommand,
}

#[derive(Debug, Subcommand)]
enum TopCommand {
    /// 启动常驻邮件引擎守护进程。
    Daemon {
        /// 实时事件总线缓冲容量。
        #[arg(long, default_value_t = DEFAULT_EVENT_BUS_CAPACITY)]
        event_bus_capacity: usize,
    },
    /// 极薄客户端子命令。
    #[command(flatten)]
    Client(ClientCommand),
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    // 日志严格写入 stderr，保证 stdout 纯净可供脚本与 AI Agent 解析 JSON。
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(io::stderr)
        .with_target(false)
        .try_init();
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let socket_path = cli.socket.unwrap_or_else(default_socket_path);
    let json = cli.json;

    match cli.command {
        TopCommand::Daemon { event_bus_capacity } => {
            init_tracing();
            let config = DaemonConfig {
                socket_path,
                event_bus_capacity,
            };
            match mail_daemon::run(config).await {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    emit_daemon_error(&err, json);
                    ExitCode::from(err.exit_code())
                }
            }
        }
        TopCommand::Client(cmd) => match mail_cli::execute(socket_path, json, cmd).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                emit_cli_error(&err, json);
                ExitCode::from(err.exit_code())
            }
        },
    }
}

fn emit_cli_error(err: &CliError, json: bool) {
    let mut stderr = io::stderr().lock();
    if json {
        let _ = writeln!(stderr, "{}", err.to_json_value());
    } else {
        let _ = writeln!(stderr, "error [{}]: {err}", err.error_code());
    }
}

fn emit_daemon_error(err: &mail_core::MailError, json: bool) {
    let mut stderr = io::stderr().lock();
    if json {
        let payload = json!({
            "error": {
                "code": err.error_code(),
                "message": err.to_string(),
                "exit_code": err.exit_code(),
                "retryable": err.is_retryable(),
            }
        });
        let _ = writeln!(stderr, "{payload}");
    } else {
        let _ = writeln!(stderr, "error [{}]: {err}", err.error_code());
    }
}
