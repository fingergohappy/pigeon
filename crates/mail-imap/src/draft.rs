//! 标准 RFC 5322 / MIME 草稿构造器（支持中文主题、HTML 与本地附件）。
//!
//! 生成的字节流使用严格 CRLF (`\r\n`) 行尾，并直接交由 IMAP `APPEND`
//! 以 `(\Draft \Seen)` 标记原位写入服务器草稿箱，确保 Apple Mail / Outlook / Gmail 打开即可继续编辑。

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use mail_core::{AttachmentInput, EmailAddress, MailError, OutgoingMessage};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc2822;

/// 构造一封完整的 RFC 5322 / MIME 草稿字节流。
pub fn build_raw_draft(
    default_from: &EmailAddress,
    msg: &OutgoingMessage,
) -> Result<Vec<u8>, MailError> {
    let from = msg.from.as_ref().unwrap_or(default_from);
    let mut out = String::new();

    push_header(&mut out, "From", &format_address(from));
    if !msg.to.is_empty() {
        push_header(&mut out, "To", &format_address_list(&msg.to));
    }
    if !msg.cc.is_empty() {
        push_header(&mut out, "Cc", &format_address_list(&msg.cc));
    }
    // 草稿箱中保留 Bcc 便于后续打开编辑；真正 SMTP 发送时会由传输层剔除 Bcc 头。
    if !msg.bcc.is_empty() {
        push_header(&mut out, "Bcc", &format_address_list(&msg.bcc));
    }
    push_header(&mut out, "Subject", &encode_header_value(&msg.subject));

    let date = OffsetDateTime::now_utc()
        .format(&Rfc2822)
        .map_err(|err| MailError::Internal(format!("failed to format RFC2822 date: {err}")))?;
    push_header(&mut out, "Date", &date);

    let msg_id = generate_message_id(from.address());
    push_header(&mut out, "Message-ID", &msg_id);
    if let Some(reply_to) = &msg.in_reply_to {
        push_header(&mut out, "In-Reply-To", reply_to.as_str());
    }
    if !msg.references.is_empty() {
        let joined = msg
            .references
            .iter()
            .map(mail_core::MessageId::as_str)
            .collect::<Vec<_>>()
            .join(" ");
        push_header(&mut out, "References", &joined);
    }
    push_header(&mut out, "MIME-Version", "1.0");

    let text = msg.text_body.as_deref().unwrap_or("");
    let html = msg.html_body.as_deref();

    if msg.attachments.is_empty() {
        write_body_entity(&mut out, text, html);
    } else {
        // 含附件时使用 `multipart/mixed` 外层容器包裹正文与全部附件。
        let mixed_boundary = generate_boundary("mixed");
        push_header(
            &mut out,
            "Content-Type",
            &format!("multipart/mixed; boundary=\"{mixed_boundary}\""),
        );
        out.push_str("\r\n");

        let _ = write!(out, "--{mixed_boundary}\r\n");
        write_body_entity(&mut out, text, html);
        out.push_str("\r\n");

        for att in &msg.attachments {
            let _ = write!(out, "--{mixed_boundary}\r\n");
            write_attachment_part(&mut out, att)?;
            out.push_str("\r\n");
        }
        let _ = write!(out, "--{mixed_boundary}--\r\n");
    }

    Ok(out.into_bytes())
}

/// 写入正文 MIME 实体：纯文本、纯 HTML 或 `multipart/alternative`。
fn write_body_entity(out: &mut String, text: &str, html: Option<&str>) {
    match html {
        Some(html_body) => {
            let alt_boundary = generate_boundary("alt");
            push_header(
                out,
                "Content-Type",
                &format!("multipart/alternative; boundary=\"{alt_boundary}\""),
            );
            out.push_str("\r\n");

            let _ = write!(out, "--{alt_boundary}\r\n");
            write_base64_text_part(out, "text/plain; charset=UTF-8", text);
            out.push_str("\r\n");

            let _ = write!(out, "--{alt_boundary}\r\n");
            write_base64_text_part(out, "text/html; charset=UTF-8", html_body);
            out.push_str("\r\n");

            let _ = write!(out, "--{alt_boundary}--\r\n");
        }
        None => write_base64_text_part(out, "text/plain; charset=UTF-8", text),
    }
}

