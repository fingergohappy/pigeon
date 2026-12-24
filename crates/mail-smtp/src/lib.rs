//! Pigeon 原生异步 SMTP 客户端、线程回复构造器与群发模板展开。

pub mod client;
pub mod config;
pub mod merge;
pub mod reply;

pub use client::{SmtpAuth, SmtpSender, build_lettre_message};
pub use config::{SmtpAuthMethod, SmtpConfig, SmtpCredential, SmtpSecurity};
pub use merge::{BulkRecipient, ExpandedBulkItem, expand_mail_merge, render_template};
pub use reply::{ReplyMode, build_reply_message};

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::PathBuf;

    use mail_core::{
        AttachmentInput, EmailAddress, FolderPath, MessageDetail, MessageId, MessageSummary,
        MessageUid, OutgoingMessage,
    };

    use super::*;

    #[test]
    fn reply_all_deduplicates_strips_self_and_chains_references() {
        let me = EmailAddress::address_only("alice@example.com").unwrap();
        let bob = EmailAddress::address_only("bob@example.com").unwrap();
        let carol = EmailAddress::address_only("carol@example.com").unwrap();

        let original = MessageDetail {
            summary: MessageSummary {
                folder: FolderPath::new("INBOX").unwrap(),
                uid: MessageUid::new(1).unwrap(),
                message_id: Some(MessageId::new("<m2@example.com>").unwrap()),
                subject: "Project Update".to_owned(),
                from: vec![bob.clone()],
                to: vec![me.clone(), carol.clone()],
                date: None,
                flags: vec![],
                has_attachments: false,
                size_bytes: 120,
                preview: None,
            },
            cc: vec![carol.clone(), me.clone()],
            in_reply_to: Some(MessageId::new("<m1@example.com>").unwrap()),
            references: vec![MessageId::new("<m1@example.com>").unwrap()],
            text_body: Some("line1\nline2".to_owned()),
            html_body: None,
            attachments: vec![],
        };

        let reply = build_reply_message(&original, &me, ReplyMode::ReplyAll, "Got it!", None, true);
        assert_eq!(reply.subject, "Re: Project Update");
        assert_eq!(reply.to, vec![bob]);
        assert_eq!(reply.cc, vec![carol]);
        assert_eq!(
            reply.in_reply_to,
            Some(MessageId::new("<m2@example.com>").unwrap())
        );
        assert_eq!(reply.references.len(), 2);
        assert!(reply.text_body.unwrap().contains("> line1\n> line2"));
    }

    #[test]
    fn mail_merge_renders_templates_and_generates_deterministic_keys() {
        let mut vars = BTreeMap::new();
        vars.insert("name".to_owned(), "Bob".to_owned());
        let recipients = vec![BulkRecipient {
            email: EmailAddress::address_only("Bob@Example.com").unwrap(),
            vars,
        }];

        let expanded = expand_mail_merge(
            "batch-42",
            "Hi {{name}}",
            "Welcome, {{name}}!",
            &recipients,
            None,
        )
        .unwrap();
        assert_eq!(expanded.len(), 1);
        assert_eq!(
            expanded[0].idempotency_key.as_str(),
            "batch-42:0:bob@example.com"
        );
        assert_eq!(expanded[0].message.subject, "Hi Bob");
        assert_eq!(
            expanded[0].message.text_body.as_deref(),
            Some("Welcome, Bob!")
        );
    }

    #[test]
    fn smtp_message_builder_handles_utf8_threads_and_attachments() {
        let att_path = PathBuf::from(format!("/tmp/pigeon-smtp-att-{}.txt", std::process::id()));
        fs::write(&att_path, b"attachment body").unwrap();

        let from = EmailAddress::new(Some("基米".to_owned()), "alice@example.com").unwrap();
        let msg = OutgoingMessage {
            from: None,
            to: vec![EmailAddress::address_only("bob@example.com").unwrap()],
            cc: vec![],
            bcc: vec![],
            subject: "测试 SMTP 发信".to_owned(),
            text_body: Some("纯文本内容".to_owned()),
            html_body: Some("<p>HTML 内容</p>".to_owned()),
            in_reply_to: Some(MessageId::new("<parent@example.com>").unwrap()),
            references: vec![MessageId::new("<root@example.com>").unwrap()],
            attachments: vec![AttachmentInput {
                path: att_path.clone(),
                upload_id: None,
                filename: Some("demo.txt".to_owned()),
                content_type: Some("text/plain".to_owned()),
            }],
            save_to: None,
        };

        let built = build_lettre_message(&from, &msg).unwrap();
        let _ = fs::remove_file(&att_path);
        let raw = String::from_utf8(built.formatted()).unwrap();
        assert!(raw.contains("In-Reply-To: <parent@example.com>"));
        assert!(raw.contains("References: <root@example.com>"));
        assert!(raw.contains("demo.txt"));
    }

    #[tokio::test]
    async fn smtp_sender_queries_dynamic_token_provider_on_each_call() {
        use std::future::Future;
        use std::pin::Pin;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use mail_core::{AccessTokenProvider, MailError, SecretValue};

        struct CountingProvider(AtomicUsize);

        impl AccessTokenProvider for CountingProvider {
            fn get_access_token(
                &self,
            ) -> Pin<Box<dyn Future<Output = Result<SecretValue, MailError>> + Send + '_>>
            {
                let n = self.0.fetch_add(1, Ordering::SeqCst) + 1;
                Box::pin(async move { Ok(SecretValue::new(format!("tok-{n}"))) })
            }
        }

        let provider = Arc::new(CountingProvider(AtomicUsize::new(0)));
        let cfg = SmtpConfig {
            host: "smtp.example.com".to_owned(),
            port: 465,
            username: "alice@example.com".to_owned(),
            email: EmailAddress::address_only("alice@example.com").unwrap(),
            security: SmtpSecurity::ImplicitTls,
            auth_method: SmtpAuthMethod::XOAuth2,
            rate_limit_ms: 0,
            connect_timeout_secs: 5,
            proxy: None,
        };
        let sender = SmtpSender::new_with_xoauth2_provider(cfg, provider);
        assert_eq!(sender.resolve_token().await.unwrap().expose(), "tok-1");
        assert_eq!(sender.resolve_token().await.unwrap().expose(), "tok-2");
    }
}
