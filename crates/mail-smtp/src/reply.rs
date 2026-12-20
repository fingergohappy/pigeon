//! 完整线程回复构造器（延续 `Message-ID` / `In-Reply-To` / `References` 与引用正文）。

use std::collections::HashSet;

use mail_core::{EmailAddress, MessageDetail, MessageId, OutgoingMessage};

/// 回复模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyMode {
    /// 仅回复发件人。
    Reply,
    /// 全部回复（自动合并原 `To`/`Cc` 并剔除自身地址与重复地址）。
    ReplyAll,
}

/// 基于原邮件构造一封延续线程的 [`OutgoingMessage`]。
///
/// - 自动设置 `In-Reply-To` 为原邮件 `Message-ID`；
/// - 自动把原邮件 `References` 与 `Message-ID` 去重拼接，保证 Apple Mail / Gmail / Outlook 归入同一会话；
/// - `ReplyAll` 模式自动剔除 `self_email`（大小写不敏感匹配）避免自己抄送自己；
/// - `Re: ` 前缀不重复叠加；
/// - `quote = true` 时在正文末尾附加 `> ` 引用块。
#[must_use]
pub fn build_reply_message(
    original: &MessageDetail,
    self_email: &EmailAddress,
    mode: ReplyMode,
    text_body: &str,
    html_body: Option<String>,
    quote: bool,
) -> OutgoingMessage {
    let self_lower = self_email.address().to_ascii_lowercase();
    let mut seen = HashSet::new();
    seen.insert(self_lower);

    let mut to = Vec::new();
    for addr in &original.summary.from {
        push_unique(&mut to, &mut seen, addr);
    }
    // 若原邮件就是自己发出的（如在 `Sent` 目录里追发），则回退回复原收件人。
    if to.is_empty() {
        for addr in &original.summary.to {
            push_unique(&mut to, &mut seen, addr);
        }
    }

    let mut cc = Vec::new();
    if mode == ReplyMode::ReplyAll {
        for addr in original.summary.to.iter().chain(original.cc.iter()) {
            push_unique(&mut cc, &mut seen, addr);
        }
    }

    let subject = normalize_reply_subject(&original.summary.subject);
    let in_reply_to = original.summary.message_id.clone();
    let references = chain_references(&original.references, original.summary.message_id.as_ref());

    let final_text = if quote {
        Some(append_quoted_text(text_body, original))
    } else {
        Some(text_body.to_owned())
    };

    OutgoingMessage {
        from: Some(self_email.clone()),
        to,
        cc,
        bcc: Vec::new(),
        subject,
        text_body: final_text,
        html_body,
        in_reply_to,
        references,
        attachments: Vec::new(),
        save_to: None,
    }
}

/// 若邮箱地址尚未出现在去重集合中，则追加到目标列表（忽略大小写）。
fn push_unique(target: &mut Vec<EmailAddress>, seen: &mut HashSet<String>, addr: &EmailAddress) {
    let key = addr.address().to_ascii_lowercase();
    if seen.insert(key) {
        target.push(addr.clone());
    }
}

/// 若主题尚未以 `Re:`（忽略大小写）开头，则补齐前缀 `Re: `。
fn normalize_reply_subject(subject: &str) -> String {
    let trimmed = subject.trim();
    if trimmed.len() >= 3 && trimmed[..3].eq_ignore_ascii_case("re:") {
        trimmed.to_owned()
    } else if trimmed.is_empty() {
        "Re:".to_owned()
    } else {
        format!("Re: {trimmed}")
    }
}

/// 将原邮件的 `References` 列表与 `Message-ID` 依次拼接并去重，延续完整会话链。
fn chain_references(existing: &[MessageId], parent: Option<&MessageId>) -> Vec<MessageId> {
    let mut out = Vec::with_capacity(existing.len() + usize::from(parent.is_some()));
    for id in existing {
        if !out.contains(id) {
            out.push(id.clone());
        }
    }
    if let Some(pid) = parent
        && !out.contains(pid)
    {
        out.push(pid.clone());
    }
    out
}

/// 在用户回复正文下方追加标准 `> ` 引用原文。
fn append_quoted_text(body: &str, original: &MessageDetail) -> String {
    let sender = original
        .summary
        .from
        .first()
        .map_or_else(|| "unknown".to_owned(), ToString::to_string);
    let source = original.text_body.as_deref().unwrap_or_default();
    let quoted = source
        .lines()
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!("{body}\n\nOn {sender} wrote:\n{quoted}")
}
