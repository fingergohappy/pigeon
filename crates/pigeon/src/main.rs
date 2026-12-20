//! Pigeon 单二进制入口：`pigeon daemon` 启动常驻引擎，其余子命令作为极薄 CLI 运行。

use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use mail_cli::{CliError, ClientCommand};
use mail_daemon::{
    DEFAULT_EVENT_BUS_CAPACITY, DaemonConfig, StoreLocation, default_config_path,
    load_config_or_default,
};
use mail_protocol::default_socket_path;
use mail_store::default_db_path;
use serde_json::json;
use tracing_subscriber::EnvFilter;

/// 顶层命令行参数（由 `clap` 在编译期自动生成解析与 `--help` 文本）。
#[derive(Debug, Parser)]
#[command(
    name = "pigeon",
    version,
    about = "Native Rust daemonized mail engine & thin CLI"
)]
struct Cli {
    /// Unix Domain Socket 路径（也可通过环境变量 `PIGEON_SOCKET` 指定）。
    ///
    /// `global = true` 表示 `--socket` 既可以写在子命令前，也可以写在子命令后。
    #[arg(long, global = true, env = "PIGEON_SOCKET")]
    socket: Option<PathBuf>,

    /// 以结构化 JSON（`watch` 为 NDJSON）输出到 stdout。
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: TopCommand,
}

/// 顶层子命令：单二进制双模式分流入口。
#[derive(Debug, Subcommand)]
enum TopCommand {
    /// 启动常驻邮件引擎守护进程（`pigeon daemon`）。
    Daemon {
        /// 实时事件总线缓冲容量。
        #[arg(long, default_value_t = DEFAULT_EVENT_BUS_CAPACITY)]
        event_bus_capacity: usize,
        /// 本地 SQLite 数据库路径（也可通过环境变量 `PIGEON_DB` 指定）。
        #[arg(long, env = "PIGEON_DB")]
        db: Option<PathBuf>,
        /// TOML 账号配置文件路径（也可通过环境变量 `PIGEON_CONFIG` 指定）。
        #[arg(long, env = "PIGEON_CONFIG")]
        config: Option<PathBuf>,
    },
    /// 极薄客户端子命令。
    ///
    /// `#[command(flatten)]` 会把 `ClientCommand` 里的 `ping`、`status`、`watch` 等
    /// 扁平合并到顶层，用户直接敲 `pigeon ping` 而不是 `pigeon client ping`。
    #[command(flatten)]
    Client(ClientCommand),
}

/// 初始化 Daemon 结构化日志订阅器。
///
/// 日志级别优先读取环境变量 `RUST_LOG`（如 `RUST_LOG=debug`），未设置时默认 `info`。
fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    // 日志严格写入 stderr，保证 stdout 纯净可供脚本与 AI Agent 解析 JSON。
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(io::stderr)
        .with_target(false)
        .try_init();
}

/// 程序入口。
///
/// `#[tokio::main]` 会在编译期自动生成 Tokio 多线程异步运行时，
/// 让我们能直接写 `async fn main()` 并用 `.await` 调用 Daemon 和 CLI。
#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let socket_path = cli.socket.unwrap_or_else(default_socket_path);
    let json = cli.json;

    match cli.command {
        TopCommand::Daemon {
            event_bus_capacity,
            db,
            config,
        } => {
            // 仅在 daemon 模式下初始化 tracing，让极薄 CLI 启动更快、零额外输出。
            init_tracing();
            let config_path = config.unwrap_or_else(default_config_path);
            let parsed = match load_config_or_default(&config_path) {
                Ok(cfg) => cfg,
                Err(err) => {
                    emit_daemon_error(&err, json);
                    return ExitCode::from(err.exit_code());
                }
            };
            let daemon_config = DaemonConfig {
                socket_path,
                event_bus_capacity,
                store: StoreLocation::File(db.unwrap_or_else(default_db_path)),
                accounts: parsed.accounts,
            };
            match mail_daemon::run(daemon_config).await {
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
                // 按领域错误返回语义化退出码（如 Daemon 未启动返回 6）。
                ExitCode::from(err.exit_code())
            }
        },
    }
}

/// 将 CLI 客户端错误输出到 `stderr`（`--json` 模式下输出结构化 JSON）。
fn emit_cli_error(err: &CliError, json: bool) {
    let mut stderr = io::stderr().lock();
    if json {
        let _ = writeln!(stderr, "{}", err.to_json_value());
    } else {
        let _ = writeln!(stderr, "error [{}]: {err}", err.error_code());
    }
}

/// 将 Daemon 启动/运行错误输出到 `stderr`（`--json` 模式下输出结构化 JSON）。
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
