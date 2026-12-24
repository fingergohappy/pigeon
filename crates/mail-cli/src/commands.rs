//! CLI 子命令定义与输出渲染。

use std::io::{self, Write};
use std::path::PathBuf;

use clap::Subcommand;
use mail_core::{
    AccountId, AttachmentInput, EmailAddress, FolderPath, IdempotencyKey, MailError, MessageId,
    MessageUid, OutgoingMessage,
};
use mail_protocol::{EventEnvelope, Request, Response};
use mail_smtp::{BulkRecipient, ReplyMode, build_reply_message, expand_mail_merge};

use crate::client::DaemonClient;
use crate::config::ClientTarget;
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
    /// 列出已配置的邮箱账号（含备注 `display_name`）。
    Accounts,
    /// 修改指定邮箱账号的显示名称 / 备注（不重启连接，同步到服务端）。
    Rename {
        /// 目标账号 ID。
        #[arg(long)]
        account: String,
        /// 新的备注 / 显示名称。
        #[arg(long)]
        name: String,
    },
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
    /// 按需懒加载并下载指定邮件的附件到本地文件或目录。
    Download {
        /// 目标账号 ID。
        #[arg(long)]
        account: String,
        /// 所在目录路径（默认 `INBOX`）。
        #[arg(long, default_value = "INBOX")]
        folder: String,
        /// 邮件 UID（非零正整数）。
        uid: u32,
        /// 附件分片编号（`part_id`，默认 `1`）。
        #[arg(long, default_value = "1")]
        part: String,
        /// 输出文件或目录路径。
        #[arg(long, short = 'o')]
        out: PathBuf,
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
    /// 提交一封发信任务到幂等 Outbox 队列（强制幂等键防重发）。
    Send {
        /// 发信账号 ID。
        #[arg(long)]
        account: String,
        /// 幂等键（重试同一封信时保持一致，防止重复发送）。
        #[arg(long)]
        idempotency_key: String,
        /// 收件人邮箱（可重复传多个 `--to`）。
        #[arg(long = "to")]
        to: Vec<String>,
        /// 抄送邮箱（可重复传多个 `--cc`）。
        #[arg(long = "cc")]
        cc: Vec<String>,
        /// 密送邮箱（可重复传多个 `--bcc`）。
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
        /// 本地附件路径（可重复传多个 `--attach`）。
        #[arg(long = "attach")]
        attachments: Vec<PathBuf>,
        /// 显式指定发后保存目录（缺省自动归档至 `\Sent`）。
        #[arg(long)]
        save_to: Option<String>,
    },
    /// 基于原邮件构建完整线程回复（自动延续 `In-Reply-To` / `References`）。
    Reply {
        /// 账号 ID。
        #[arg(long)]
        account: String,
        /// 原邮件所在目录。
        #[arg(long, default_value = "INBOX")]
        folder: String,
        /// 原邮件 UID。
        uid: u32,
        /// 幂等键。
        #[arg(long)]
        idempotency_key: String,
        /// 回复正文。
        #[arg(long)]
        body: String,
        /// 是否全部回复（自动去重并剔除自身地址）。
        #[arg(long)]
        all: bool,
        /// 是否附加 `> ` 引用原文。
        #[arg(long, default_value_t = true)]
        quote: bool,
        /// 显式指定发后保存目录。
        #[arg(long)]
        save_to: Option<String>,
    },
    /// 逐人独立群发（Mail Merge），按收件人 JSON 文件展开并生成确定性幂等键。
    BulkSend {
        /// 发信账号 ID。
        #[arg(long)]
        account: String,
        /// 批次号（用于断点续发防重发）。
        #[arg(long)]
        batch_id: String,
        /// 收件人 JSON 文件路径（格式：`[{"email":{"address":"..."},"vars":{"name":"..."}}]`）。
        #[arg(long)]
        recipients: PathBuf,
        /// 主题模板（支持 `{{var}}` 占位符）。
        #[arg(long)]
        subject: String,
        /// 正文模板（支持 `{{var}}` 占位符）。
        #[arg(long)]
        body: String,
        /// 显式指定发后保存目录。
        #[arg(long)]
        save_to: Option<String>,
    },
    /// 搜索邮件（默认查本地 `FTS5` 缓存；加 `--remote` 走远端全邮箱搜索，Gmail 支持 `X-GM-RAW`）。
    Search {
        /// 目标账号 ID。
        #[arg(long)]
        account: String,
        /// 搜索关键词或查询表达式。
        query: String,
        /// 返回条数上限。
        #[arg(long, default_value_t = 20)]
        limit: u32,
        /// 走远端服务端搜索（支持全邮箱历史及 Gmail `X-GM-RAW` 语法）。
        #[arg(long)]
        remote: bool,
        /// 可选限定远端搜索目录（省略时自动优先搜索 `All Mail`，否则回退 `INBOX`）。
        #[arg(long)]
        folder: Option<String>,
    },
    /// 查看本地 Outbox 发信队列状态。
    Outbox {
        /// 仅显示待处理记录（`queued`/`sending`/`sent`/可重试 `failed`）。
        #[arg(long)]
        pending_only: bool,
        /// 返回条数上限。
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },
}