/// 用 Base64（76 字符换行）写入 UTF-8 文本部分，避免中文折行损坏或长行超 RFC 限制。
fn write_base64_text_part(out: &mut String, content_type: &str, body: &str) {
    push_header(out, "Content-Type", content_type);
    push_header(out, "Content-Transfer-Encoding", "base64");
    out.push_str("\r\n");
    push_wrapped_base64(out, body.as_bytes());
}

/// 读取本地附件文件并写入 Base64 编码的 `attachment` MIME 分段。
fn write_attachment_part(out: &mut String, att: &AttachmentInput) -> Result<(), MailError> {
    let bytes = fs::read(&att.path).map_err(|err| MailError::InvalidInput {
        field: "attachment.path",
        reason: format!("failed to read `{}`: {err}", att.path.display()),
    })?;
    let filename = att.filename.clone().unwrap_or_else(|| {
        att.path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("attachment")
            .to_owned()
    });
    let safe_name = sanitize_filename(&filename);
    let encoded_name = encode_header_value(&safe_name);
    let content_type = att
        .content_type
        .clone()
        .unwrap_or_else(|| guess_mime_type(&att.path).to_owned());

    push_header(
        out,
        "Content-Type",
        &format!("{content_type}; name=\"{encoded_name}\""),
    );
    push_header(out, "Content-Transfer-Encoding", "base64");
    push_header(
        out,
        "Content-Disposition",
        &format!("attachment; filename=\"{encoded_name}\""),
    );
    out.push_str("\r\n");
    push_wrapped_base64(out, &bytes);
    Ok(())
}

/// 将任意字节流 Base64 编码，按 RFC 2045 每 76 字符插入一次 CRLF。
fn push_wrapped_base64(out: &mut String, data: &[u8]) {
    let encoded = BASE64.encode(data);
    for chunk in encoded.as_bytes().chunks(76) {
        if let Ok(line) = std::str::from_utf8(chunk) {
            out.push_str(line);
            out.push_str("\r\n");
        }
    }
}

/// 写入单条 RFC 5322 邮件头（统一 CRLF 结尾）。
fn push_header(out: &mut String, name: &str, value: &str) {
    out.push_str(name);
    out.push_str(": ");
    out.push_str(value);
    out.push_str("\r\n");
}

/// 若文本含非 ASCII 字符（如中文），使用 RFC 2047 `=?UTF-8?B?...?=` 编码。
fn encode_header_value(raw: &str) -> String {
    if raw.is_ascii() {
        raw.replace(['\r', '\n'], " ")
    } else {
        format!("=?UTF-8?B?{}?=", BASE64.encode(raw.as_bytes()))
    }
}

/// 格式化单个邮箱地址，必要时对非 ASCII 显示名做 RFC 2047 编码。
fn format_address(addr: &EmailAddress) -> String {
    match addr.name() {
        Some(name) => format!("{} <{}>", encode_header_value(name), addr.address()),
        None => addr.address().to_owned(),
    }
}

/// 将多个邮箱地址以 `, ` 拼接。
fn format_address_list(list: &[EmailAddress]) -> String {
    list.iter()
        .map(format_address)
        .collect::<Vec<_>>()
        .join(", ")
}

/// 去掉附件名里的引号与控制字符，防止破坏 MIME 头结构。
fn sanitize_filename(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, '"' | '\\' | '\r' | '\n' | '\0'))
        .collect()
}

/// 根据文件扩展名给出常见 MIME 类型（未命中时回退 `application/octet-stream`）。
fn guess_mime_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("txt" | "log" | "md") => "text/plain",
        Some("html" | "htm") => "text/html",
        Some("json") => "application/json",
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("zip") => "application/zip",
        _ => "application/octet-stream",
    }
}

/// 生成进程内唯一的 MIME Boundary。
fn generate_boundary(tag: &str) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let ts = OffsetDateTime::now_utc().unix_timestamp_nanos();
    format!("pigeon-{tag}-{ts}-{n}")
}

/// 生成合规的 RFC 5322 `Message-ID`。
fn generate_message_id(from_addr: &str) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let ts = OffsetDateTime::now_utc().unix_timestamp_nanos();
    let domain = from_addr.split('@').nth(1).unwrap_or("localhost");
    format!("<pigeon.{ts}.{n}@{domain}>")
}
