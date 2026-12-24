//! 基于 `mail-parser` 的 RFC 5322 / MIME 邮件解析与 IMAP Flag 映射。

use async_imap::types::Flag;
use mail_core::{
    AttachmentData, AttachmentMeta, EmailAddress, FolderPath, MailError, MessageDetail,
    MessageFlag, MessageId, MessageSummary, MessageUid,
};
use mail_parser::{AddressList, MessageParser, TextList};
use time::OffsetDateTime;

/// 正文预览最大字符数。
const PREVIEW_MAX_CHARS: usize = 160;

/// 将 `async-imap` 的原始 Flag 映射为领域枚举 [`MessageFlag`]。
#[must_use]
#[allow(clippy::needless_pass_by_value)]
pub fn map_imap_flag(flag: Flag<'_>) -> MessageFlag {
    match flag {
        Flag::Seen => MessageFlag::Seen,
        Flag::Answered => MessageFlag::Answered,
        Flag::Flagged => MessageFlag::Flagged,
        Flag::Deleted => MessageFlag::Deleted,
        Flag::Draft => MessageFlag::Draft,
        Flag::Custom(other) => MessageFlag::Custom(other.to_string()),
        Flag::Recent => MessageFlag::Custom("\\Recent".to_owned()),
        Flag::MayCreate => MessageFlag::Custom("\\*".to_owned()),
    }
}

/// 解析原始 RFC 5322 / MIME 字节流为完整的 [`MessageDetail`]。
///
/// 对异常地址或缺失头信息做容错降级，确保单封格式不规范的邮件不会打崩整批同步。
pub fn parse_raw_message(
    folder: &FolderPath,
    uid: MessageUid,
    flags: Vec<MessageFlag>,
    size_bytes: u64,
    raw: &[u8],
) -> Result<MessageDetail, MailError> {
    let parsed = MessageParser::default()
        .parse(raw)
        .ok_or_else(|| MailError::ProtocolError {
            protocol: "imap",
            reason: format!("failed to parse MIME message uid={uid} in `{folder}`"),
        })?;

    let subject = parsed.subject().unwrap_or_default().to_owned();
    let from = extract_addresses(parsed.from());
    let to = extract_addresses(parsed.to());
    let cc = extract_addresses(parsed.cc());
    let date = parsed
        .date()
        .and_then(|dt| OffsetDateTime::from_unix_timestamp(dt.to_timestamp()).ok());

    let message_id = parsed.message_id().and_then(normalize_message_id);
    let in_reply_to = parsed.in_reply_to().and_then(extract_single_id);
    let references = parsed.references().map_or_default(extract_id_list);

    let text_body = parsed.body_text(0).map(std::borrow::Cow::into_owned);
    let html_body = parsed.body_html(0).map(std::borrow::Cow::into_owned);
    let preview = text_body.as_deref().and_then(make_preview);

    let mut attachments = Vec::new();
    for (idx, part) in parsed.attachments().enumerate() {
        let filename = part.attachment_name().unwrap_or("attachment").to_owned();
        let content_type = part.content_type().map_or_else(
            || "application/octet-stream".to_owned(),
            |ct| match ct.subtype() {
                Some(sub) => format!("{}/{}", ct.ctype(), sub),
                None => ct.ctype().to_owned(),
            },
        );
        let size = u64::try_from(part.decoded_len()).unwrap_or(u64::MAX);
        attachments.push(AttachmentMeta {
            filename,
            content_type,
            size_bytes: size,
            part_id: format!("{}", idx + 1),
        });
    }

    let has_attachments = !attachments.is_empty();
    let summary = MessageSummary {
        folder: folder.clone(),
        uid,
        message_id,
        subject,
        from,
        to,
        date,
        flags,
        has_attachments,
        size_bytes,
        preview,
    };

    Ok(MessageDetail {
        summary,
        cc,
        in_reply_to,
        references,
        text_body,
        html_body,
        attachments,
    })
}

