//! Pigeon 单二进制入口：`pigeon daemon` 启动常驻引擎，`pigeon auth` 完成无头 `OAuth2` 授权，其余子命令为极薄 CLI。

use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use mail_cli::{
    CliError, ClientCommand, ClientTransportMode, default_client_config_path, load_client_section,
    resolve_client_target,
};
use mail_core::{AccountId, MailError, SecretValue};
use mail_daemon::{
    DEFAULT_EVENT_BUS_CAPACITY, DaemonConfig, ServerTransportMode, StoreLocation,
    default_config_path, load_config_or_default, resolve_api_token,
};
use mail_oauth::{OAuthClient, OAuthClientConfig, OAuthProvider, PkceChallenge};
use mail_protocol::default_socket_path;
use mail_store::default_db_path;
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

/// 顶层命令行参数（由 `clap` 在编译期自动生成解析与 `--help` 文本）。
#[derive(Debug, Parser)]
#[command(
    name = "pigeon",
    version,
    about = "Native Rust daemonized mail engine & thin CLI"
)]
struct Cli {
    /// TOML 配置文件路径（也可通过环境变量 `PIGEON_CONFIG` 指定）。
    #[arg(long, global = true, env = "PIGEON_CONFIG")]
    config: Option<PathBuf>,

    /// Unix Domain Socket 路径（也可通过环境变量 `PIGEON_SOCKET` 指定）。
    #[arg(long, global = true, env = "PIGEON_SOCKET")]
    socket: Option<PathBuf>,

    /// 远程 Daemon `HTTP` 基地址（如 `http://100.64.0.1:7878`，也可通过 `PIGEON_URL` 指定）。
    #[arg(long, global = true, env = "PIGEON_URL")]
    url: Option<String>,

    /// 远程 Daemon Bearer API Token（也可通过环境变量 `PIGEON_TOKEN` 指定）。
    #[arg(long, global = true, env = "PIGEON_TOKEN")]
    token: Option<String>,

    /// 保存远程 Bearer API Token 的受限文件路径（强制 `0600`）。
    #[arg(long, global = true, env = "PIGEON_TOKEN_FILE")]
    token_file: Option<PathBuf>,

    /// 显式指定 CLI 传输模式（`local` 或 `http`，覆盖配置文件中的 `[client].mode`）。
    #[arg(long, global = true, value_enum, env = "PIGEON_CLIENT_MODE")]
    client_mode: Option<ClientModeArg>,

    /// 以结构化 JSON（`watch` 为 NDJSON）输出到 stdout。
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: TopCommand,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ClientModeArg {
    Local,
    Http,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ServerModeArg {
    Local,
    Http,
    Both,
}

/// 顶层子命令：单二进制多模式分流入口。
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
        /// 服务端监听模式（`local` / `http` / `both`，覆盖配置文件中的 `[server].mode`）。
        #[arg(long, value_enum, env = "PIGEON_SERVER_MODE")]
        mode: Option<ServerModeArg>,
        /// `HTTP` 监听地址（如 `127.0.0.1:7878` 或 Tailscale IP）。
        #[arg(long, env = "PIGEON_LISTEN")]
        listen: Option<String>,
        /// `HTTP` Bearer API Token（非回环地址强制要求）。
        #[arg(long, env = "PIGEON_API_TOKEN")]
        api_token: Option<String>,
        /// 保存 `HTTP` Bearer API Token 的受限文件路径（强制 `0600`）。
        #[arg(long, env = "PIGEON_API_TOKEN_FILE")]
        api_token_file: Option<PathBuf>,
        /// Mihomo 风格外置 `WebUI` 静态产物目录（如 `webui/dist`）。
        #[arg(long, env = "PIGEON_EXTERNAL_UI")]
        external_ui: Option<PathBuf>,
    },
    /// 无头 Linux / 桌面端 `OAuth2` 授权引导工具（Google Gmail / Microsoft 365）。
    Auth {
        #[command(subcommand)]
        action: AuthCommand,
    },
    /// 极薄客户端子命令。
    #[command(flatten)]
    Client(ClientCommand),
}

