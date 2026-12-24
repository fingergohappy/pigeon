//! Pigeon 原生异步 IMAP 客户端（纯 `rustls`，零 OpenSSL，支持 RFC 6154 与标准草稿）。

pub mod client;
pub mod config;
pub mod draft;
pub mod parser;
pub mod special_use;
pub mod utf7;

pub use client::{ImapAuth, ImapBackend, build_imap_search_query};
pub use config::{ImapConfig, ImapSecurity};
pub use draft::build_raw_draft;
pub use parser::{
    extract_attachment_from_raw, map_imap_flag, parse_header_summary, parse_raw_message,
};
pub use special_use::{detect_special_use, find_drafts_folder, find_sent_folder};
pub use utf7::decode_modified_utf7;

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use async_imap::types::NameAttribute;
    use mail_core::{
        AttachmentInput, EmailAddress, Folder, FolderPath, MessageFlag, MessageId, MessageUid,
        OutgoingMessage, SpecialUse,
    };

    use super::*;

    #[test]
    fn special_use_detects_rfc6154_and_finds_drafts_folder() {
        assert_eq!(
            detect_special_use(&[NameAttribute::Drafts], "[Gmail]/Drafts"),
            Some(SpecialUse::Drafts)
        );
        assert_eq!(
            detect_special_use(&[NameAttribute::Sent], "Sent Items"),
            Some(SpecialUse::Sent)
        );
        assert_eq!(detect_special_use(&[], "inbox"), Some(SpecialUse::Inbox));

        let folders = vec![
            Folder {
                path: FolderPath::new("INBOX").unwrap(),
                name: "INBOX".to_owned(),
                special_use: Some(SpecialUse::Inbox),
                delimiter: Some('/'),
                selectable: true,
                unread_count: None,
                total_count: None,
            },
            Folder {
                path: FolderPath::new("[Gmail]/Drafts").unwrap(),
                name: "Drafts".to_owned(),
                special_use: Some(SpecialUse::Drafts),
                delimiter: Some('/'),
                selectable: true,
                unread_count: None,
                total_count: None,
            },
        ];
        assert_eq!(
            find_drafts_folder(&folders),
            Some(FolderPath::new("[Gmail]/Drafts").unwrap())
        );

        // 无 RFC 6154 属性时应能通过名称（含 Modified UTF-7 解码后的显示名）回退找到草稿箱与已发送箱。
        let fallback_only = vec![
            Folder {
                path: FolderPath::new("&g0l6P3ux-").unwrap(),
                name: decode_modified_utf7("&g0l6P3ux-"),
                special_use: None,
                delimiter: Some('/'),
                selectable: true,
                unread_count: None,
                total_count: None,
            },
            Folder {
                path: FolderPath::new("&XfJT0ZAB-").unwrap(),
                name: decode_modified_utf7("&XfJT0ZAB-"),
                special_use: None,
                delimiter: Some('/'),
                selectable: true,
                unread_count: None,
                total_count: None,
            },
        ];
        assert_eq!(
            find_drafts_folder(&fallback_only),
            Some(FolderPath::new("&g0l6P3ux-").unwrap())
        );
        assert_eq!(
            find_sent_folder(&fallback_only),
            Some(FolderPath::new("&XfJT0ZAB-").unwrap())
        );
    }

    #[test]
    fn draft_builder_and_parser_roundtrip_with_chinese_subject_html_and_attachment() {
        let tmp_path = PathBuf::from(format!("/tmp/pigeon-imap-att-{}.txt", std::process::id()));
        fs::write(&tmp_path, b"hello attachment content").unwrap();

        let from = EmailAddress::new(Some("基米".to_owned()), "alice@example.com").unwrap();
        let to = EmailAddress::address_only("bob@example.com").unwrap();
        let msg = OutgoingMessage {
            from: None,
            to: vec![to],
            cc: vec![],
            bcc: vec![],
            subject: "测试中文主题 Draft".to_owned(),
            text_body: Some("纯文本正文内容".to_owned()),
            html_body: Some("<p>HTML 正文内容</p>".to_owned()),
            in_reply_to: Some(MessageId::new("<parent@example.com>").unwrap()),
            references: vec![
                MessageId::new("<root@example.com>").unwrap(),
                MessageId::new("<parent@example.com>").unwrap(),
            ],
            attachments: vec![AttachmentInput {
                path: tmp_path.clone(),
                upload_id: None,
                filename: Some("note.txt".to_owned()),
                content_type: Some("text/plain".to_owned()),
            }],
            save_to: None,
        };

        let raw = build_raw_draft(&from, &msg).unwrap();
        let _ = fs::remove_file(&tmp_path);

        let parsed = parse_raw_message(
            &FolderPath::new("Drafts").unwrap(),
            MessageUid::new(12).unwrap(),
            vec![MessageFlag::Draft, MessageFlag::Seen],
            u64::try_from(raw.len()).unwrap(),
            &raw,
        )
        .unwrap();

        assert_eq!(parsed.summary.subject, "测试中文主题 Draft");
        assert_eq!(parsed.summary.from[0].address(), "alice@example.com");
        assert_eq!(parsed.summary.to[0].address(), "bob@example.com");
        assert!(parsed.text_body.unwrap().contains("纯文本正文内容"));
        assert!(parsed.html_body.unwrap().contains("HTML 正文内容"));
        assert_eq!(
            parsed.in_reply_to,
            Some(MessageId::new("<parent@example.com>").unwrap())
        );
        assert_eq!(parsed.references.len(), 2);
        assert!(parsed.summary.has_attachments);
        assert_eq!(parsed.attachments[0].filename, "note.txt");
    }

    #[test]
    fn parser_handles_minimal_and_threaded_messages() {
        let raw = b"From: bob@example.com\r\nTo: alice@example.com\r\nSubject: Re: Hi\r\nMessage-ID: <m2@example.com>\r\nIn-Reply-To: <m1@example.com>\r\n\r\nSimple reply body";
        let detail = parse_raw_message(
            &FolderPath::new("INBOX").unwrap(),
            MessageUid::new(5).unwrap(),
            vec![MessageFlag::Seen],
            u64::try_from(raw.len()).unwrap(),
            raw,
        )
        .unwrap();

        assert_eq!(detail.summary.subject, "Re: Hi");
        assert_eq!(
            detail.summary.message_id,
            Some(MessageId::new("<m2@example.com>").unwrap())
        );
        assert_eq!(
            detail.in_reply_to,
            Some(MessageId::new("<m1@example.com>").unwrap())
        );
        assert_eq!(detail.summary.preview.as_deref(), Some("Simple reply body"));
        assert!(!detail.summary.has_attachments);
    }

    #[test]
    fn header_summary_detects_attachments_only_for_multipart_mixed() {
        let folder = FolderPath::new("INBOX").unwrap();
        let uid = MessageUid::new(9).unwrap();

        let alt_hdr = b"From: google@example.com\r\nSubject: Alert\r\nContent-Type: multipart/alternative; boundary=\"abc\"\r\n\r\n";
        let rel_hdr = b"From: google@example.com\r\nSubject: Inline\r\nContent-Type: multipart/related; boundary=\"abc\"\r\n\r\n";
        let mix_hdr = b"From: bob@example.com\r\nSubject: File\r\nContent-Type: multipart/mixed; boundary=\"abc\"\r\n\r\n";

        assert!(
            !parse_header_summary(&folder, uid, vec![], 100, alt_hdr)
                .unwrap()
                .has_attachments
        );
        assert!(
            !parse_header_summary(&folder, uid, vec![], 100, rel_hdr)
                .unwrap()
                .has_attachments
        );
        assert!(
            parse_header_summary(&folder, uid, vec![], 100, mix_hdr)
                .unwrap()
                .has_attachments
        );
    }

    #[test]
    fn builds_safe_imap_and_gmail_x_gm_raw_search_queries() {
        assert_eq!(
            build_imap_search_query("from:thunes", true, true),
            "X-GM-RAW \"from:thunes\""
        );
        assert_eq!(
            build_imap_search_query("say \"hi\"\r\nfoo", false, false),
            "TEXT \"say \\\"hi\\\"  foo\""
        );
        let cjk = "安全提醒";
        assert_eq!(
            build_imap_search_query(cjk, true, true),
            format!("CHARSET UTF-8 X-GM-RAW {{{}+}}\r\n{cjk}", cjk.len())
        );
        assert_eq!(
            build_imap_search_query(cjk, false, false),
            "CHARSET UTF-8 TEXT \"安全提醒\""
        );
    }

    #[test]
    fn extract_attachment_from_raw_supports_utf8_and_missing_part() {
        let tmp_path = PathBuf::from(format!(
            "/tmp/pigeon-imap-extract-{}.txt",
            std::process::id()
        ));
        let payload = b"invoice pdf payload bytes 123";
        fs::write(&tmp_path, payload).unwrap();

        let from = EmailAddress::address_only("alice@example.com").unwrap();
        let msg = OutgoingMessage {
            from: None,
            to: vec![EmailAddress::address_only("bob@example.com").unwrap()],
            cc: vec![],
            bcc: vec![],
            subject: "带附件邮件".to_owned(),
            text_body: Some("请查收附件".to_owned()),
            html_body: None,
            in_reply_to: None,
            references: vec![],
            attachments: vec![AttachmentInput {
                path: tmp_path.clone(),
                upload_id: None,
                filename: Some("发票-2026.txt".to_owned()),
                content_type: Some("text/plain".to_owned()),
            }],
            save_to: None,
        };
        let raw = build_raw_draft(&from, &msg).unwrap();
        let _ = fs::remove_file(&tmp_path);

        let folder = FolderPath::new("INBOX").unwrap();
        let uid = MessageUid::new(99).unwrap();

        let extracted = extract_attachment_from_raw(&folder, uid, "1", &raw).unwrap();
        assert_eq!(extracted.meta.part_id, "1");
        assert_eq!(extracted.meta.filename, "发票-2026.txt");
        assert_eq!(extracted.meta.content_type, "text/plain");
        assert_eq!(
            extracted.meta.size_bytes,
            u64::try_from(payload.len()).unwrap()
        );
        assert_eq!(extracted.bytes, payload);

        let err = extract_attachment_from_raw(&folder, uid, "2", &raw).unwrap_err();
        assert!(matches!(
            err,
            mail_core::MailError::InvalidInput {
                field: "part_id",
                ..
            }
        ));
    }
}
