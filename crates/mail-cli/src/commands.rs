//! CLI 子命令定义与输出渲染。

use std::io::{self, Write};
use std::path::PathBuf;

use clap::Subcommand;
use mail_core::{
    AccountId, AttachmentInput, EmailAddress, FolderPath, MailError, MessageId, MessageUid,
    OutgoingMessage,
};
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
    /// 列出已配置的邮箱账号。
    Accounts,
    /// 列出指定账号下的所有文件夹（含 RFC 6154 特殊用途标记）。
    Folders {
        /// 目标账号 ID。
        #[arg(long)]
        account: String,
    },
    /// 分页列出指定目录下的邮件摘要。
    List {
        /// 目标账号 ID。
        #[arg(long)]
        account: String,
        /// 目标目录路径（默认 `INBOX`）。
        #[arg(long, default_value = "INBOX")]
        folder: String,
        /// 返回条数上限。
        #[arg(long, default_value_t = 20)]
        limit: u32,
        /// 分页偏移量。
        #[arg(long, default_value_t = 0)]
        offset: u32,
    },
    /// 读取单封邮件完整详情。
    Read {
        /// 目标账号 ID。
        #[arg(long)]
        account: String,
        /// 所在目录路径（默认 `INBOX`）。
        #[arg(long, default_value = "INBOX")]
        folder: String,
        /// 邮件 UID（非零正整数）。
        uid: u32,
    },
    /// 在草稿箱原位创建标准草稿（携带 `\Draft \Seen` 标记）。
    Draft {
        /// 目标账号 ID。
        #[arg(long)]
        account: String,
        /// 收件人邮箱（可重复传递多个 `--to`）。
        #[arg(long = "to")]
        to: Vec<String>,
        /// 抄送邮箱（可重复传递多个 `--cc`）。
        #[arg(long = "cc")]
        cc: Vec<String>,
        /// 密送邮箱（可重复传递多个 `--bcc`）。
        #[arg(long = "bcc")]
        bcc: Vec<String>,
        /// 邮件主题。
        #[arg(long)]
        subject: String,
        /// 纯文本正文。
        #[arg(long)]
        body: Option<String>,
        /// HTML 正文。
        #[arg(long)]
        html: Option<String>,
        /// 本地附件路径（可重复传递多个 `--attach`）。
        #[arg(long = "attach")]
        attachments: Vec<PathBuf>,
        /// 可选显式草稿目录（省略时遵循 RFC 6154 自动发现 `\Drafts`）。
        #[arg(long)]
        folder: Option<String>,
        /// 可选回复目标的 `Message-ID`。
        #[arg(long)]
        in_reply_to: Option<String>,
    },
    /// 将邮件从源目录移动到目标目录。
    Move {
        /// 目标账号 ID。
        #[arg(long)]
        account: String,
        /// 源目录路径。
        #[arg(long)]
        from: String,
        /// 目标目录路径。
        #[arg(long)]
        to: String,
        /// 邮件 UID（非零正整数）。
        uid: u32,
    },
}