/// `OAuth2` 授权引导子命令。
#[derive(Debug, Subcommand)]
enum AuthCommand {
    /// 执行 PKCE (`S256`) 授权流程并把 Token 以 `0600` 权限落盘。
    Authorize {
        /// 目标服务商（`google`、`microsoft` 或 `microsoft-graph`）。
        #[arg(long, value_enum)]
        provider: AuthProviderArg,
        /// 账号 ID（仅用于错误归属）。
        #[arg(long, default_value = "default")]
        account: String,
        /// OAuth 应用 Client ID。
        #[arg(long)]
        client_id: String,
        /// 可选 OAuth Client Secret（也可用环境变量 `PIGEON_OAUTH_CLIENT_SECRET` 传入）。
        #[arg(long, env = "PIGEON_OAUTH_CLIENT_SECRET")]
        client_secret: Option<String>,
        /// Token 持久化文件路径（强制 `0600`）。
        #[arg(long)]
        token_file: PathBuf,
        /// OAuth 回调地址（默认本地回环 `http://127.0.0.1:8765/callback`）。
        #[arg(long, default_value = "http://127.0.0.1:8765/callback")]
        redirect_uri: String,
        /// 若指定（如 `127.0.0.1:8765`），自动启动本地临时 HTTP 监听捕获回调 `code`；否则提示手动粘贴。
        #[arg(long)]
        listen: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum AuthProviderArg {
    Google,
    Microsoft,
    #[value(name = "microsoft-graph")]
    MicrosoftGraph,
}

/// 初始化 Daemon 结构化日志订阅器（严格写 `stderr`，保证 `stdout` 纯净）。
fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(io::stderr)
        .with_target(false)
        .try_init();
}

/// 全局安装纯 Rust `ring` TLS provider，供 `rustls` / `reqwest` / `lettre` 统一复用。
fn install_tls_provider() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// 程序入口。
#[tokio::main]
#[allow(clippy::too_many_lines)]
async fn main() -> ExitCode {
    install_tls_provider();
    let cli = Cli::parse();
    let json = cli.json;

    match cli.command {
        TopCommand::Daemon {
            event_bus_capacity,
            db,
            mode,
            listen,
            api_token,
            api_token_file,
            external_ui,
        } => {
            init_tracing();
            let config_path = cli.config.unwrap_or_else(default_config_path);
            let parsed = match load_config_or_default(&config_path) {
                Ok(cfg) => cfg,
                Err(err) => {
                    emit_daemon_error(&err, json);
                    return ExitCode::from(err.exit_code());
                }
            };
            let socket_path = cli
                .socket
                .or(parsed.server.socket)
                .unwrap_or_else(default_socket_path);
            let transport_mode = match mode {
                Some(ServerModeArg::Local) => ServerTransportMode::Local,
                Some(ServerModeArg::Http) => ServerTransportMode::Http,
                Some(ServerModeArg::Both) => ServerTransportMode::Both,
                None => parsed.server.mode,
            };
            let http_listen = listen.or(parsed.server.listen);
            let http_token = match resolve_api_token(
                api_token.map(SecretValue::new),
                api_token_file
                    .as_deref()
                    .or(parsed.server.api_token_file.as_deref()),
                parsed.server.api_token_env.as_deref(),
            ) {
                Ok(tok) => tok,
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
                transport_mode,
                http_listen,
                http_token,
                external_ui: external_ui.or(parsed.server.external_ui),
                cors_origins: parsed.server.cors_origins,
                config_path: Some(config_path),
            };
            match mail_daemon::run(daemon_config).await {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    emit_daemon_error(&err, json);
                    ExitCode::from(err.exit_code())
                }
            }
        }
        TopCommand::Auth { action } => match handle_auth(action).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                emit_daemon_error(&err, json);
                ExitCode::from(err.exit_code())
            }
        },
        TopCommand::Client(cmd) => {
            let config_path = cli.config.unwrap_or_else(default_client_config_path);
            let section = match load_client_section(&config_path) {
                Ok(s) => s,
                Err(err) => {
                    emit_cli_error(&err, json);
                    return ExitCode::from(err.exit_code());
                }
            };
            let explicit_mode = cli.client_mode.map(|m| match m {
                ClientModeArg::Local => ClientTransportMode::Local,
                ClientModeArg::Http => ClientTransportMode::Http,
            });
            let target = match resolve_client_target(
                &section,
                explicit_mode,
                cli.socket,
                cli.url,
                cli.token,
                cli.token_file.as_deref(),
            ) {
                Ok(t) => t,
                Err(err) => {
                    emit_cli_error(&err, json);
                    return ExitCode::from(err.exit_code());
                }
            };
            match mail_cli::execute(target, json, cmd).await {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    emit_cli_error(&err, json);
                    ExitCode::from(err.exit_code())
                }
            }
        }
    }
}