/// 执行客户端子命令并将结果输出至 `stdout`。
///
/// 这里只做参数校验、转发请求和渲染输出，不包含任何邮件业务逻辑。
#[allow(clippy::too_many_lines)]
pub async fn execute(target: ClientTarget, json: bool, cmd: ClientCommand) -> Result<(), CliError> {
    let client = DaemonClient::from_target(target)?;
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
        ClientCommand::Rename { account, name } => {
            let req = Request::RenameAccount {
                account: AccountId::new(account)?,
                display_name: name,
            };
            print_response(&client.request(req).await?, json)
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
        ClientCommand::Download {
            account,
            folder,
            uid,
            part,
            out,
        } => {
            let resp = client
                .download_attachment(
                    &AccountId::new(account)?,
                    &FolderPath::new(folder)?,
                    MessageUid::new(uid)?,
                    &part,
                    &out,
                )
                .await?;
            print_response(&resp, json)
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
            let resolved_atts = resolve_cli_attachments(&client, attachments).await?;
            let msg = build_outgoing(to, cc, bcc, subject, body, html, resolved_atts, in_reply_to)?;
            let req = Request::SaveDraft {
                account: AccountId::new(account)?,
                folder: folder.map(FolderPath::new).transpose()?,
                replace_uid: None,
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
        ClientCommand::Send {
            account,
            idempotency_key,
            to,
            cc,
            bcc,
            subject,
            body,
            html,
            attachments,
            save_to,
        } => {
            let resolved_atts = resolve_cli_attachments(&client, attachments).await?;
            let mut msg = build_outgoing(to, cc, bcc, subject, body, html, resolved_atts, None)?;
            msg.save_to = save_to.map(FolderPath::new).transpose()?;
            let req = Request::SendMessage {
                account: AccountId::new(account)?,
                idempotency_key: IdempotencyKey::new(idempotency_key)?,
                message: Box::new(msg),
            };
            print_response(&client.request(req).await?, json)
        }
        ClientCommand::Reply {
            account,
            folder,
            uid,
            idempotency_key,
            body,
            all,
            quote,
            save_to,
        } => {
            let acc_id = AccountId::new(account)?;
            let self_email = lookup_account_email(&client, &acc_id).await?;
            let orig_resp = client
                .request(Request::ReadMessage {
                    account: acc_id.clone(),
                    folder: FolderPath::new(folder)?,
                    uid: MessageUid::new(uid)?,
                })
                .await?;
            let Response::Message(original) = orig_resp else {
                return Err(CliError::Local(MailError::Internal(
                    "unexpected response for read_message".to_owned(),
                )));
            };
            let mode = if all {
                ReplyMode::ReplyAll
            } else {
                ReplyMode::Reply
            };
            let mut msg = build_reply_message(&original, &self_email, mode, &body, None, quote);
            msg.save_to = save_to.map(FolderPath::new).transpose()?;
            let req = Request::SendMessage {
                account: acc_id,
                idempotency_key: IdempotencyKey::new(idempotency_key)?,
                message: Box::new(msg),
            };
            print_response(&client.request(req).await?, json)
        }
        ClientCommand::BulkSend {
            account,
            batch_id,
            recipients,
            subject,
            body,
            save_to,
        } => {
            let acc_id = AccountId::new(account)?;
            let raw =
                std::fs::read_to_string(&recipients).map_err(|err| MailError::InvalidInput {
                    field: "recipients",
                    reason: format!("failed to read `{}`: {err}", recipients.display()),
                })?;
            let parsed: Vec<BulkRecipient> =
                serde_json::from_str(&raw).map_err(mail_protocol::CodecError::from)?;
            let save_folder = save_to.map(FolderPath::new).transpose()?;
            let items =
                expand_mail_merge(&batch_id, &subject, &body, &parsed, save_folder.as_ref())?;
            for item in items {
                let req = Request::SendMessage {
                    account: acc_id.clone(),
                    idempotency_key: item.idempotency_key,
                    message: Box::new(item.message),
                };
                print_response(&client.request(req).await?, json)?;
            }
            Ok(())
        }
        ClientCommand::Search {
            account,
            query,
            limit,
            remote,
            folder,
        } => {
            let req = Request::SearchMessages {
                account: AccountId::new(account)?,
                query,
                limit,
                remote,
                folder: folder.map(FolderPath::new).transpose()?,
            };
            print_response(&client.request(req).await?, json)
        }
        ClientCommand::Outbox {
            pending_only,
            limit,
        } => {
            let req = Request::ListOutbox {
                pending_only,
                limit,
            };
            print_response(&client.request(req).await?, json)
        }
    }
}

/// 从 Daemon 查询指定账号的主邮箱地址（供 `reply` 剔除自身地址）。
async fn lookup_account_email(
    client: &DaemonClient,
    account: &AccountId,
) -> Result<EmailAddress, CliError> {
    let Response::Accounts(list) = client.request(Request::ListAccounts).await? else {
        return Err(CliError::Local(MailError::Internal(
            "unexpected response for list_accounts".to_owned(),
        )));
    };
    list.into_iter()
        .find(|a| &a.id == account)
        .map(|a| a.email)
        .ok_or_else(|| CliError::Local(MailError::AccountNotFound(account.clone())))
}

/// 将 CLI 原始参数校验并组装为强类型 [`OutgoingMessage`]。
async fn resolve_cli_attachments(
    client: &DaemonClient,
    paths: Vec<PathBuf>,
) -> Result<Vec<AttachmentInput>, CliError> {
    let mut out = Vec::with_capacity(paths.len());
    for path in paths {
        if client.is_http() {
            out.push(client.upload_attachment(&path).await?);
        } else {
            out.push(AttachmentInput {
                path,
                upload_id: None,
                filename: None,
                content_type: None,
            });
        }
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn build_outgoing(
    to: Vec<String>,
    cc: Vec<String>,
    bcc: Vec<String>,
    subject: String,
    text_body: Option<String>,
    html_body: Option<String>,
    attachments: Vec<AttachmentInput>,
    in_reply_to: Option<String>,
) -> Result<OutgoingMessage, MailError> {
    let parse_list = |list: Vec<String>| -> Result<Vec<EmailAddress>, MailError> {
        list.into_iter().map(EmailAddress::address_only).collect()
    };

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
#[allow(clippy::too_many_lines)]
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
                if f.name == f.path.as_str() {
                    writeln!(stdout, "{}  ({:?})", f.path, f.special_use)?;
                } else {
                    writeln!(stdout, "{}  [{}]  ({:?})", f.path, f.name, f.special_use)?;
                }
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
            if !detail.attachments.is_empty() {
                writeln!(stdout, "Attachments:")?;
                for att in &detail.attachments {
                    writeln!(
                        stdout,
                        "  [{}] {} ({}, {} bytes)",
                        att.part_id, att.filename, att.content_type, att.size_bytes
                    )?;
                }
            }
            writeln!(stdout)?;
            if let Some(body) = &detail.text_body {
                writeln!(stdout, "{body}")?;
            }
        }
        Response::AttachmentSaved {
            path,
            filename,
            content_type,
            size_bytes,
        } => {
            writeln!(
                stdout,
                "saved attachment `{filename}` ({content_type}, {size_bytes} bytes) -> {}",
                path.display()
            )?;
        }
        Response::DraftSaved { folder, uid } => {
            writeln!(stdout, "draft saved to {folder} (uid={uid})")?;
        }
        Response::MessageMoved { from, to, new_uid } => {
            writeln!(stdout, "moved {from} -> {to} (new_uid={new_uid:?})")?;
        }
        Response::FlagsUpdated { folder, uid } => {
            writeln!(stdout, "flags updated: {folder} uid={uid}")?;
        }
        Response::MessageDeleted { folder, uid } => {
            writeln!(stdout, "deleted: {folder} uid={uid}")?;
        }
        Response::SendQueued {
            outbox_id,
            idempotency_key,
            status,
        } => {
            writeln!(
                stdout,
                "queued outbox_id={outbox_id} key={idempotency_key} status={status:?}"
            )?;
        }
        Response::Outbox(items) => {
            for item in items {
                writeln!(
                    stdout,
                    "#{} [{}] {:?} (attempts={}) key={} subject={}",
                    item.id,
                    item.account,
                    item.status,
                    item.attempts,
                    item.idempotency_key,
                    item.subject
                )?;
            }
        }
        Response::AccountSaved(acc) => {
            writeln!(
                stdout,
                "account saved: {} ({} <{}>)",
                acc.id, acc.display_name, acc.email
            )?;
        }
        Response::AccountDeleted { account } => {
            writeln!(stdout, "account deleted: {account}")?;
        }
        other @ Response::WatchStarted { .. } => {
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