/// 按 `part_id`（1-based 序号，与 [`parse_raw_message`] 一致）从原始 RFC 5322 报文中提取单个附件。
pub fn extract_attachment_from_raw(
    folder: &FolderPath,
    uid: MessageUid,
    part_id: &str,
    raw: &[u8],
) -> Result<AttachmentData, MailError> {
    let parsed = MessageParser::default()
        .parse(raw)
        .ok_or_else(|| MailError::ProtocolError {
            protocol: "imap",
            reason: format!("failed to parse MIME message uid={uid} in `{folder}`"),
        })?;

    for (idx, part) in parsed.attachments().enumerate() {
        let current_id = format!("{}", idx + 1);
        if current_id != part_id {
            continue;
        }
        let filename = part.attachment_name().unwrap_or("attachment").to_owned();
        let content_type = part.content_type().map_or_else(
            || "application/octet-stream".to_owned(),
            |ct| match ct.subtype() {
                Some(sub) => format!("{}/{}", ct.ctype(), sub),
                None => ct.ctype().to_owned(),
            },
        );
        let bytes = part.decoded().into_owned();
        let size_bytes = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        return Ok(AttachmentData {
            meta: AttachmentMeta {
                filename,
                content_type,
                size_bytes,
                part_id: current_id,
            },
            bytes,
        });
    }

    Err(MailError::InvalidInput {
        field: "part_id",
        reason: format!("attachment part `{part_id}` not found in uid={uid} of `{folder}`"),
    })
}

/// 仅从邮件头（`BODY.PEEK[HEADER]`）解析 [`MessageSummary`]。
///
/// 与 [`parse_raw_message`] 的区别：头信息不包含正文分片，不能依赖 `parsed.attachments()`
/// （否则 `multipart/related` 或 `multipart/alternative` 会被误判为带附件）；这里严格按顶层
/// `Content-Type: multipart/mixed` 推断是否存在附件。
pub fn parse_header_summary(
    folder: &FolderPath,
    uid: MessageUid,
    flags: Vec<MessageFlag>,
    size_bytes: u64,
    raw_header: &[u8],
) -> Result<MessageSummary, MailError> {
    let parsed =
        MessageParser::default()
            .parse(raw_header)
            .ok_or_else(|| MailError::ProtocolError {
                protocol: "imap",
                reason: format!("failed to parse header uid={uid} in `{folder}`"),
            })?;

    let subject = parsed.subject().unwrap_or_default().to_owned();
    let from = extract_addresses(parsed.from());
    let to = extract_addresses(parsed.to());
    let date = parsed
        .date()
        .and_then(|dt| OffsetDateTime::from_unix_timestamp(dt.to_timestamp()).ok());
    let message_id = parsed.message_id().and_then(normalize_message_id);
    let has_attachments = parsed.content_type().is_some_and(|ct| {
        ct.ctype().eq_ignore_ascii_case("multipart")
            && ct
                .subtype()
                .is_some_and(|sub| sub.eq_ignore_ascii_case("mixed"))
    });

    Ok(MessageSummary {
        folder: folder.clone(),
        uid,
        message_id,
        subject,
        from,
        to,
        date,
        flags,
        has_attachments,
        size_bytes,
        preview: None,
    })
}

/// 从 `mail-parser` 的 `AddressList` 容错提取 [`EmailAddress`] 列表（跳过格式异常项）。
fn extract_addresses(header: Option<AddressList<'_>>) -> Vec<EmailAddress> {
    let Some(list) = header else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for mailbox in list.mailboxes() {
        let Some(raw_addr) = mailbox.address() else {
            continue;
        };
        let name = mailbox.name().map(str::to_owned);
        if let Ok(validated) = EmailAddress::new(name, raw_addr) {
            out.push(validated);
        }
    }
    out
}

/// 把 `mail-parser` 返回的裸 `Message-ID` 统一补上尖括号 `<...>`。
fn normalize_message_id(raw: &str) -> Option<MessageId> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let wrapped = if trimmed.starts_with('<') && trimmed.ends_with('>') {
        trimmed.to_owned()
    } else {
        format!("<{trimmed}>")
    };
    MessageId::new(wrapped).ok()
}

/// 从单值/多值列表头（如 `In-Reply-To`）提取第一个合法 [`MessageId`]。
fn extract_single_id(list: TextList<'_>) -> Option<MessageId> {
    list.first().and_then(normalize_message_id)
}

/// 从列表头（如 `References`）提取全部合法 [`MessageId`]。
fn extract_id_list(list: TextList<'_>) -> Vec<MessageId> {
    list.iter()
        .flat_map(str::split_whitespace)
        .filter_map(normalize_message_id)
        .collect()
}

/// 压缩空白并截取前 [`PREVIEW_MAX_CHARS`] 个 Unicode 字符作为摘要预览。
fn make_preview(text: &str) -> Option<String> {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let mut iter = collapsed.chars();
    let snippet: String = iter.by_ref().take(PREVIEW_MAX_CHARS).collect();
    if iter.next().is_some() {
        Some(format!("{snippet}…"))
    } else {
        Some(snippet)
    }
}