/// 执行无头 Linux / 桌面端通用 `OAuth2` PKCE 授权引导。
async fn handle_auth(action: AuthCommand) -> Result<(), MailError> {
    let AuthCommand::Authorize {
        provider,
        account,
        client_id,
        client_secret,
        token_file,
        redirect_uri,
        listen,
    } = action;

    let account_id = AccountId::new(account)?;
    let oauth_provider = match provider {
        AuthProviderArg::Google => OAuthProvider::Google,
        AuthProviderArg::Microsoft => OAuthProvider::Microsoft,
        AuthProviderArg::MicrosoftGraph => OAuthProvider::MicrosoftGraph,
    };
    let oauth = OAuthClient::new(OAuthClientConfig {
        provider: oauth_provider,
        client_id,
        client_secret: client_secret.map(SecretValue::new),
    })?;

    let pkce = PkceChallenge::generate()?;
    let state = format!("pigeon-{}", std::process::id());
    let auth_url = oauth.build_authorize_url(&redirect_uri, &state, &pkce)?;

    eprintln!("请在任意浏览器打开以下链接完成授权：\n\n  {auth_url}\n");

    let code = if let Some(bind_addr) = listen {
        wait_for_callback_code(&bind_addr).await?
    } else {
        eprint!("授权完成后，粘贴回调 URL 或其中的 code 参数并回车: ");
        let _ = io::stderr().flush();
        let mut line = String::new();
        io::stdin()
            .lock()
            .read_line(&mut line)
            .map_err(|err| MailError::Internal(format!("failed to read stdin: {err}")))?;
        extract_code_from_input(line.trim())?
    };

    let token_set = oauth
        .exchange_code(&account_id, &code, &redirect_uri, &pkce.verifier)
        .await?;
    token_set.save_to_file(&token_file)?;
    println!(
        "OAuth2 token saved with 0600 permissions to {}",
        token_file.display()
    );
    Ok(())
}

/// 启动临时本地 HTTP 服务接住 OAuth 回调里的 `code` 参数。
async fn wait_for_callback_code(bind_addr: &str) -> Result<String, MailError> {
    let listener = TcpListener::bind(bind_addr)
        .await
        .map_err(|err| MailError::Internal(format!("failed to listen on `{bind_addr}`: {err}")))?;
    eprintln!("等待回调 http://{bind_addr} ...");
    let (stream, _) = listener
        .accept()
        .await
        .map_err(|err| MailError::Internal(format!("callback accept failed: {err}")))?;
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let mut request_line = String::new();
    let _ = reader
        .read_line(&mut request_line)
        .await
        .map_err(|err| MailError::Internal(format!("callback read failed: {err}")))?;

    let target = request_line.split_whitespace().nth(1).unwrap_or("/");
    let full = format!("http://localhost{target}");
    let code = extract_code_from_input(&full)?;

    let body =
        "<html><body><h2>Pigeon authorization complete. You may close this tab.</h2></body></html>";
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = write_half.write_all(resp.as_bytes()).await;
    let _ = write_half.flush().await;
    Ok(code)
}

/// 从完整回调 URL 或裸 `code` 字符串中提取授权码。
fn extract_code_from_input(input: &str) -> Result<String, MailError> {
    if input.is_empty() {
        return Err(MailError::InvalidInput {
            field: "oauth.code",
            reason: "empty authorization code".to_owned(),
        });
    }
    if let Ok(parsed) = url::Url::parse(input)
        && let Some((_, code)) = parsed.query_pairs().find(|(k, _)| k == "code")
    {
        return Ok(code.into_owned());
    }
    Ok(input.to_owned())
}

/// 将 CLI 客户端错误输出到 `stderr`。
fn emit_cli_error(err: &CliError, json: bool) {
    let mut stderr = io::stderr().lock();
    if json {
        let _ = writeln!(stderr, "{}", err.to_json_value());
    } else {
        let _ = writeln!(stderr, "error [{}]: {err}", err.error_code());
    }
}

/// 将 Daemon / Auth 错误输出到 `stderr`。
fn emit_daemon_error(err: &MailError, json: bool) {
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
