//! Pigeon 本地存储引擎：SQLite (WAL + FTS5 全文检索)、版本化迁移、同步游标与 Outbox 状态机。

use std::env;
use std::path::PathBuf;

pub mod async_store;
pub mod migrations;
pub mod outbox;
pub mod store;

pub use async_store::AsyncMailStore;
pub use migrations::LATEST_SCHEMA_VERSION;
pub use outbox::{OutboxRecord, validate_transition};
pub use store::MailStore;

/// 解析默认的本地 SQLite 数据库路径。
///
/// 优先级：`PIGEON_DB` → `$XDG_DATA_HOME/pigeon/pigeon.db`
/// → `$HOME/.pigeon/pigeon.db` → `%USERPROFILE%\.pigeon\pigeon.db` → 临时目录。
#[must_use]
pub fn default_db_path() -> PathBuf {
    if let Some(explicit) = env::var_os("PIGEON_DB").filter(|v| !v.is_empty()) {
        return PathBuf::from(explicit);
    }
    if let Some(data_home) = env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(data_home).join("pigeon").join("pigeon.db");
    }
    if let Some(home) = env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
    {
        return PathBuf::from(home).join(".pigeon").join("pigeon.db");
    }
    env::temp_dir().join("pigeon.db")
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::{AtomicU32, Ordering};

    use mail_core::{
        AccountId, AccountSummary, EmailAddress, Folder, FolderPath, IdempotencyKey, MailError,
        MessageDetail, MessageFlag, MessageId, MessageSummary, MessageUid, ModSeq, OutboxStatus,
        OutgoingMessage, ProtocolKind, SpecialUse, SyncCursor, UidValidity,
    };
    use time::OffsetDateTime;

    use super::*;

    fn temp_db_path(label: &str) -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(1);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        PathBuf::from(format!("/tmp/pigeon-store-t-{pid}-{n}-{label}.db"))
    }

    fn sample_account(id: &str) -> AccountSummary {
        AccountSummary {
            id: AccountId::new(id).unwrap(),
            display_name: "Work Mail".to_owned(),
            email: EmailAddress::new(Some("Alice".to_owned()), "alice@example.com").unwrap(),
            protocol: ProtocolKind::ImapSmtp,
        }
    }

    fn sample_folder(path: &str, special_use: Option<SpecialUse>) -> Folder {
        Folder {
            path: FolderPath::new(path).unwrap(),
            name: path.to_owned(),
            special_use,
            delimiter: Some('/'),
            selectable: true,
            unread_count: Some(1),
            total_count: Some(2),
        }
    }

    fn sample_message(uid: u32, subject: &str, text_body: &str) -> MessageDetail {
        let ts = OffsetDateTime::from_unix_timestamp(1_760_000_000).unwrap();
        MessageDetail {
            summary: MessageSummary {
                folder: FolderPath::new("INBOX").unwrap(),
                uid: MessageUid::new(uid).unwrap(),
                message_id: Some(MessageId::new(format!("<msg-{uid}@example.com>")).unwrap()),
                subject: subject.to_owned(),
                from: vec![EmailAddress::address_only("sender@example.com").unwrap()],
                to: vec![EmailAddress::address_only("alice@example.com").unwrap()],
                date: Some(ts),
                flags: vec![MessageFlag::Seen],
                has_attachments: false,
                size_bytes: 512,
                preview: Some(text_body.to_owned()),
            },
            cc: vec![],
            in_reply_to: None,
            references: vec![],
            text_body: Some(text_body.to_owned()),
            html_body: None,
            attachments: vec![],
        }
    }

    fn sample_outgoing(subject: &str) -> OutgoingMessage {
        OutgoingMessage {
            from: None,
            to: vec![EmailAddress::address_only("bob@example.com").unwrap()],
            cc: vec![],
            bcc: vec![],
            subject: subject.to_owned(),
            text_body: Some("hello from pigeon".to_owned()),
            html_body: None,
            in_reply_to: None,
            references: vec![],
            attachments: vec![],
            save_to: None,
        }
    }

    #[test]
    fn file_store_enables_wal_and_migrations_are_idempotent() {
        let db = temp_db_path("wal");
        let _ = fs::remove_file(&db);

        let store = MailStore::open(&db).unwrap();
        assert_eq!(store.schema_version().unwrap(), LATEST_SCHEMA_VERSION);
        assert_eq!(store.journal_mode().unwrap().to_lowercase(), "wal");
        drop(store);

        // 二次打开同一个文件应保持版本号不变且不报错（幂等迁移）。
        let reopened = MailStore::open(&db).unwrap();
        assert_eq!(reopened.schema_version().unwrap(), LATEST_SCHEMA_VERSION);
        drop(reopened);

        for suffix in ["", "-wal", "-shm"] {
            let _ = fs::remove_file(format!("{}{suffix}", db.display()));
        }
    }

    #[test]
    fn accounts_folders_cursors_and_messages_crud() {
        let store = MailStore::open_in_memory().unwrap();
        let acc = sample_account("work");
        let inbox = sample_folder("INBOX", Some(SpecialUse::Inbox));

        store.upsert_account(&acc).unwrap();
        assert_eq!(store.get_account(&acc.id).unwrap(), Some(acc.clone()));
        assert_eq!(store.list_accounts().unwrap().len(), 1);

        store.upsert_folder(&acc.id, &inbox).unwrap();
        assert_eq!(store.list_folders(&acc.id).unwrap(), vec![inbox.clone()]);

        let cursor = SyncCursor {
            folder: inbox.path.clone(),
            uid_validity: UidValidity::new(1001).unwrap(),
            uid_next: MessageUid::new(50).unwrap(),
            highest_modseq: Some(ModSeq::new(999)),
        };
        store.upsert_sync_cursor(&acc.id, &cursor).unwrap();
        assert_eq!(
            store.get_sync_cursor(&acc.id, &inbox.path).unwrap(),
            Some(cursor)
        );

        let m1 = sample_message(1, "First mail", "alpha body");
        let m2 = sample_message(2, "Second mail", "beta body");
        store.upsert_message(&acc.id, &m1).unwrap();
        store.upsert_message(&acc.id, &m2).unwrap();

        let listed = store.list_messages(&acc.id, &inbox.path, 10, 0).unwrap();
        assert_eq!(listed.len(), 2);
        // 应按 UID 倒序返回，最新邮件排在最前。
        assert_eq!(listed[0].uid.get(), 2);
        assert_eq!(listed[1].uid.get(), 1);

        let fetched = store
            .get_message(&acc.id, &inbox.path, MessageUid::new(2).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(fetched, m2);
    }

    #[test]
    fn fts5_search_indexes_updates_and_deletes_via_triggers() {
        let store = MailStore::open_in_memory().unwrap();
        let acc = sample_account("work");
        let inbox = sample_folder("INBOX", Some(SpecialUse::Inbox));
        store.upsert_account(&acc).unwrap();
        store.upsert_folder(&acc.id, &inbox).unwrap();

        store
            .upsert_message(
                &acc.id,
                &sample_message(1, "Quarterly Budget", "Please review the rustls migration"),
            )
            .unwrap();
        store
            .upsert_message(
                &acc.id,
                &sample_message(2, "Lunch Plan", "Sushi near the station"),
            )
            .unwrap();

        // 1. 新增后立即可检索
        let hits = store.search_messages(&acc.id, "rustls", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].uid.get(), 1);

        // 2. 更新后 AFTER UPDATE 触发器应移除旧词并索引新词
        store
            .upsert_message(
                &acc.id,
                &sample_message(1, "Quarterly Budget", "Switched focus to tokio runtime"),
            )
            .unwrap();
        assert_eq!(
            store.search_messages(&acc.id, "rustls", 10).unwrap(),
            Vec::<MessageSummary>::new()
        );
        assert_eq!(
            store.search_messages(&acc.id, "tokio", 10).unwrap().len(),
            1
        );

        // 3. 删除后 AFTER DELETE 触发器应同步清理索引
        assert_eq!(
            store.clear_folder_messages(&acc.id, &inbox.path).unwrap(),
            2
        );
        assert_eq!(
            store.search_messages(&acc.id, "tokio", 10).unwrap(),
            Vec::<MessageSummary>::new()
        );

        // 4. 空白查询拦截为 InvalidInput
        assert!(matches!(
            store.search_messages(&acc.id, "   ", 10),
            Err(MailError::InvalidInput { .. })
        ));

        // 5. 中文 2 字符（LIKE 兜底）与 3+ 字符（trigram FTS5）子串检索
        store
            .upsert_message(
                &acc.id,
                &sample_message(3, "安全提醒", "已创建用于登录您账号的应用专用密码"),
            )
            .unwrap();
        assert_eq!(store.search_messages(&acc.id, "提醒", 10).unwrap().len(), 1);
        assert_eq!(
            store
                .search_messages(&acc.id, "专用密码", 10)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn outbox_idempotency_and_state_machine_guards() {
        let mut store = MailStore::open_in_memory().unwrap();
        let acc = sample_account("work");
        store.upsert_account(&acc).unwrap();

        let key = IdempotencyKey::new("send-001").unwrap();
        let msg = sample_outgoing("Release Notes");

        // 同键同载荷：幂等返回同一条记录
        let first = store.enqueue_outbox(&acc.id, &key, &msg).unwrap();
        let dup = store.enqueue_outbox(&acc.id, &key, &msg).unwrap();
        assert_eq!(first.id, dup.id);
        assert_eq!(first.status, OutboxStatus::Queued);
        assert_eq!(first.attempts, 0);

        // 同键异载荷：返回 Conflict
        let different = sample_outgoing("Different Subject");
        assert!(matches!(
            store.enqueue_outbox(&acc.id, &key, &different),
            Err(MailError::Conflict { .. })
        ));

        // 合法推进：Queued -> Sending（attempts + 1）-> Sent
        let sending = store
            .transition_outbox_status(first.id, &OutboxStatus::Sending)
            .unwrap();
        assert_eq!(sending.attempts, 1);

        let sent = store
            .transition_outbox_status(first.id, &OutboxStatus::Sent)
            .unwrap();
        assert_eq!(sent.status, OutboxStatus::Sent);

        // 铁律护栏：已到达 Sent 后严禁回退到 Sending / Queued！
        assert!(matches!(
            store.transition_outbox_status(first.id, &OutboxStatus::Sending),
            Err(MailError::Conflict { .. })
        ));
        assert!(matches!(
            store.transition_outbox_status(first.id, &OutboxStatus::Queued),
            Err(MailError::Conflict { .. })
        ));

        // Sent 仍在待处理列表中（需要后台补写 Sent 目录）
        assert_eq!(store.list_pending_outbox(10).unwrap().len(), 1);

        // 归档完成进入终态后，不再出现在待处理列表中，且不可再次迁移
        let archived = store
            .transition_outbox_status(first.id, &OutboxStatus::ArchivedInSent)
            .unwrap();
        assert!(archived.status.is_terminal());
        assert_eq!(
            store.list_pending_outbox(10).unwrap(),
            Vec::<OutboxRecord>::new()
        );
        assert!(matches!(
            store.transition_outbox_status(first.id, &OutboxStatus::Sent),
            Err(MailError::Conflict { .. })
        ));
    }

    #[tokio::test]
    async fn async_store_serves_concurrent_tokio_tasks() {
        let store = AsyncMailStore::open_in_memory().await.unwrap();
        let acc = sample_account("work");
        let inbox = sample_folder("INBOX", Some(SpecialUse::Inbox));
        store.upsert_account(acc.clone()).await.unwrap();
        store
            .upsert_folder(acc.id.clone(), inbox.clone())
            .await
            .unwrap();

        // 并发启动 10 个 Tokio 任务同时写入不同 UID 的邮件
        let mut handles = Vec::new();
        for uid in 1..=10_u32 {
            let s = store.clone();
            let account_id = acc.id.clone();
            handles.push(tokio::spawn(async move {
                s.upsert_message(
                    account_id,
                    sample_message(uid, &format!("Subject {uid}"), "concurrent payload"),
                )
                .await
                .unwrap();
            }));
        }
        for h in handles {
            h.await.unwrap();
        }

        let listed = store
            .list_messages(acc.id, inbox.path, 50, 0)
            .await
            .unwrap();
        assert_eq!(listed.len(), 10);
    }

    #[test]
    fn update_message_flags_and_prune_old_bodies() {
        let store = MailStore::open_in_memory().unwrap();
        let acc = sample_account("work");
        store.upsert_account(&acc).unwrap();
        let inbox = FolderPath::new("INBOX").unwrap();
        store
            .upsert_folder(&acc.id, &sample_folder("INBOX", Some(SpecialUse::Inbox)))
            .unwrap();

        for uid in 1..=5_u32 {
            let mut msg = sample_message(uid, &format!("Subj {uid}"), &format!("Body {uid}"));
            msg.summary.flags = Vec::new();
            msg.html_body = Some(format!("<p>Body {uid}</p>"));
            store.upsert_message(&acc.id, &msg).unwrap();
        }

        let u3 = MessageUid::new(3).unwrap();
        let updated = store
            .update_message_flags(&acc.id, &inbox, u3, Some(true), Some(true))
            .unwrap()
            .unwrap();
        assert!(updated.contains(&MessageFlag::Seen));
        assert!(updated.contains(&MessageFlag::Flagged));

        // 取消已读但保留星标
        let updated2 = store
            .update_message_flags(&acc.id, &inbox, u3, Some(false), None)
            .unwrap()
            .unwrap();
        assert!(!updated2.contains(&MessageFlag::Seen));
        assert!(updated2.contains(&MessageFlag::Flagged));

        // 只保留最新 2 封邮件正文，其余 3 封正文清空但主题保留
        let pruned = store.prune_old_bodies(&acc.id, 2).unwrap();
        assert_eq!(pruned, 3);

        for uid in 1..=3_u32 {
            let m = store
                .get_message(&acc.id, &inbox, MessageUid::new(uid).unwrap())
                .unwrap()
                .unwrap();
            assert!(m.text_body.is_none());
            assert!(m.html_body.is_none());
            assert_eq!(m.summary.subject, format!("Subj {uid}"));
        }
        for uid in 4..=5_u32 {
            let m = store
                .get_message(&acc.id, &inbox, MessageUid::new(uid).unwrap())
                .unwrap()
                .unwrap();
            assert_eq!(m.text_body.as_deref(), Some(format!("Body {uid}").as_str()));
        }
    }

    #[test]
    fn upsert_summaries_preserves_body_and_fallback_reuses_cross_folder() {
        let store = MailStore::open_in_memory().unwrap();
        let acc = sample_account("work");
        store.upsert_account(&acc).unwrap();
        let inbox = FolderPath::new("INBOX").unwrap();
        let all_mail = FolderPath::new("[Gmail]/All Mail").unwrap();
        store
            .upsert_folder(&acc.id, &sample_folder("INBOX", Some(SpecialUse::Inbox)))
            .unwrap();

        let shared_mid = MessageId::new("<shared-1@example.com>").unwrap();
        let mut inbox_msg = sample_message(10, "Original Subject", "Cached inbox body");
        inbox_msg.summary.message_id = Some(shared_mid.clone());
        inbox_msg.html_body = Some("<p>Cached inbox html</p>".to_owned());
        inbox_msg.cc = vec![EmailAddress::address_only("cc@example.com").unwrap()];
        store.upsert_message(&acc.id, &inbox_msg).unwrap();

        // 对 INBOX 再次写入摘要不应覆盖已有正文或抄送头
        let mut updated_inbox_summary = inbox_msg.summary.clone();
        updated_inbox_summary.flags = vec![MessageFlag::Seen, MessageFlag::Flagged];
        updated_inbox_summary.preview = None;
        store
            .upsert_message_summaries(&acc.id, &[updated_inbox_summary])
            .unwrap();

        let reloaded_inbox = store
            .get_message(&acc.id, &inbox, MessageUid::new(10).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(
            reloaded_inbox.text_body.as_deref(),
            Some("Cached inbox body")
        );
        assert_eq!(
            reloaded_inbox.html_body.as_deref(),
            Some("<p>Cached inbox html</p>")
        );
        assert_eq!(reloaded_inbox.cc.len(), 1);
        assert!(reloaded_inbox.summary.flags.contains(&MessageFlag::Flagged));

        // 写入 `[Gmail]/All Mail` 摘要（目录尚未显式 upsert，且无正文），应能通过 message_id 复用 INBOX 正文
        let mut all_mail_summary = inbox_msg.summary.clone();
        all_mail_summary.folder = all_mail.clone();
        all_mail_summary.uid = MessageUid::new(9001).unwrap();
        all_mail_summary.preview = None;
        store
            .upsert_message_summaries(&acc.id, &[all_mail_summary])
            .unwrap();

        let fallback = store
            .get_message_with_body_fallback(&acc.id, &all_mail, MessageUid::new(9001).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(fallback.summary.folder, all_mail);
        assert_eq!(fallback.summary.uid, MessageUid::new(9001).unwrap());
        assert_eq!(fallback.text_body.as_deref(), Some("Cached inbox body"));
        assert_eq!(
            fallback.html_body.as_deref(),
            Some("<p>Cached inbox html</p>")
        );
        assert_eq!(fallback.cc.len(), 1);
    }
}