/// 执行客户端子命令并将结果输出至 `stdout`。
///
/// 这里只做参数校验、转发请求和渲染输出，不包含任何邮件业务逻辑。
pub async fn execute(socket_path: PathBuf, json: bool, cmd: ClientCommand) -> Result<(), CliError> {
    let client = DaemonClient::new(socket_path);
    match cmd {
        ClientCommand::Ping => print_response(&client.request(Request::Ping).await?, json),
        ClientCommand::Status => print_response(&client.request(Request::Status).await?, json),
        ClientCommand::Shutdown => print_response(&client.request(Request::Shutdown).await?, json),
        ClientCommand::Watch { account } => {
            let filter = account.map(AccountId::new).transpose()?;
            client
                .watch(filter, |event_env| print_event(event_env, json))
                .await
        }
        ClientCommand::Accounts => {
            print_response(&client.request(Request::ListAccounts).await?, json)
        }
        ClientCommand::Folders { account } => {
            let req = Request::ListFolders {
                account: AccountId::new(account)?,
            };
            print_response(&client.request(req).await?, json)
        }
        ClientCommand::List {
            account,
            folder,
            limit,
            offset,
        } => {
            let req = Request::ListMessages {
                account: AccountId::new(account)?,
                folder: FolderPath::new(folder)?,
                limit,
                offset,
            };
            print_response(&client.request(req).await?, json)
        }
        ClientCommand::Read {
            account,
            folder,
            uid,
        } => {
            let req = Request::ReadMessage {
                account: AccountId::new(account)?,
                folder: FolderPath::new(folder)?,
                uid: MessageUid::new(uid)?,
            };
            print_response(&client.request(req).await?, json)
        }
        ClientCommand::Draft {
            account,
            to,
            cc,
            bcc,
            subject,
            body,
            html,
            attachments,
            folder,
            in_reply_to,
        } => {
            let msg = build_outgoing(to, cc, bcc, subject, body, html, attachments, in_reply_to)?;
            let req = Request::SaveDraft {
                account: AccountId::new(account)?,
                folder: folder.map(FolderPath::new).transpose()?,
                message: Box::new(msg),
            };
            print_response(&client.request(req).await?, json)
        }
        ClientCommand::Move {
            account,
            from,
            to,
            uid,
        } => {
            let req = Request::MoveMessage {
                account: AccountId::new(account)?,
                from: FolderPath::new(from)?,
                uid: MessageUid::new(uid)?,
                to: FolderPath::new(to)?,
            };
            print_response(&client.request(req).await?, json)
        }
    }
}

/// 将 CLI 原始参数校验并组装为强类型 [`OutgoingMessage`]。
#[allow(clippy::too_many_arguments)]
fn build_outgoing(
    to: Vec<String>,
    cc: Vec<String>,
    bcc: Vec<String>,
    subject: String,
    text_body: Option<String>,
    html_body: Option<String>,
    attachment_paths: Vec<PathBuf>,
    in_reply_to: Option<String>,
) -> Result<OutgoingMessage, MailError> {
    let parse_list = |list: Vec<String>| -> Result<Vec<EmailAddress>, MailError> {
        list.into_iter().map(EmailAddress::address_only).collect()
    };
    let attachments = attachment_paths
        .into_iter()
        .map(|path| AttachmentInput {
            path,
            filename: None,
            content_type: None,
        })
        .collect();

    Ok(OutgoingMessage {
        from: None,
        to: parse_list(to)?,
        cc: parse_list(cc)?,
        bcc: parse_list(bcc)?,
        subject,
        text_body,
        html_body,
        in_reply_to: in_reply_to.map(MessageId::new).transpose()?,
        references: Vec::new(),
        attachments,
        save_to: None,
    })
}

/// 将单次 RPC 响应打印到 `stdout`（支持纯净 JSON 或简洁人类可读文本）。
fn print_response(resp: &Response, json: bool) -> Result<(), CliError> {
    let mut stdout = io::stdout().lock();
    if json {
        let encoded = serde_json::to_string(resp).map_err(mail_protocol::CodecError::from)?;
        writeln!(stdout, "{encoded}")?;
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
        Response::ShutdownAck => writeln!(stdout, "shutdown acknowledged")?,
        Response::Accounts(list) => {
            for acc in list {
                writeln!(stdout, "{}  {} <{}>", acc.id, acc.display_name, acc.email)?;
            }
        }
        Response::Folders(list) => {
            for f in list {
                writeln!(stdout, "{}  ({:?})", f.path, f.special_use)?;
            }
        }
        Response::Messages(list) => {
            for m in list {
                writeln!(stdout, "[{}] {}", m.uid, m.subject)?;
            }
        }
        Response::Message(detail) => {
            writeln!(stdout, "Subject: {}", detail.summary.subject)?;
            writeln!(
                stdout,
                "Folder:  {} (uid={})",
                detail.summary.folder, detail.summary.uid
            )?;
            writeln!(stdout)?;
            if let Some(body) = &detail.text_body {
                writeln!(stdout, "{body}")?;
            }
        }
        Response::DraftSaved { folder, uid } => {
            writeln!(stdout, "draft saved to {folder} (uid={uid})")?;
        }
        Response::MessageMoved { from, to, new_uid } => {
            writeln!(stdout, "moved {from} -> {to} (new_uid={new_uid:?})")?;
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
