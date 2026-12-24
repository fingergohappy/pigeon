//! Pigeon 常驻守护进程引擎（library crate）。

pub mod accounts_config;
pub mod actor;
pub mod backoff;
pub mod config;
pub mod event_bus;
mod http_server;
pub mod outbox_worker;
pub mod secret_store;
pub mod server;
pub(crate) mod uploads;

pub use accounts_config::{
    AccountConfig, ImapAccountConfig, JmapAccountConfig, PigeonConfig, SecretSourceConfig,
    ServerConfig, ServerTransportMode, SmtpAccountConfig, default_config_path,
    load_config_or_default, parse_config_toml, resolve_api_token, save_config_atomic,
    write_secret_file_0600,
};
pub use actor::{
    AccountHandle, ActorOptions, ActorRegistry, spawn_account_actor,
    spawn_account_actor_with_options,
};
pub use backoff::ExponentialBackoff;
pub use config::{DEFAULT_EVENT_BUS_CAPACITY, DEFAULT_HTTP_LISTEN, DaemonConfig, StoreLocation};
pub use event_bus::EventBus;
pub use outbox_worker::{AccountSenderEntry, DynSender, SenderRegistry, spawn_outbox_worker};
pub use secret_store::MultiBackendSecretStore;
pub use server::{DaemonHandle, run, start, start_with_actors_and_senders, start_with_registry};

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    use mail_core::{
        AccountId, AccountSummary, EmailAddress, Folder, FolderPath, IdempotencyKey, MailError,
        MessageDetail, MessageFlag, MessageId, MessageSummary, MessageUid, OutboxStatus,
        OutgoingMessage, ProtocolKind, SpecialUse,
    };
    use mail_protocol::{
        Event, EventEnvelope, MAX_FRAME_BYTES, PROTOCOL_VERSION, Request, RequestEnvelope,
        Response, ResponseEnvelope, ResponseResult, decode_line, encode_line,
    };
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{UnixListener, UnixStream};

    use super::*;

    fn temp_socket_path(label: &str) -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(1);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        PathBuf::from(format!("/tmp/pigeon-t-{pid}-{n}-{label}.sock"))
    }

    async fn send_raw(path: &std::path::Path, bytes: &[u8]) -> ResponseEnvelope {
        let mut stream = UnixStream::connect(path).await.unwrap();
        stream.write_all(bytes).await.unwrap();
        stream.flush().await.unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = Vec::new();
        reader.read_until(b'\n', &mut line).await.unwrap();
        decode_line(&line).unwrap()
    }

    async fn send_request(path: &std::path::Path, id: u64, req: Request) -> ResponseEnvelope {
        let payload = encode_line(&RequestEnvelope::new(id, req)).unwrap();
        send_raw(path, &payload).await
    }

    #[tokio::test]
    async fn ping_status_and_graceful_shutdown() {
        let sock = temp_socket_path("basic");
        let handle = start(DaemonConfig::in_memory(sock.clone())).await.unwrap();

        let mode = fs::metadata(&sock).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        let pong = send_request(&sock, 1, Request::Ping).await;
        assert_eq!(pong.id, 1);
        assert_eq!(pong.protocol_version, PROTOCOL_VERSION);
        assert!(matches!(
            pong.result,
            ResponseResult::Ok {
                data: Response::Pong {
                    protocol_version: PROTOCOL_VERSION,
                    ..
                }
            }
        ));

        let status = send_request(&sock, 2, Request::Status).await;
        assert!(matches!(
            status.result,
            ResponseResult::Ok {
                data: Response::Status(_)
            }
        ));

        let shutdown = send_request(&sock, 3, Request::Shutdown).await;
        assert!(matches!(
            shutdown.result,
            ResponseResult::Ok {
                data: Response::ShutdownAck
            }
        ));

        handle.wait().await.unwrap();
        assert!(!sock.exists(), "socket file should be removed on shutdown");
    }

    #[tokio::test]
    async fn watch_streams_events_and_filters_by_account() {
        let sock = temp_socket_path("watch");
        let handle = start(DaemonConfig::in_memory(sock.clone())).await.unwrap();

        let work = AccountId::new("work").unwrap();
        let personal = AccountId::new("personal").unwrap();

        let mut stream = UnixStream::connect(&sock).await.unwrap();
        let watch_req = encode_line(&RequestEnvelope::new(
            10,
            Request::Watch {
                account: Some(work.clone()),
            },
        ))
        .unwrap();
        stream.write_all(&watch_req).await.unwrap();
        stream.flush().await.unwrap();

        let mut reader = BufReader::new(stream);
        let mut line = Vec::new();
        reader.read_until(b'\n', &mut line).await.unwrap();
        let ack: ResponseEnvelope = decode_line(&line).unwrap();
        assert!(matches!(
            ack.result,
            ResponseResult::Ok {
                data: Response::WatchStarted { .. }
            }
        ));

        let bus = handle.event_bus();
        bus.publish(Event::SyncCompleted {
            account: personal,
            folder: FolderPath::new("INBOX").unwrap(),
            updated_count: 1,
        });
        bus.publish(Event::SyncCompleted {
            account: work.clone(),
            folder: FolderPath::new("INBOX").unwrap(),
            updated_count: 3,
        });

        line.clear();
        reader.read_until(b'\n', &mut line).await.unwrap();
        let ev: EventEnvelope = decode_line(&line).unwrap();
        match ev.event {
            Event::SyncCompleted {
                account,
                updated_count,
                ..
            } => {
                assert_eq!(account, work);
                assert_eq!(updated_count, 3);
            }
            other => panic!("unexpected event: {other:?}"),
        }

        handle.shutdown();
        line.clear();
        reader.read_until(b'\n', &mut line).await.unwrap();
        let stop_ev: EventEnvelope = decode_line(&line).unwrap();
        assert!(matches!(stop_ev.event, Event::DaemonShuttingDown));

        handle.wait().await.unwrap();
    }

    #[tokio::test]
    async fn rejects_live_socket_conflict_and_recovers_stale_socket() {
        let sock = temp_socket_path("conflict");
        let handle = start(DaemonConfig::in_memory(sock.clone())).await.unwrap();

        let err = start(DaemonConfig::in_memory(sock.clone()))
            .await
            .err()
            .unwrap();
        assert!(matches!(err, MailError::Conflict { .. }));

        handle.shutdown();
        handle.wait().await.unwrap();

        // 模拟异常退出留下的死 socket 文件：先绑定再 drop listener 保留文件节点。
        let listener = UnixListener::bind(&sock).unwrap();
        drop(listener);
        assert!(sock.exists());

        let recovered = start(DaemonConfig::in_memory(sock.clone())).await.unwrap();
        recovered.shutdown();
        recovered.wait().await.unwrap();
    }

    #[tokio::test]
    async fn handles_invalid_json_and_oversized_frame_without_crashing() {
        let sock = temp_socket_path("guard");
        let handle = start(DaemonConfig::in_memory(sock.clone())).await.unwrap();

        let bad_resp = send_raw(&sock, b"{not valid json}\n").await;
        assert!(matches!(bad_resp.result, ResponseResult::Err { .. }));

        let mut oversized = vec![b'x'; MAX_FRAME_BYTES + 16];
        oversized.push(b'\n');
        let big_resp = send_raw(&sock, &oversized).await;
        assert!(matches!(big_resp.result, ResponseResult::Err { .. }));

        // Daemon 仍然存活并可正常响应 Ping。
        let pong = send_request(&sock, 99, Request::Ping).await;
        assert!(matches!(
            pong.result,
            ResponseResult::Ok {
                data: Response::Pong { .. }
            }
        ));

        handle.shutdown();
        handle.wait().await.unwrap();
    }

    async fn seed_cached_message(store: &mail_store::AsyncMailStore) -> (AccountSummary, Folder) {
        let acc = AccountSummary {
            id: AccountId::new("work").unwrap(),
            display_name: "Work".to_owned(),
            email: EmailAddress::address_only("alice@example.com").unwrap(),
            protocol: ProtocolKind::ImapSmtp,
        };
        let inbox = Folder {
            path: FolderPath::new("INBOX").unwrap(),
            name: "INBOX".to_owned(),
            special_use: Some(SpecialUse::Inbox),
            delimiter: Some('/'),
            selectable: true,
            unread_count: Some(1),
            total_count: Some(1),
        };
        let msg = MessageDetail {
            summary: MessageSummary {
                folder: inbox.path.clone(),
                uid: MessageUid::new(7).unwrap(),
                message_id: Some(MessageId::new("<m7@example.com>").unwrap()),
                subject: "Cached Hello".to_owned(),
                from: vec![EmailAddress::address_only("bob@example.com").unwrap()],
                to: vec![acc.email.clone()],
                date: None,
                flags: vec![MessageFlag::Seen],
                has_attachments: false,
                size_bytes: 256,
                preview: Some("cached body".to_owned()),
            },
            cc: vec![],
            in_reply_to: None,
            references: vec![],
            text_body: Some("cached body".to_owned()),
            html_body: None,
            attachments: vec![],
        };
        store.upsert_account(acc.clone()).await.unwrap();
        store
            .upsert_folder(acc.id.clone(), inbox.clone())
            .await
            .unwrap();
        store.upsert_message(acc.id.clone(), msg).await.unwrap();
        (acc, inbox)
    }

    #[tokio::test]
    async fn ipc_reads_cached_mail_and_enqueues_idempotent_outbox() {
        let sock = temp_socket_path("store");
        let handle = start(DaemonConfig::in_memory(sock.clone())).await.unwrap();
        let (acc, inbox) = seed_cached_message(&handle.store()).await;

        // 通过 Socket 验证账号 / 目录 / 列表 / 单封阅读全部打通 SQLite
        let accounts_resp = send_request(&sock, 1, Request::ListAccounts).await;
        assert!(matches!(
            accounts_resp.result,
            ResponseResult::Ok {
                data: Response::Accounts(ref list)
            } if list.len() == 1
        ));

        let read_resp = send_request(
            &sock,
            2,
            Request::ReadMessage {
                account: acc.id.clone(),
                folder: inbox.path.clone(),
                uid: MessageUid::new(7).unwrap(),
            },
        )
        .await;
        assert!(matches!(
            read_resp.result,
            ResponseResult::Ok {
                data: Response::Message(ref detail)
            } if detail.summary.subject == "Cached Hello"
        ));

        // 订阅 EventBus 并两次提交同一幂等键的 SendMessage，确认返回同一 OutboxId 且收到事件
        let mut rx = handle.event_bus().subscribe();
        let key = IdempotencyKey::new("idem-ipc-1").unwrap();
        let outgoing = OutgoingMessage {
            from: Some(acc.email.clone()),
            to: vec![EmailAddress::address_only("carol@example.com").unwrap()],
            cc: vec![],
            bcc: vec![],
            subject: "Queued".to_owned(),
            text_body: Some("hi carol".to_owned()),
            html_body: None,
            in_reply_to: None,
            references: vec![],
            attachments: vec![],
            save_to: None,
        };

        let q1 = send_request(
            &sock,
            3,
            Request::SendMessage {
                account: acc.id.clone(),
                idempotency_key: key.clone(),
                message: Box::new(outgoing.clone()),
            },
        )
        .await;
        let q2 = send_request(
            &sock,
            4,
            Request::SendMessage {
                account: acc.id,
                idempotency_key: key,
                message: Box::new(outgoing),
            },
        )
        .await;

        let id1 = match q1.result {
            ResponseResult::Ok {
                data:
                    Response::SendQueued {
                        outbox_id,
                        status: OutboxStatus::Queued,
                        ..
                    },
            } => outbox_id,
            other => panic!("unexpected q1 response: {other:?}"),
        };
        let id2 = match q2.result {
            ResponseResult::Ok {
                data: Response::SendQueued { outbox_id, .. },
            } => outbox_id,
            other => panic!("unexpected q2 response: {other:?}"),
        };
        assert_eq!(id1, id2);

        let ev = rx.recv().await.unwrap();
        assert!(matches!(ev.event, Event::OutboxUpdated { outbox_id, .. } if outbox_id == id1));

        handle.shutdown();
        handle.wait().await.unwrap();
    }

    #[test]
    fn toml_config_and_secret_store_enforce_file_permissions() {
        use std::os::unix::fs::PermissionsExt;

        use mail_core::SecretStore;

        let raw_toml = r#"
[[accounts]]
id = "work"
display_name = "Work Mail"
email = { name = "Alice", address = "alice@example.com" }

[accounts.imap]
host = "imap.example.com"

[accounts.secret]
kind = "env"
var = "PIGEON_TEST_UNUSED_VAR"
"#;
        let parsed = parse_config_toml(raw_toml).unwrap();
        assert_eq!(parsed.accounts.len(), 1);
        assert_eq!(parsed.accounts[0].imap.as_ref().unwrap().port, 993);
        assert!(parsed.accounts[0].imap.as_ref().unwrap().tls);

        let pid = std::process::id();
        let secret_file = PathBuf::from(format!("/tmp/pigeon-secret-t-{pid}.txt"));
        fs::write(&secret_file, "app-password-123\n").unwrap();

        let make_store = |source: SecretSourceConfig| {
            let mut acc = parsed.accounts[0].clone();
            acc.secret = source;
            MultiBackendSecretStore::from_accounts(&[acc])
        };
        let acc_id = AccountId::new("work").unwrap();

        // 0644 过宽权限必须被拒绝
        fs::set_permissions(&secret_file, fs::Permissions::from_mode(0o644)).unwrap();
        let insecure_store = make_store(SecretSourceConfig::File {
            path: secret_file.clone(),
        });
        assert!(matches!(
            insecure_store.get_secret(&acc_id),
            Err(MailError::AuthFailed { .. })
        ));

        // 0600 权限允许读取并自动裁掉尾部换行
        fs::set_permissions(&secret_file, fs::Permissions::from_mode(0o600)).unwrap();
        let ok_secret = insecure_store.get_secret(&acc_id).unwrap().unwrap();
        assert_eq!(ok_secret.expose(), "app-password-123");
        let _ = fs::remove_file(&secret_file);

        // Command 来源（不经 shell）应能正常读取 stdout
        let cmd_store = make_store(SecretSourceConfig::Command {
            program: "/bin/echo".to_owned(),
            args: vec!["cmd-secret-xyz".to_owned()],
        });
        assert_eq!(
            cmd_store.get_secret(&acc_id).unwrap().unwrap().expose(),
            "cmd-secret-xyz"
        );
    }

    struct FakeMailBackend {
        folders: Vec<Folder>,
        message: MessageDetail,
    }

    impl mail_core::MailBackend for FakeMailBackend {
        fn list_folders(
            &mut self,
        ) -> impl std::future::Future<Output = Result<Vec<Folder>, MailError>> + Send {
            std::future::ready(Ok(self.folders.clone()))
        }

        fn fetch_summaries(
            &mut self,
            _folder: &FolderPath,
            _limit: u32,
            _offset: u32,
        ) -> impl std::future::Future<Output = Result<Vec<MessageSummary>, MailError>> + Send
        {
            std::future::ready(Ok(vec![self.message.summary.clone()]))
        }

        fn fetch_message(
            &mut self,
            _folder: &FolderPath,
            _uid: MessageUid,
        ) -> impl std::future::Future<Output = Result<MessageDetail, MailError>> + Send {
            std::future::ready(Ok(self.message.clone()))
        }

        fn save_draft(
            &mut self,
            folder: Option<&FolderPath>,
            _message: &OutgoingMessage,
        ) -> impl std::future::Future<Output = Result<(FolderPath, MessageUid), MailError>> + Send
        {
            let target = folder
                .cloned()
                .unwrap_or_else(|| FolderPath::new("Drafts").unwrap());
            std::future::ready(Ok((target, MessageUid::new(42).unwrap())))
        }

        fn move_message(
            &mut self,
            _from: &FolderPath,
            _uid: MessageUid,
            _to: &FolderPath,
        ) -> impl std::future::Future<Output = Result<Option<MessageUid>, MailError>> + Send
        {
            std::future::ready(Ok(Some(MessageUid::new(77).unwrap())))
        }

        fn append_message(
            &mut self,
            folder: Option<&FolderPath>,
            _raw_rfc5322: &[u8],
        ) -> impl std::future::Future<Output = Result<(FolderPath, MessageUid), MailError>> + Send
        {
            let target = folder
                .cloned()
                .unwrap_or_else(|| FolderPath::new("Sent").unwrap());
            std::future::ready(Ok((target, MessageUid::new(88).unwrap())))
        }

        fn sync_folder(
            &mut self,
            folder: &FolderPath,
            _cursor: Option<&mail_core::SyncCursor>,
        ) -> impl std::future::Future<Output = Result<mail_core::SyncReport, MailError>> + Send
        {
            std::future::ready(Ok(mail_core::SyncReport {
                folder: folder.clone(),
                new_messages: Vec::new(),
                uid_validity_reset: false,
                cursor: mail_core::SyncCursor {
                    folder: folder.clone(),
                    uid_validity: mail_core::UidValidity::new(1).unwrap(),
                    uid_next: MessageUid::new(2).unwrap(),
                    highest_modseq: None,
                },
            }))
        }

        fn idle_once(
            &mut self,
            _folder: &FolderPath,
            _timeout: std::time::Duration,
        ) -> impl std::future::Future<Output = Result<mail_core::IdleWakeup, MailError>> + Send
        {
            std::future::ready(Ok(mail_core::IdleWakeup::Timeout))
        }

        fn noop(&mut self) -> impl std::future::Future<Output = Result<(), MailError>> + Send {
            std::future::ready(Ok(()))
        }

        fn search_messages(
            &mut self,
            _folder: &FolderPath,
            _query: &str,
            _limit: u32,
        ) -> impl std::future::Future<Output = Result<Vec<MessageSummary>, MailError>> + Send
        {
            std::future::ready(Ok(Vec::new()))
        }
    }

    struct FlakyArchiveBackend {
        fail_first: bool,
        append_calls: std::sync::Arc<std::sync::atomic::AtomicU32>,
    }

    impl mail_core::MailBackend for FlakyArchiveBackend {
        fn list_folders(
            &mut self,
        ) -> impl std::future::Future<Output = Result<Vec<Folder>, MailError>> + Send {
            std::future::ready(Ok(Vec::new()))
        }

        fn fetch_summaries(
            &mut self,
            _folder: &FolderPath,
            _limit: u32,
            _offset: u32,
        ) -> impl std::future::Future<Output = Result<Vec<MessageSummary>, MailError>> + Send
        {
            std::future::ready(Ok(Vec::new()))
        }

        fn fetch_message(
            &mut self,
            folder: &FolderPath,
            uid: MessageUid,
        ) -> impl std::future::Future<Output = Result<MessageDetail, MailError>> + Send {
            std::future::ready(Err(MailError::MessageNotFound {
                folder: folder.clone(),
                uid,
            }))
        }

        fn save_draft(
            &mut self,
            folder: Option<&FolderPath>,
            _message: &OutgoingMessage,
        ) -> impl std::future::Future<Output = Result<(FolderPath, MessageUid), MailError>> + Send
        {
            let target = folder
                .cloned()
                .unwrap_or_else(|| FolderPath::new("Drafts").unwrap());
            std::future::ready(Ok((target, MessageUid::new(1).unwrap())))
        }

        fn move_message(
            &mut self,
            _from: &FolderPath,
            _uid: MessageUid,
            _to: &FolderPath,
        ) -> impl std::future::Future<Output = Result<Option<MessageUid>, MailError>> + Send
        {
            std::future::ready(Ok(None))
        }

        fn append_message(
            &mut self,
            folder: Option<&FolderPath>,
            _raw_rfc5322: &[u8],
        ) -> impl std::future::Future<Output = Result<(FolderPath, MessageUid), MailError>> + Send
        {
            self.append_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self.fail_first {
                self.fail_first = false;
                std::future::ready(Err(MailError::ConnectionFailed {
                    reason: "transient imap append failure".to_owned(),
                }))
            } else {
                let target = folder
                    .cloned()
                    .unwrap_or_else(|| FolderPath::new("Sent").unwrap());
                std::future::ready(Ok((target, MessageUid::new(99).unwrap())))
            }
        }

        fn sync_folder(
            &mut self,
            folder: &FolderPath,
            _cursor: Option<&mail_core::SyncCursor>,
        ) -> impl std::future::Future<Output = Result<mail_core::SyncReport, MailError>> + Send
        {
            std::future::ready(Ok(mail_core::SyncReport {
                folder: folder.clone(),
                new_messages: Vec::new(),
                uid_validity_reset: false,
                cursor: mail_core::SyncCursor {
                    folder: folder.clone(),
                    uid_validity: mail_core::UidValidity::new(1).unwrap(),
                    uid_next: MessageUid::new(1).unwrap(),
                    highest_modseq: None,
                },
            }))
        }

        fn idle_once(
            &mut self,
            _folder: &FolderPath,
            _timeout: std::time::Duration,
        ) -> impl std::future::Future<Output = Result<mail_core::IdleWakeup, MailError>> + Send
        {
            std::future::ready(Ok(mail_core::IdleWakeup::Timeout))
        }

        fn noop(&mut self) -> impl std::future::Future<Output = Result<(), MailError>> + Send {
            std::future::ready(Ok(()))
        }

        fn search_messages(
            &mut self,
            _folder: &FolderPath,
            _query: &str,
            _limit: u32,
        ) -> impl std::future::Future<Output = Result<Vec<MessageSummary>, MailError>> + Send
        {
            std::future::ready(Ok(Vec::new()))
        }
    }

    struct CountingSender {
        send_calls: std::sync::Arc<std::sync::atomic::AtomicU32>,
    }

    impl mail_core::MailSender for CountingSender {
        fn send(
            &self,
            _message: &OutgoingMessage,
        ) -> impl std::future::Future<Output = Result<Vec<u8>, MailError>> + Send {
            self.send_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            std::future::ready(Ok(
                b"From: alice@example.com\r\nSubject: Hi\r\n\r\nBody".to_vec()
            ))
        }
    }

    #[tokio::test]
    async fn outbox_worker_sends_once_and_recovers_archive_without_resending_smtp() {
        let sock = temp_socket_path("outbox-worker");
        let acc_id = AccountId::new("work").unwrap();
        let send_calls = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let append_calls = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));

        let acc_clone = acc_id.clone();
        let send_clone = std::sync::Arc::clone(&send_calls);
        let append_clone = std::sync::Arc::clone(&append_calls);
        let handle = start_with_actors_and_senders(
            DaemonConfig::in_memory(sock.clone()),
            move |store, bus, shutdown, tracker| {
                let mut actor_map = std::collections::HashMap::new();
                let backend = FlakyArchiveBackend {
                    fail_first: true,
                    append_calls: append_clone,
                };
                let actor_handle = spawn_account_actor(
                    acc_clone.clone(),
                    backend,
                    store.clone(),
                    bus.clone(),
                    shutdown.clone(),
                    tracker,
                );
                actor_map.insert(acc_clone.clone(), actor_handle);

                let mut sender_map = std::collections::HashMap::new();
                sender_map.insert(
                    acc_clone,
                    AccountSenderEntry {
                        sender: std::sync::Arc::new(CountingSender {
                            send_calls: send_clone,
                        }),
                        rate_limit: std::time::Duration::ZERO,
                    },
                );
                (
                    ActorRegistry::new(actor_map, Vec::new()),
                    SenderRegistry::new(sender_map),
                )
            },
        )
        .await
        .unwrap();

        handle
            .store()
            .upsert_account(AccountSummary {
                id: acc_id.clone(),
                display_name: "Work".to_owned(),
                email: EmailAddress::address_only("alice@example.com").unwrap(),
                protocol: ProtocolKind::ImapSmtp,
            })
            .await
            .unwrap();

        let key = IdempotencyKey::new("once-only-1").unwrap();
        let msg = OutgoingMessage {
            from: None,
            to: vec![EmailAddress::address_only("bob@example.com").unwrap()],
            cc: vec![],
            bcc: vec![],
            subject: "Idempotent".to_owned(),
            text_body: Some("hello".to_owned()),
            html_body: None,
            in_reply_to: None,
            references: vec![],
            attachments: vec![],
            save_to: None,
        };
        let queued = send_request(
            &sock,
            1,
            Request::SendMessage {
                account: acc_id,
                idempotency_key: key,
                message: Box::new(msg),
            },
        )
        .await;
        let outbox_id = match queued.result {
            ResponseResult::Ok {
                data: Response::SendQueued { outbox_id, .. },
            } => outbox_id,
            other => panic!("unexpected response: {other:?}"),
        };

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut final_status = None;
        while std::time::Instant::now() < deadline {
            if let Some(rec) = handle.store().get_outbox(outbox_id).await.unwrap()
                && rec.status == OutboxStatus::ArchivedInSent
            {
                final_status = Some(rec.status);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert_eq!(final_status, Some(OutboxStatus::ArchivedInSent));
        // 核心铁律：SMTP 仅调用过 1 次，归档失败后只重试了第 2 次归档！
        assert_eq!(send_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(append_calls.load(std::sync::atomic::Ordering::SeqCst), 2);

        handle.shutdown();
        handle.wait().await.unwrap();
    }

    #[allow(clippy::too_many_lines)]
    #[tokio::test]
    async fn account_actor_handles_folders_messages_draft_and_move_via_ipc() {
        let sock = temp_socket_path("actor");
        let acc_id = AccountId::new("work").unwrap();
        let inbox = Folder {
            path: FolderPath::new("INBOX").unwrap(),
            name: "INBOX".to_owned(),
            special_use: Some(SpecialUse::Inbox),
            delimiter: Some('/'),
            selectable: true,
            unread_count: Some(1),
            total_count: Some(1),
        };
        let msg = MessageDetail {
            summary: MessageSummary {
                folder: inbox.path.clone(),
                uid: MessageUid::new(1).unwrap(),
                message_id: Some(MessageId::new("<fake-1@example.com>").unwrap()),
                subject: "Actor Mail".to_owned(),
                from: vec![EmailAddress::address_only("bob@example.com").unwrap()],
                to: vec![EmailAddress::address_only("alice@example.com").unwrap()],
                date: None,
                flags: vec![],
                has_attachments: false,
                size_bytes: 64,
                preview: Some("hello actor".to_owned()),
            },
            cc: vec![],
            in_reply_to: None,
            references: vec![],
            text_body: Some("hello actor".to_owned()),
            html_body: None,
            attachments: vec![],
        };

        let acc_id_clone = acc_id.clone();
        let inbox_clone = inbox.clone();
        let msg_clone = msg.clone();
        let handle = start_with_registry(
            DaemonConfig::in_memory(sock.clone()),
            move |store, bus, shutdown, tracker| {
                let mut handles = std::collections::HashMap::new();
                let backend = FakeMailBackend {
                    folders: vec![inbox_clone],
                    message: msg_clone,
                };
                let actor_handle = spawn_account_actor(
                    acc_id_clone.clone(),
                    backend,
                    store.clone(),
                    bus.clone(),
                    shutdown.clone(),
                    tracker,
                );
                handles.insert(acc_id_clone, actor_handle);
                ActorRegistry::new(handles, Vec::new())
            },
        )
        .await
        .unwrap();

        handle
            .store()
            .upsert_account(AccountSummary {
                id: acc_id.clone(),
                display_name: "Work".to_owned(),
                email: EmailAddress::address_only("alice@example.com").unwrap(),
                protocol: ProtocolKind::ImapSmtp,
            })
            .await
            .unwrap();

        // 1. ListFolders 走 Actor 并同步落盘 SQLite
        let folders_resp = send_request(
            &sock,
            1,
            Request::ListFolders {
                account: acc_id.clone(),
            },
        )
        .await;
        assert!(matches!(
            folders_resp.result,
            ResponseResult::Ok {
                data: Response::Folders(ref list)
            } if list.len() == 1
        ));

        // 2. ReadMessage 走 Actor 并自动缓存进 SQLite
        let read_resp = send_request(
            &sock,
            2,
            Request::ReadMessage {
                account: acc_id.clone(),
                folder: inbox.path.clone(),
                uid: MessageUid::new(1).unwrap(),
            },
        )
        .await;
        assert!(matches!(
            read_resp.result,
            ResponseResult::Ok {
                data: Response::Message(ref d)
            } if d.summary.subject == "Actor Mail"
        ));
        assert!(
            handle
                .store()
                .get_message(
                    acc_id.clone(),
                    inbox.path.clone(),
                    MessageUid::new(1).unwrap()
                )
                .await
                .unwrap()
                .is_some()
        );

        // 3. SaveDraft 返回实际写入目录 Drafts 与 UID 42
        let draft = OutgoingMessage {
            from: None,
            to: vec![EmailAddress::address_only("carol@example.com").unwrap()],
            cc: vec![],
            bcc: vec![],
            subject: "Draft Test".to_owned(),
            text_body: Some("wip".to_owned()),
            html_body: None,
            in_reply_to: None,
            references: vec![],
            attachments: vec![],
            save_to: None,
        };
        let draft_resp = send_request(
            &sock,
            3,
            Request::SaveDraft {
                account: acc_id.clone(),
                folder: None,
                replace_uid: None,
                message: Box::new(draft),
            },
        )
        .await;
        assert!(matches!(
            draft_resp.result,
            ResponseResult::Ok {
                data: Response::DraftSaved { ref folder, uid }
            } if folder.as_str() == "Drafts" && uid.get() == 42
        ));

        // 4. MoveMessage 返回远端新 UID 77
        let move_resp = send_request(
            &sock,
            4,
            Request::MoveMessage {
                account: acc_id,
                from: inbox.path,
                uid: MessageUid::new(1).unwrap(),
                to: FolderPath::new("Archive").unwrap(),
            },
        )
        .await;
        assert!(matches!(
            move_resp.result,
            ResponseResult::Ok {
                data: Response::MessageMoved { new_uid: Some(u), .. }
            } if u.get() == 77
        ));

        handle.shutdown();
        handle.wait().await.unwrap();
    }

    struct IdlePushBackend {
        pushed: bool,
        sync_calls: std::sync::Arc<std::sync::atomic::AtomicU32>,
        uid_validity_reset_on_first: bool,
        new_msg: MessageDetail,
    }

    impl mail_core::MailBackend for IdlePushBackend {
        fn list_folders(
            &mut self,
        ) -> impl std::future::Future<Output = Result<Vec<Folder>, MailError>> + Send {
            std::future::ready(Ok(Vec::new()))
        }

        fn fetch_summaries(
            &mut self,
            _folder: &FolderPath,
            _limit: u32,
            _offset: u32,
        ) -> impl std::future::Future<Output = Result<Vec<MessageSummary>, MailError>> + Send
        {
            std::future::ready(Ok(Vec::new()))
        }

        fn fetch_message(
            &mut self,
            folder: &FolderPath,
            uid: MessageUid,
        ) -> impl std::future::Future<Output = Result<MessageDetail, MailError>> + Send {
            std::future::ready(Err(MailError::MessageNotFound {
                folder: folder.clone(),
                uid,
            }))
        }

        fn save_draft(
            &mut self,
            folder: Option<&FolderPath>,
            _message: &OutgoingMessage,
        ) -> impl std::future::Future<Output = Result<(FolderPath, MessageUid), MailError>> + Send
        {
            std::future::ready(Ok((
                folder
                    .cloned()
                    .unwrap_or_else(|| FolderPath::new("Drafts").unwrap()),
                MessageUid::new(1).unwrap(),
            )))
        }

        fn move_message(
            &mut self,
            _from: &FolderPath,
            _uid: MessageUid,
            _to: &FolderPath,
        ) -> impl std::future::Future<Output = Result<Option<MessageUid>, MailError>> + Send
        {
            std::future::ready(Ok(None))
        }

        fn append_message(
            &mut self,
            folder: Option<&FolderPath>,
            _raw_rfc5322: &[u8],
        ) -> impl std::future::Future<Output = Result<(FolderPath, MessageUid), MailError>> + Send
        {
            std::future::ready(Ok((
                folder
                    .cloned()
                    .unwrap_or_else(|| FolderPath::new("Sent").unwrap()),
                MessageUid::new(1).unwrap(),
            )))
        }

        fn sync_folder(
            &mut self,
            folder: &FolderPath,
            _cursor: Option<&mail_core::SyncCursor>,
        ) -> impl std::future::Future<Output = Result<mail_core::SyncReport, MailError>> + Send
        {
            self.sync_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let reset = self.uid_validity_reset_on_first;
            self.uid_validity_reset_on_first = false;
            std::future::ready(Ok(mail_core::SyncReport {
                folder: folder.clone(),
                new_messages: vec![self.new_msg.clone()],
                uid_validity_reset: reset,
                cursor: mail_core::SyncCursor {
                    folder: folder.clone(),
                    uid_validity: mail_core::UidValidity::new(222).unwrap(),
                    uid_next: MessageUid::new(11).unwrap(),
                    highest_modseq: None,
                },
            }))
        }

        fn idle_once(
            &mut self,
            _folder: &FolderPath,
            _timeout: std::time::Duration,
        ) -> impl std::future::Future<Output = Result<mail_core::IdleWakeup, MailError>> + Send
        {
            if self.pushed {
                std::future::ready(Ok(mail_core::IdleWakeup::Disconnected))
            } else {
                self.pushed = true;
                std::future::ready(Ok(mail_core::IdleWakeup::MailboxChanged))
            }
        }

        fn noop(&mut self) -> impl std::future::Future<Output = Result<(), MailError>> + Send {
            std::future::ready(Ok(()))
        }

        fn search_messages(
            &mut self,
            _folder: &FolderPath,
            _query: &str,
            _limit: u32,
        ) -> impl std::future::Future<Output = Result<Vec<MessageSummary>, MailError>> + Send
        {
            std::future::ready(Ok(Vec::new()))
        }
    }

    #[tokio::test]
    async fn actor_idle_pushes_new_mail_and_handles_uidvalidity_reset() {
        let store = mail_store::AsyncMailStore::open_in_memory().await.unwrap();
        let acc = AccountSummary {
            id: AccountId::new("idle-acc").unwrap(),
            display_name: "Idle".to_owned(),
            email: EmailAddress::address_only("alice@example.com").unwrap(),
            protocol: ProtocolKind::ImapSmtp,
        };
        let inbox = Folder {
            path: FolderPath::new("INBOX").unwrap(),
            name: "INBOX".to_owned(),
            special_use: Some(SpecialUse::Inbox),
            delimiter: Some('/'),
            selectable: true,
            unread_count: Some(0),
            total_count: Some(0),
        };
        store.upsert_account(acc.clone()).await.unwrap();
        store
            .upsert_folder(acc.id.clone(), inbox.clone())
            .await
            .unwrap();

        let new_msg = MessageDetail {
            summary: MessageSummary {
                folder: inbox.path.clone(),
                uid: MessageUid::new(10).unwrap(),
                message_id: Some(MessageId::new("<push-10@example.com>").unwrap()),
                subject: "Realtime Push".to_owned(),
                from: vec![EmailAddress::address_only("boss@example.com").unwrap()],
                to: vec![acc.email.clone()],
                date: None,
                flags: vec![],
                has_attachments: false,
                size_bytes: 128,
                preview: Some("ping".to_owned()),
            },
            cc: vec![],
            in_reply_to: None,
            references: vec![],
            text_body: Some("ping".to_owned()),
            html_body: None,
            attachments: vec![],
        };

        let bus = EventBus::new(64);
        let mut rx = bus.subscribe();
        let shutdown = tokio_util::sync::CancellationToken::new();
        let tracker = tokio_util::task::TaskTracker::new();
        let sync_calls = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let backend = IdlePushBackend {
            pushed: false,
            sync_calls: std::sync::Arc::clone(&sync_calls),
            uid_validity_reset_on_first: true,
            new_msg,
        };

        let opts = ActorOptions {
            idle_enabled: true,
            initial_sync: false,
            idle_folder: inbox.path.clone(),
            idle_timeout: std::time::Duration::from_secs(5),
            idle_grace: std::time::Duration::ZERO,
            initial_backoff: std::time::Duration::from_secs(60),
            max_backoff: std::time::Duration::from_secs(60),
        };
        let _handle = spawn_account_actor_with_options(
            acc.id.clone(),
            backend,
            store.clone(),
            bus,
            shutdown.clone(),
            &tracker,
            opts,
        );

        let mut saw_new_mail = false;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            if let Ok(Ok(ev)) =
                tokio::time::timeout(std::time::Duration::from_millis(100), rx.recv()).await
                && matches!(ev.event, Event::NewMail { ref summary, .. } if summary.subject == "Realtime Push")
            {
                saw_new_mail = true;
                break;
            }
        }
        assert!(saw_new_mail);
        assert_eq!(sync_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        let saved_cursor = store
            .get_sync_cursor(acc.id.clone(), inbox.path.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(saved_cursor.uid_validity.get(), 222);
        assert_eq!(saved_cursor.uid_next.get(), 11);

        shutdown.cancel();
        tracker.close();
        tracker.wait().await;
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn ipc_search_messages_and_list_outbox_roundtrip() {
        let sock = temp_socket_path("search-outbox");
        let handle = start(DaemonConfig::in_memory(sock.clone())).await.unwrap();
        let store = handle.store().clone();

        let acc = mail_core::AccountSummary {
            id: AccountId::new("work").unwrap(),
            display_name: "Work".to_owned(),
            email: mail_core::EmailAddress::address_only("alice@example.com").unwrap(),
            protocol: mail_core::ProtocolKind::ImapSmtp,
        };
        store.upsert_account(acc.clone()).await.unwrap();
        let inbox = mail_core::Folder {
            path: FolderPath::new("INBOX").unwrap(),
            name: "INBOX".to_owned(),
            special_use: Some(mail_core::SpecialUse::Inbox),
            delimiter: Some('/'),
            selectable: true,
            unread_count: Some(1),
            total_count: Some(1),
        };
        store
            .upsert_folder(acc.id.clone(), inbox.clone())
            .await
            .unwrap();
        let msg = mail_core::MessageDetail {
            summary: mail_core::MessageSummary {
                folder: inbox.path.clone(),
                uid: MessageUid::new(7).unwrap(),
                message_id: None,
                subject: "Quarterly Rust Architecture Review".to_owned(),
                from: vec![mail_core::EmailAddress::address_only("lead@example.com").unwrap()],
                to: vec![acc.email.clone()],
                date: None,
                flags: vec![],
                has_attachments: false,
                size_bytes: 200,
                preview: Some("Tokio actor pattern notes".to_owned()),
            },
            cc: vec![],
            in_reply_to: None,
            references: vec![],
            text_body: Some("Review notes about FTS5 indexing".to_owned()),
            html_body: None,
            attachments: vec![],
        };
        store.upsert_message(acc.id.clone(), msg).await.unwrap();

        let out_msg = OutgoingMessage {
            from: None,
            to: vec![mail_core::EmailAddress::address_only("bob@example.com").unwrap()],
            cc: vec![],
            bcc: vec![],
            subject: "Pending Outbox Test".to_owned(),
            text_body: Some("hello".to_owned()),
            html_body: None,
            in_reply_to: None,
            references: vec![],
            attachments: vec![],
            save_to: None,
        };
        let queued = store
            .enqueue_outbox(
                acc.id.clone(),
                mail_core::IdempotencyKey::new("k-pending").unwrap(),
                out_msg.clone(),
            )
            .await
            .unwrap();
        let done_rec = store
            .enqueue_outbox(
                acc.id.clone(),
                mail_core::IdempotencyKey::new("k-done").unwrap(),
                out_msg,
            )
            .await
            .unwrap();
        let _ = store
            .transition_outbox_status(done_rec.id, mail_core::OutboxStatus::Sending)
            .await
            .unwrap();
        let _ = store
            .transition_outbox_status(done_rec.id, mail_core::OutboxStatus::Sent)
            .await
            .unwrap();
        let _ = store
            .transition_outbox_status(done_rec.id, mail_core::OutboxStatus::ArchivedInSent)
            .await
            .unwrap();

        let search_resp = send_request(
            &sock,
            1,
            Request::SearchMessages {
                account: acc.id.clone(),
                query: "FTS5".to_owned(),
                limit: 10,
                remote: false,
                folder: None,
            },
        )
        .await;
        match search_resp.result {
            ResponseResult::Ok {
                data: Response::Messages(list),
            } => {
                assert_eq!(list.len(), 1);
                assert_eq!(list[0].subject, "Quarterly Rust Architecture Review");
            }
            other => panic!("unexpected search response: {other:?}"),
        }

        let all_resp = send_request(
            &sock,
            2,
            Request::ListOutbox {
                pending_only: false,
                limit: 10,
            },
        )
        .await;
        match all_resp.result {
            ResponseResult::Ok {
                data: Response::Outbox(items),
            } => {
                assert_eq!(items.len(), 2);
                assert_eq!(items[0].id, done_rec.id);
                assert_eq!(items[1].id, queued.id);
            }
            other => panic!("unexpected list_outbox all response: {other:?}"),
        }

        let pending_resp = send_request(
            &sock,
            3,
            Request::ListOutbox {
                pending_only: true,
                limit: 10,
            },
        )
        .await;
        match pending_resp.result {
            ResponseResult::Ok {
                data: Response::Outbox(items),
            } => {
                assert_eq!(items.len(), 1);
                assert_eq!(items[0].id, queued.id);
            }
            other => panic!("unexpected list_outbox pending response: {other:?}"),
        }

        handle.shutdown();
        handle.wait().await.unwrap();
    }

    #[tokio::test]
    async fn server_config_parses_modes_and_rejects_unauthenticated_non_loopback_http() {
        let raw = r#"
[server]
mode = "both"
listen = "127.0.0.1:7878"
api_token_env = "PIGEON_API_TOKEN"

[client]
mode = "http"
url = "http://127.0.0.1:7878"

[[accounts]]
id = "work"
display_name = "Work"
email = { address = "alice@example.com" }

[accounts.imap]
host = "imap.example.com"

[accounts.secret]
kind = "env"
var = "PW"
"#;
        let parsed = parse_config_toml(raw).unwrap();
        assert_eq!(parsed.server.mode, ServerTransportMode::Both);
        assert_eq!(parsed.server.listen.as_deref(), Some("127.0.0.1:7878"));

        // 非回环地址未配置 API Token 必须被安全护栏拒绝。
        let res = start(DaemonConfig::in_memory_http("0.0.0.0:0".to_owned(), None)).await;
        assert!(matches!(res, Err(MailError::InvalidInput { .. })));
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn dual_transport_both_and_http_only_modes_work_with_auth_and_sse() {
        use tokio::io::AsyncReadExt;

        let sock = temp_socket_path("dual-both");
        let token = mail_core::SecretValue::new("top-secret-api-tok");
        let handle = start(DaemonConfig::in_memory_both(
            sock.clone(),
            "127.0.0.1:0".to_owned(),
            Some(token.clone()),
        ))
        .await
        .unwrap();
        let addr = handle.http_addr().unwrap();

        // 1. 本机 Unix Socket 照常工作。
        let unix_pong = send_request(&sock, 1, Request::Ping).await;
        assert!(matches!(
            unix_pong.result,
            ResponseResult::Ok {
                data: Response::Pong { .. }
            }
        ));

        // 辅助函数：发送最小 HTTP 请求并返回原始响应文本。
        let send_http = |req_bytes: String| async move {
            let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
            stream.write_all(req_bytes.as_bytes()).await.unwrap();
            stream.flush().await.unwrap();
            let mut out = String::new();
            let _ = stream.read_to_string(&mut out).await.unwrap();
            out
        };

        // 2. GET /healthz 免鉴权返回 200。
        let health = send_http(format!(
            "GET /healthz HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
        ))
        .await;
        assert!(health.starts_with("HTTP/1.1 200 OK"));
        assert!(health.contains("\"status\":\"ok\""));

        // 3. POST /rpc 缺少/错误 Token 返回 401。
        let bare_ping = r#"{"method":"ping"}"#;
        let unauth = send_http(format!(
            "POST /rpc HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bare_ping}",
            bare_ping.len()
        ))
        .await;
        assert!(unauth.starts_with("HTTP/1.1 401 Unauthorized"));

        // 4. POST /rpc 携带正确 Bearer Token（支持裸 Request JSON）返回 200 Pong。
        let ok_rpc = send_http(format!(
            "POST /rpc HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bare_ping}",
            token.expose(),
            bare_ping.len()
        ))
        .await;
        assert!(ok_rpc.starts_with("HTTP/1.1 200 OK"));
        assert!(ok_rpc.contains("\"type\":\"pong\""));

        // 5. GET /events SSE 接收事件并在 DaemonShuttingDown 时优雅结束。
        let mut sse_stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let sse_req = format!(
            "GET /events HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {}\r\n\r\n",
            token.expose()
        );
        sse_stream.write_all(sse_req.as_bytes()).await.unwrap();
        sse_stream.flush().await.unwrap();

        let mut sse_buf = Vec::new();
        let mut tmp = [0u8; 1024];
        let n = sse_stream.read(&mut tmp).await.unwrap();
        sse_buf.extend_from_slice(&tmp[..n]);
        assert!(String::from_utf8_lossy(&sse_buf).starts_with("HTTP/1.1 200 OK"));

        handle.shutdown();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            if let Ok(Ok(m)) = tokio::time::timeout(
                std::time::Duration::from_millis(200),
                sse_stream.read(&mut tmp),
            )
            .await
            {
                if m == 0 {
                    break;
                }
                sse_buf.extend_from_slice(&tmp[..m]);
                if String::from_utf8_lossy(&sse_buf).contains("daemon_shutting_down") {
                    break;
                }
            }
        }
        assert!(String::from_utf8_lossy(&sse_buf).contains("daemon_shutting_down"));
        handle.wait().await.unwrap();
        assert!(!sock.exists());

        // 6. HTTP-only 模式不应创建任何 Unix Socket 文件。
        let never_sock = temp_socket_path("should-not-exist");
        let _ = fs::remove_file(&never_sock);
        let http_cfg = DaemonConfig {
            socket_path: never_sock.clone(),
            ..DaemonConfig::in_memory_http("127.0.0.1:0".to_owned(), Some(token.clone()))
        };
        let http_handle = start(http_cfg).await.unwrap();
        assert!(!never_sock.exists());
        let http_addr = http_handle.http_addr().unwrap();
        let shut_body = r#"{"method":"shutdown"}"#;
        let mut st = tokio::net::TcpStream::connect(http_addr).await.unwrap();
        let req = format!(
            "POST /rpc HTTP/1.1\r\nHost: {http_addr}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{shut_body}",
            token.expose(),
            shut_body.len()
        );
        st.write_all(req.as_bytes()).await.unwrap();
        st.flush().await.unwrap();
        let mut resp = String::new();
        let _ = st.read_to_string(&mut resp).await.unwrap();
        assert!(resp.contains("shutdown_ack"));
        http_handle.wait().await.unwrap();
    }

    #[tokio::test]
    async fn external_ui_cors_and_sse_query_token_auth() {
        use tokio::io::AsyncReadExt;

        let ui_dir = PathBuf::from(format!("/tmp/pigeon-ui-t-{}", std::process::id()));
        fs::create_dir_all(ui_dir.join("assets")).unwrap();
        fs::write(
            ui_dir.join("index.html"),
            "<html><title>Pigeon</title></html>",
        )
        .unwrap();
        fs::write(ui_dir.join("assets/app.js"), "console.log('ok');").unwrap();

        let token = mail_core::SecretValue::new("ui-tok-123");
        let cfg = DaemonConfig {
            external_ui: Some(ui_dir.clone()),
            ..DaemonConfig::in_memory_http("127.0.0.1:0".to_owned(), Some(token.clone()))
        };
        let handle = start(cfg).await.unwrap();
        let addr = handle.http_addr().unwrap();

        let send_http = |raw: String| async move {
            let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
            stream.write_all(raw.as_bytes()).await.unwrap();
            stream.flush().await.unwrap();
            let mut out = String::new();
            let _ = stream.read_to_string(&mut out).await.unwrap();
            out
        };

        // 1. OPTIONS 预检返回 204 与 CORS 头。
        let preflight = send_http(format!(
            "OPTIONS /rpc HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://localhost:5173\r\nConnection: close\r\n\r\n"
        ))
        .await;
        assert!(preflight.starts_with("HTTP/1.1 204 No Content"));
        assert!(preflight.contains("Access-Control-Allow-Origin: *"));

        // 2. `/ui/` 返回 index.html，`/ui/assets/app.js` 返回 JS，`/ui/../secret` 拦截。
        let idx = send_http(format!(
            "GET /ui/ HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
        ))
        .await;
        assert!(idx.starts_with("HTTP/1.1 200 OK"));
        assert!(idx.contains("<title>Pigeon</title>"));

        let js = send_http(format!(
            "GET /ui/assets/app.js HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
        ))
        .await;
        assert!(js.starts_with("HTTP/1.1 200 OK"));
        assert!(js.contains("application/javascript"));

        let trav = send_http(format!(
            "GET /ui/../etc/passwd HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
        ))
        .await;
        assert!(trav.starts_with("HTTP/1.1 403 Forbidden"));

        // 3. SSE `?token=` 错误返回 401，正确返回 200。
        let bad_sse = send_http(format!(
            "GET /events?token=wrong HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
        ))
        .await;
        assert!(bad_sse.starts_with("HTTP/1.1 401 Unauthorized"));

        let mut ok_sse = tokio::net::TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "GET /events?token={} HTTP/1.1\r\nHost: {addr}\r\n\r\n",
            token.expose()
        );
        ok_sse.write_all(req.as_bytes()).await.unwrap();
        ok_sse.flush().await.unwrap();
        let mut buf = [0u8; 512];
        let n = ok_sse.read(&mut buf).await.unwrap();
        assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 200 OK"));

        handle.shutdown();
        handle.wait().await.unwrap();
        let _ = fs::remove_dir_all(&ui_dir);
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn hot_upsert_and_delete_account_persists_config_and_0600_secret() {
        let pid = std::process::id();
        let cfg_dir = PathBuf::from(format!("/tmp/pigeon-hotacc-t-{pid}"));
        let _ = fs::remove_dir_all(&cfg_dir);
        fs::create_dir_all(&cfg_dir).unwrap();
        let cfg_path = cfg_dir.join("config.toml");
        fs::write(
            &cfg_path,
            "[server]\nmode = \"local\"\n\n[client]\nmode = \"local\"\n",
        )
        .unwrap();

        let sock = temp_socket_path("hot-acc");
        let cfg = DaemonConfig {
            config_path: Some(cfg_path.clone()),
            ..DaemonConfig::in_memory(sock.clone())
        };
        let handle = start(cfg).await.unwrap();

        // 0. 非法代理 URL 应被拒绝（INVALID_INPUT）
        let bad_proxy = send_request(
            &sock,
            0,
            Request::UpsertAccount {
                id: AccountId::new("qq").unwrap(),
                display_name: "QQ Mail".to_owned(),
                email: EmailAddress::address_only("alice@qq.com").unwrap(),
                protocol: ProtocolKind::ImapSmtp,
                imap_host: Some("imap.qq.com".to_owned()),
                imap_port: Some(993),
                imap_tls: Some(true),
                imap_username: None,
                smtp_host: Some("smtp.qq.com".to_owned()),
                smtp_port: Some(465),
                smtp_security: Some("implicit_tls".to_owned()),
                smtp_username: None,
                jmap_server_url: None,
                secret: Some("super-secret-qq-auth-code".to_owned()),
                sync_on_start: Some(false),
                proxy: Some("https://127.0.0.1:7890".to_owned()),
            },
        )
        .await;
        assert!(matches!(
            bad_proxy.result,
            ResponseResult::Err { ref error } if error.code == "INVALID_INPUT"
        ));

        let saved = send_request(
            &sock,
            1,
            Request::UpsertAccount {
                id: AccountId::new("qq").unwrap(),
                display_name: "QQ Mail".to_owned(),
                email: EmailAddress::address_only("alice@qq.com").unwrap(),
                protocol: ProtocolKind::ImapSmtp,
                imap_host: Some("imap.qq.com".to_owned()),
                imap_port: Some(993),
                imap_tls: Some(true),
                imap_username: None,
                smtp_host: Some("smtp.qq.com".to_owned()),
                smtp_port: Some(465),
                smtp_security: Some("implicit_tls".to_owned()),
                smtp_username: None,
                jmap_server_url: None,
                secret: Some("super-secret-qq-auth-code".to_owned()),
                sync_on_start: Some(false),
                proxy: Some("socks5h://127.0.0.1:7890".to_owned()),
            },
        )
        .await;
        assert!(matches!(
            saved.result,
            ResponseResult::Ok {
                data: Response::AccountSaved(_)
            }
        ));

        let secret_file = cfg_dir.join("qq.secret");
        assert!(secret_file.exists());
        assert_eq!(
            fs::metadata(&secret_file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let cfg_text = fs::read_to_string(&cfg_path).unwrap();
        assert!(!cfg_text.contains("super-secret-qq-auth-code"));
        assert!(cfg_text.contains("[client]"));
        assert!(cfg_text.contains("qq.secret"));
        assert!(cfg_text.contains("proxy = \"socks5h://127.0.0.1:7890\""));

        // 仅修改显示名称（未改连接参数、代理与密码）：应原地更新 SQLite 与 config.toml，保留原代理且不重启 Actor。
        let renamed = send_request(
            &sock,
            2,
            Request::UpsertAccount {
                id: AccountId::new("qq").unwrap(),
                display_name: "QQ 工作".to_owned(),
                email: EmailAddress::address_only("alice@qq.com").unwrap(),
                protocol: ProtocolKind::ImapSmtp,
                imap_host: Some("imap.qq.com".to_owned()),
                imap_port: Some(993),
                imap_tls: Some(true),
                imap_username: None,
                smtp_host: Some("smtp.qq.com".to_owned()),
                smtp_port: Some(465),
                smtp_security: Some("implicit_tls".to_owned()),
                smtp_username: None,
                jmap_server_url: None,
                secret: None,
                sync_on_start: Some(false),
                proxy: None,
            },
        )
        .await;
        assert!(matches!(
            renamed.result,
            ResponseResult::Ok {
                data: Response::AccountSaved(ref s)
            } if s.display_name == "QQ 工作"
        ));
        let cfg_after_rename = fs::read_to_string(&cfg_path).unwrap();
        assert!(cfg_after_rename.contains("display_name = \"QQ 工作\""));
        assert!(cfg_after_rename.contains("proxy = \"socks5h://127.0.0.1:7890\""));
        let list_after_rename = send_request(&sock, 3, Request::ListAccounts).await;
        assert!(matches!(
            list_after_rename.result,
            ResponseResult::Ok {
                data: Response::Accounts(ref v)
            } if v.len() == 1 && v[0].display_name == "QQ 工作"
        ));

        // 显式传空串清除代理
        let cleared = send_request(
            &sock,
            31,
            Request::UpsertAccount {
                id: AccountId::new("qq").unwrap(),
                display_name: "QQ 工作".to_owned(),
                email: EmailAddress::address_only("alice@qq.com").unwrap(),
                protocol: ProtocolKind::ImapSmtp,
                imap_host: Some("imap.qq.com".to_owned()),
                imap_port: Some(993),
                imap_tls: Some(true),
                imap_username: None,
                smtp_host: Some("smtp.qq.com".to_owned()),
                smtp_port: Some(465),
                smtp_security: Some("implicit_tls".to_owned()),
                smtp_username: None,
                jmap_server_url: None,
                secret: None,
                sync_on_start: Some(false),
                proxy: Some(String::new()),
            },
        )
        .await;
        assert!(matches!(
            cleared.result,
            ResponseResult::Ok {
                data: Response::AccountSaved(_)
            }
        ));
        let cfg_after_clear = fs::read_to_string(&cfg_path).unwrap();
        assert!(!cfg_after_clear.contains("proxy ="));

        // 通过 RenameAccount 仅改备注名（不重连、不影响凭证与代理配置）
        let rename_rpc = send_request(
            &sock,
            32,
            Request::RenameAccount {
                account: AccountId::new("qq").unwrap(),
                display_name: "QQ 个人备注".to_owned(),
            },
        )
        .await;
        assert!(matches!(
            rename_rpc.result,
            ResponseResult::Ok {
                data: Response::AccountSaved(ref s)
            } if s.display_name == "QQ 个人备注"
        ));
        let cfg_after_rpc_rename = fs::read_to_string(&cfg_path).unwrap();
        assert!(cfg_after_rpc_rename.contains("display_name = \"QQ 个人备注\""));
        let list_after_rpc_rename = send_request(&sock, 33, Request::ListAccounts).await;
        assert!(matches!(
            list_after_rpc_rename.result,
            ResponseResult::Ok {
                data: Response::Accounts(ref v)
            } if v.len() == 1 && v[0].display_name == "QQ 个人备注"
        ));

        let del = send_request(
            &sock,
            4,
            Request::DeleteAccount {
                account: AccountId::new("qq").unwrap(),
            },
        )
        .await;
        assert!(matches!(
            del.result,
            ResponseResult::Ok {
                data: Response::AccountDeleted { .. }
            }
        ));
        assert!(!secret_file.exists());

        let list = send_request(&sock, 5, Request::ListAccounts).await;
        assert!(matches!(
            list.result,
            ResponseResult::Ok {
                data: Response::Accounts(ref v)
            } if v.is_empty()
        ));

        handle.shutdown();
        handle.wait().await.unwrap();
        let _ = fs::remove_dir_all(&cfg_dir);
    }

    #[tokio::test]
    async fn sse_disconnect_releases_connection_without_waiting_for_shutdown() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let token = mail_core::SecretValue::new("sse-eof-tok");
        let cfg = DaemonConfig::in_memory_http("127.0.0.1:0".to_owned(), Some(token.clone()));
        let handle = start(cfg).await.unwrap();
        let addr = handle.http_addr().unwrap();

        let mut sse = tokio::net::TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "GET /events HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {}\r\n\r\n",
            token.expose()
        );
        sse.write_all(req.as_bytes()).await.unwrap();
        sse.flush().await.unwrap();

        let mut buf = [0u8; 512];
        let n = sse.read(&mut buf).await.unwrap();
        assert!(String::from_utf8_lossy(&buf[..n]).contains(": connected"));

        // 模拟浏览器断开 SSE 连接；服务端应通过 reader EOF 立即退出 SSE 任务。
        drop(sse);
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;

        handle.shutdown();
        tokio::time::timeout(std::time::Duration::from_secs(1), handle.wait())
            .await
            .expect("daemon should shut down immediately after SSE client disconnected")
            .unwrap();
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn idle_interrupted_gracefully_when_command_arrives() {
        use mail_core::MailBackend;
        use std::collections::HashMap;
        use std::future::Future;
        use std::pin::Pin;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        struct CancelAwareIdleBackend {
            in_idle: Arc<AtomicBool>,
            interrupted_count: Arc<AtomicUsize>,
        }

        impl MailBackend for CancelAwareIdleBackend {
            fn list_folders(
                &mut self,
            ) -> impl Future<Output = Result<Vec<mail_core::Folder>, MailError>> + Send
            {
                std::future::ready(Ok(Vec::new()))
            }

            fn fetch_summaries(
                &mut self,
                _folder: &FolderPath,
                _limit: u32,
                _offset: u32,
            ) -> impl Future<Output = Result<Vec<MessageSummary>, MailError>> + Send {
                std::future::ready(Ok(Vec::new()))
            }

            fn fetch_message(
                &mut self,
                folder: &FolderPath,
                uid: MessageUid,
            ) -> impl Future<Output = Result<MessageDetail, MailError>> + Send {
                std::future::ready(Err(MailError::MessageNotFound {
                    folder: folder.clone(),
                    uid,
                }))
            }

            fn save_draft(
                &mut self,
                _folder: Option<&FolderPath>,
                _message: &OutgoingMessage,
            ) -> impl Future<Output = Result<(FolderPath, MessageUid), MailError>> + Send
            {
                std::future::ready(Err(MailError::Internal("unused".to_owned())))
            }

            fn move_message(
                &mut self,
                _from: &FolderPath,
                _uid: MessageUid,
                _to: &FolderPath,
            ) -> impl Future<Output = Result<Option<MessageUid>, MailError>> + Send {
                std::future::ready(Ok(None))
            }

            fn append_message(
                &mut self,
                _folder: Option<&FolderPath>,
                _raw_rfc5322: &[u8],
            ) -> impl Future<Output = Result<(FolderPath, MessageUid), MailError>> + Send
            {
                std::future::ready(Err(MailError::Internal("unused".to_owned())))
            }

            fn sync_folder(
                &mut self,
                folder: &FolderPath,
                _cursor: Option<&mail_core::SyncCursor>,
            ) -> impl Future<Output = Result<mail_core::SyncReport, MailError>> + Send {
                std::future::ready(Ok(mail_core::SyncReport {
                    folder: folder.clone(),
                    new_messages: Vec::new(),
                    uid_validity_reset: false,
                    cursor: mail_core::SyncCursor {
                        folder: folder.clone(),
                        uid_validity: mail_core::UidValidity::new(1).unwrap(),
                        uid_next: MessageUid::new(1).unwrap(),
                        highest_modseq: None,
                    },
                }))
            }

            fn idle_once(
                &mut self,
                _folder: &FolderPath,
                _timeout: std::time::Duration,
            ) -> impl Future<Output = Result<mail_core::IdleWakeup, MailError>> + Send {
                std::future::ready(Ok(mail_core::IdleWakeup::Timeout))
            }

            fn idle_once_with_cancel(
                &mut self,
                _folder: &FolderPath,
                _timeout: std::time::Duration,
                cancel: Pin<Box<dyn Future<Output = ()> + Send>>,
            ) -> impl Future<Output = Result<mail_core::IdleWakeup, MailError>> + Send {
                let in_idle = Arc::clone(&self.in_idle);
                let interrupted_count = Arc::clone(&self.interrupted_count);
                async move {
                    in_idle.store(true, Ordering::SeqCst);
                    cancel.await;
                    in_idle.store(false, Ordering::SeqCst);
                    interrupted_count.fetch_add(1, Ordering::SeqCst);
                    Ok(mail_core::IdleWakeup::Interrupted)
                }
            }

            fn noop(&mut self) -> impl Future<Output = Result<(), MailError>> + Send {
                std::future::ready(Ok(()))
            }

            fn search_messages(
                &mut self,
                _folder: &FolderPath,
                _query: &str,
                _limit: u32,
            ) -> impl Future<Output = Result<Vec<MessageSummary>, MailError>> + Send {
                std::future::ready(Ok(Vec::new()))
            }
        }

        let in_idle = Arc::new(AtomicBool::new(false));
        let interrupted_count = Arc::new(AtomicUsize::new(0));
        let acc_id = AccountId::new("graceful").unwrap();
        let sock = temp_socket_path("graceful-idle");
        let _ = fs::remove_file(&sock);

        let backend = CancelAwareIdleBackend {
            in_idle: Arc::clone(&in_idle),
            interrupted_count: Arc::clone(&interrupted_count),
        };
        let handle = start_with_registry(DaemonConfig::in_memory(sock.clone()), {
            let acc_id = acc_id.clone();
            move |store, event_bus, shutdown, tracker| {
                let actor = spawn_account_actor_with_options(
                    acc_id.clone(),
                    backend,
                    store.clone(),
                    event_bus.clone(),
                    shutdown.clone(),
                    tracker,
                    ActorOptions {
                        idle_enabled: true,
                        idle_timeout: std::time::Duration::from_secs(30),
                        ..ActorOptions::default()
                    },
                );
                let mut map = HashMap::new();
                map.insert(acc_id, actor);
                ActorRegistry::new(map, Vec::new())
            }
        })
        .await
        .unwrap();

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !in_idle.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(in_idle.load(Ordering::SeqCst), "actor should enter idle");

        let resp = send_request(&sock, 1, Request::ListFolders { account: acc_id }).await;
        assert!(matches!(
            resp.result,
            ResponseResult::Ok {
                data: Response::Folders(_)
            }
        ));
        assert!(
            interrupted_count.load(Ordering::SeqCst) >= 1,
            "pending command must gracefully interrupt idle"
        );

        handle.shutdown();
        tokio::time::timeout(std::time::Duration::from_secs(2), handle.wait())
            .await
            .expect("daemon should exit cleanly after graceful idle interrupt")
            .unwrap();
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn read_message_uses_cache_first_and_set_flags_updates_store() {
        use mail_core::{MailBackend, MessageFlag};
        use std::collections::HashMap;
        use std::future::Future;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CountingBackend {
            fetch_calls: Arc<AtomicUsize>,
            flag_calls: Arc<AtomicUsize>,
        }

        impl MailBackend for CountingBackend {
            fn list_folders(
                &mut self,
            ) -> impl Future<Output = Result<Vec<mail_core::Folder>, MailError>> + Send
            {
                std::future::ready(Ok(Vec::new()))
            }

            fn fetch_summaries(
                &mut self,
                _folder: &FolderPath,
                _limit: u32,
                _offset: u32,
            ) -> impl Future<Output = Result<Vec<MessageSummary>, MailError>> + Send {
                std::future::ready(Ok(Vec::new()))
            }

            fn fetch_message(
                &mut self,
                folder: &FolderPath,
                uid: MessageUid,
            ) -> impl Future<Output = Result<MessageDetail, MailError>> + Send {
                self.fetch_calls.fetch_add(1, Ordering::SeqCst);
                std::future::ready(Err(MailError::MessageNotFound {
                    folder: folder.clone(),
                    uid,
                }))
            }

            fn save_draft(
                &mut self,
                _folder: Option<&FolderPath>,
                _message: &OutgoingMessage,
            ) -> impl Future<Output = Result<(FolderPath, MessageUid), MailError>> + Send
            {
                std::future::ready(Err(MailError::Internal("unused".to_owned())))
            }

            fn move_message(
                &mut self,
                _from: &FolderPath,
                _uid: MessageUid,
                _to: &FolderPath,
            ) -> impl Future<Output = Result<Option<MessageUid>, MailError>> + Send {
                std::future::ready(Ok(None))
            }

            fn append_message(
                &mut self,
                _folder: Option<&FolderPath>,
                _raw_rfc5322: &[u8],
            ) -> impl Future<Output = Result<(FolderPath, MessageUid), MailError>> + Send
            {
                std::future::ready(Err(MailError::Internal("unused".to_owned())))
            }

            fn sync_folder(
                &mut self,
                folder: &FolderPath,
                _cursor: Option<&mail_core::SyncCursor>,
            ) -> impl Future<Output = Result<mail_core::SyncReport, MailError>> + Send {
                std::future::ready(Ok(mail_core::SyncReport {
                    folder: folder.clone(),
                    new_messages: Vec::new(),
                    uid_validity_reset: false,
                    cursor: mail_core::SyncCursor {
                        folder: folder.clone(),
                        uid_validity: mail_core::UidValidity::new(1).unwrap(),
                        uid_next: MessageUid::new(1).unwrap(),
                        highest_modseq: None,
                    },
                }))
            }

            fn idle_once(
                &mut self,
                _folder: &FolderPath,
                _timeout: std::time::Duration,
            ) -> impl Future<Output = Result<mail_core::IdleWakeup, MailError>> + Send {
                std::future::ready(Ok(mail_core::IdleWakeup::Timeout))
            }

            fn noop(&mut self) -> impl Future<Output = Result<(), MailError>> + Send {
                std::future::ready(Ok(()))
            }

            fn search_messages(
                &mut self,
                _folder: &FolderPath,
                _query: &str,
                _limit: u32,
            ) -> impl Future<Output = Result<Vec<MessageSummary>, MailError>> + Send {
                std::future::ready(Ok(Vec::new()))
            }

            fn set_flags(
                &mut self,
                _folder: &FolderPath,
                _uid: MessageUid,
                _seen: Option<bool>,
                _flagged: Option<bool>,
            ) -> impl Future<Output = Result<(), MailError>> + Send {
                self.flag_calls.fetch_add(1, Ordering::SeqCst);
                std::future::ready(Ok(()))
            }
        }

        let fetch_calls = Arc::new(AtomicUsize::new(0));
        let flag_calls = Arc::new(AtomicUsize::new(0));
        let acc_id = AccountId::new("cachetest").unwrap();
        let inbox = FolderPath::new("INBOX").unwrap();
        let uid = MessageUid::new(42).unwrap();
        let sock = temp_socket_path("cache-flags");
        let _ = fs::remove_file(&sock);

        let backend = CountingBackend {
            fetch_calls: Arc::clone(&fetch_calls),
            flag_calls: Arc::clone(&flag_calls),
        };
        let handle = start_with_registry(DaemonConfig::in_memory(sock.clone()), {
            let acc_id = acc_id.clone();
            move |store, event_bus, shutdown, tracker| {
                let actor = spawn_account_actor_with_options(
                    acc_id.clone(),
                    backend,
                    store.clone(),
                    event_bus.clone(),
                    shutdown.clone(),
                    tracker,
                    ActorOptions::default(),
                );
                let mut map = HashMap::new();
                map.insert(acc_id, actor);
                ActorRegistry::new(map, Vec::new())
            }
        })
        .await
        .unwrap();

        let store = handle.store();
        store
            .upsert_account(AccountSummary {
                id: acc_id.clone(),
                display_name: "Cache Test".to_owned(),
                email: EmailAddress::address_only("me@example.com").unwrap(),
                protocol: ProtocolKind::ImapSmtp,
            })
            .await
            .unwrap();
        store
            .upsert_folder(
                acc_id.clone(),
                mail_core::Folder {
                    path: inbox.clone(),
                    name: "INBOX".to_owned(),
                    special_use: Some(mail_core::SpecialUse::Inbox),
                    delimiter: Some('/'),
                    selectable: true,
                    unread_count: None,
                    total_count: None,
                },
            )
            .await
            .unwrap();
        store
            .upsert_message(
                acc_id.clone(),
                MessageDetail {
                    summary: MessageSummary {
                        folder: inbox.clone(),
                        uid,
                        message_id: None,
                        subject: "Cached Hello".to_owned(),
                        from: vec![EmailAddress::address_only("bob@example.com").unwrap()],
                        to: vec![EmailAddress::address_only("me@example.com").unwrap()],
                        date: None,
                        flags: Vec::new(),
                        has_attachments: false,
                        size_bytes: 128,
                        preview: Some("hello".to_owned()),
                    },
                    cc: Vec::new(),
                    in_reply_to: None,
                    references: Vec::new(),
                    text_body: Some("cached body".to_owned()),
                    html_body: None,
                    attachments: Vec::new(),
                },
            )
            .await
            .unwrap();

        // ReadMessage 应直接命中 SQLite 缓存，绝不调用远端 fetch_message。
        let read_resp = send_request(
            &sock,
            1,
            Request::ReadMessage {
                account: acc_id.clone(),
                folder: inbox.clone(),
                uid,
            },
        )
        .await;
        assert!(matches!(
            read_resp.result,
            ResponseResult::Ok {
                data: Response::Message(ref d)
            } if d.text_body.as_deref() == Some("cached body")
        ));
        assert_eq!(fetch_calls.load(Ordering::SeqCst), 0);

        // SetFlags 应调用远端后端并同步更新本地 SQLite 标记。
        let flag_resp = send_request(
            &sock,
            2,
            Request::SetFlags {
                account: acc_id.clone(),
                folder: inbox.clone(),
                uid,
                seen: Some(true),
                flagged: Some(true),
            },
        )
        .await;
        assert!(matches!(
            flag_resp.result,
            ResponseResult::Ok {
                data: Response::FlagsUpdated { .. }
            }
        ));
        assert_eq!(flag_calls.load(Ordering::SeqCst), 1);

        let updated = store
            .get_message(acc_id, inbox, uid)
            .await
            .unwrap()
            .unwrap();
        assert!(updated.summary.flags.contains(&MessageFlag::Seen));
        assert!(updated.summary.flags.contains(&MessageFlag::Flagged));

        handle.shutdown();
        handle.wait().await.unwrap();
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn read_message_reuses_cross_folder_cached_body_after_list_messages() {
        use mail_core::{MailBackend, MessageId};
        use std::collections::HashMap;
        use std::future::Future;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct AllMailListBackend {
            summary: MessageSummary,
            fetch_calls: Arc<AtomicUsize>,
        }

        impl MailBackend for AllMailListBackend {
            fn list_folders(
                &mut self,
            ) -> impl Future<Output = Result<Vec<mail_core::Folder>, MailError>> + Send
            {
                std::future::ready(Ok(Vec::new()))
            }

            fn fetch_summaries(
                &mut self,
                _folder: &FolderPath,
                _limit: u32,
                _offset: u32,
            ) -> impl Future<Output = Result<Vec<MessageSummary>, MailError>> + Send {
                std::future::ready(Ok(vec![self.summary.clone()]))
            }

            fn fetch_message(
                &mut self,
                folder: &FolderPath,
                uid: MessageUid,
            ) -> impl Future<Output = Result<MessageDetail, MailError>> + Send {
                self.fetch_calls.fetch_add(1, Ordering::SeqCst);
                std::future::ready(Err(MailError::MessageNotFound {
                    folder: folder.clone(),
                    uid,
                }))
            }

            fn save_draft(
                &mut self,
                _folder: Option<&FolderPath>,
                _message: &OutgoingMessage,
            ) -> impl Future<Output = Result<(FolderPath, MessageUid), MailError>> + Send
            {
                std::future::ready(Err(MailError::Internal("unused".to_owned())))
            }

            fn move_message(
                &mut self,
                _from: &FolderPath,
                _uid: MessageUid,
                _to: &FolderPath,
            ) -> impl Future<Output = Result<Option<MessageUid>, MailError>> + Send {
                std::future::ready(Ok(None))
            }

            fn append_message(
                &mut self,
                _folder: Option<&FolderPath>,
                _raw_rfc5322: &[u8],
            ) -> impl Future<Output = Result<(FolderPath, MessageUid), MailError>> + Send
            {
                std::future::ready(Err(MailError::Internal("unused".to_owned())))
            }

            fn sync_folder(
                &mut self,
                folder: &FolderPath,
                _cursor: Option<&mail_core::SyncCursor>,
            ) -> impl Future<Output = Result<mail_core::SyncReport, MailError>> + Send {
                std::future::ready(Ok(mail_core::SyncReport {
                    folder: folder.clone(),
                    new_messages: Vec::new(),
                    uid_validity_reset: false,
                    cursor: mail_core::SyncCursor {
                        folder: folder.clone(),
                        uid_validity: mail_core::UidValidity::new(1).unwrap(),
                        uid_next: MessageUid::new(1).unwrap(),
                        highest_modseq: None,
                    },
                }))
            }

            fn idle_once(
                &mut self,
                _folder: &FolderPath,
                _timeout: std::time::Duration,
            ) -> impl Future<Output = Result<mail_core::IdleWakeup, MailError>> + Send {
                std::future::ready(Ok(mail_core::IdleWakeup::Timeout))
            }

            fn noop(&mut self) -> impl Future<Output = Result<(), MailError>> + Send {
                std::future::ready(Ok(()))
            }

            fn search_messages(
                &mut self,
                _folder: &FolderPath,
                _query: &str,
                _limit: u32,
            ) -> impl Future<Output = Result<Vec<MessageSummary>, MailError>> + Send {
                std::future::ready(Ok(Vec::new()))
            }

            fn set_flags(
                &mut self,
                _folder: &FolderPath,
                _uid: MessageUid,
                _seen: Option<bool>,
                _flagged: Option<bool>,
            ) -> impl Future<Output = Result<(), MailError>> + Send {
                std::future::ready(Ok(()))
            }
        }

        let acc_id = AccountId::new("crossfolder").unwrap();
        let inbox = FolderPath::new("INBOX").unwrap();
        let all_mail = FolderPath::new("[Gmail]/All Mail").unwrap();
        let shared_mid = MessageId::new("<dup-msg@example.com>").unwrap();
        let all_mail_uid = MessageUid::new(6244).unwrap();
        let fetch_calls = Arc::new(AtomicUsize::new(0));
        let sock = temp_socket_path("cross-folder");
        let _ = fs::remove_file(&sock);

        let all_summary = MessageSummary {
            folder: all_mail.clone(),
            uid: all_mail_uid,
            message_id: Some(shared_mid.clone()),
            subject: "Invoice".to_owned(),
            from: vec![EmailAddress::address_only("billing@example.com").unwrap()],
            to: vec![EmailAddress::address_only("me@example.com").unwrap()],
            date: None,
            flags: Vec::new(),
            has_attachments: false,
            size_bytes: 4096,
            preview: None,
        };
        let backend = AllMailListBackend {
            summary: all_summary,
            fetch_calls: Arc::clone(&fetch_calls),
        };
        let handle = start_with_registry(DaemonConfig::in_memory(sock.clone()), {
            let acc_id = acc_id.clone();
            move |store, event_bus, shutdown, tracker| {
                let actor = spawn_account_actor_with_options(
                    acc_id.clone(),
                    backend,
                    store.clone(),
                    event_bus.clone(),
                    shutdown.clone(),
                    tracker,
                    ActorOptions::default(),
                );
                let mut map = HashMap::new();
                map.insert(acc_id, actor);
                ActorRegistry::new(map, Vec::new())
            }
        })
        .await
        .unwrap();

        let store = handle.store();
        store
            .upsert_account(AccountSummary {
                id: acc_id.clone(),
                display_name: "Cross Folder".to_owned(),
                email: EmailAddress::address_only("me@example.com").unwrap(),
                protocol: ProtocolKind::ImapSmtp,
            })
            .await
            .unwrap();
        store
            .upsert_folder(
                acc_id.clone(),
                mail_core::Folder {
                    path: inbox.clone(),
                    name: "INBOX".to_owned(),
                    special_use: Some(mail_core::SpecialUse::Inbox),
                    delimiter: Some('/'),
                    selectable: true,
                    unread_count: None,
                    total_count: None,
                },
            )
            .await
            .unwrap();
        store
            .upsert_message(
                acc_id.clone(),
                MessageDetail {
                    summary: MessageSummary {
                        folder: inbox.clone(),
                        uid: MessageUid::new(100).unwrap(),
                        message_id: Some(shared_mid),
                        subject: "Invoice".to_owned(),
                        from: vec![EmailAddress::address_only("billing@example.com").unwrap()],
                        to: vec![EmailAddress::address_only("me@example.com").unwrap()],
                        date: None,
                        flags: Vec::new(),
                        has_attachments: false,
                        size_bytes: 4096,
                        preview: Some("Paid".to_owned()),
                    },
                    cc: Vec::new(),
                    in_reply_to: None,
                    references: Vec::new(),
                    text_body: Some("Invoice body cached in INBOX".to_owned()),
                    html_body: None,
                    attachments: Vec::new(),
                },
            )
            .await
            .unwrap();

        // ListMessages 应将 `[Gmail]/All Mail` 摘要落盘；随后 ReadMessage 应通过 message_id 零远端请求命中 INBOX 正文。
        let list_resp = send_request(
            &sock,
            1,
            Request::ListMessages {
                account: acc_id.clone(),
                folder: all_mail.clone(),
                limit: 10,
                offset: 0,
            },
        )
        .await;
        assert!(matches!(
            list_resp.result,
            ResponseResult::Ok {
                data: Response::Messages(ref rows)
            } if rows.len() == 1
        ));

        let read_resp = send_request(
            &sock,
            2,
            Request::ReadMessage {
                account: acc_id,
                folder: all_mail.clone(),
                uid: all_mail_uid,
            },
        )
        .await;
        assert!(matches!(
            read_resp.result,
            ResponseResult::Ok {
                data: Response::Message(ref d)
            } if d.summary.folder == all_mail
                && d.summary.uid == all_mail_uid
                && d.text_body.as_deref() == Some("Invoice body cached in INBOX")
        ));
        assert_eq!(fetch_calls.load(Ordering::SeqCst), 0);

        handle.shutdown();
        handle.wait().await.unwrap();
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn draft_supports_incomplete_content_replace_uid_and_delete() {
        use mail_core::MailBackend;
        use std::collections::HashMap;
        use std::future::Future;
        use std::sync::{Arc, Mutex};

        struct DraftBackend {
            next_uid: u32,
            drafts_folder: FolderPath,
            saved: Arc<Mutex<Vec<(u32, OutgoingMessage)>>>,
            deleted: Arc<Mutex<Vec<(FolderPath, u32)>>>,
        }

        impl MailBackend for DraftBackend {
            fn list_folders(
                &mut self,
            ) -> impl Future<Output = Result<Vec<mail_core::Folder>, MailError>> + Send
            {
                std::future::ready(Ok(Vec::new()))
            }

            fn fetch_summaries(
                &mut self,
                _folder: &FolderPath,
                _limit: u32,
                _offset: u32,
            ) -> impl Future<Output = Result<Vec<MessageSummary>, MailError>> + Send {
                std::future::ready(Ok(Vec::new()))
            }

            fn fetch_message(
                &mut self,
                folder: &FolderPath,
                uid: MessageUid,
            ) -> impl Future<Output = Result<MessageDetail, MailError>> + Send {
                std::future::ready(Err(MailError::MessageNotFound {
                    folder: folder.clone(),
                    uid,
                }))
            }

            fn save_draft(
                &mut self,
                folder: Option<&FolderPath>,
                message: &OutgoingMessage,
            ) -> impl Future<Output = Result<(FolderPath, MessageUid), MailError>> + Send
            {
                let target = folder
                    .cloned()
                    .unwrap_or_else(|| self.drafts_folder.clone());
                let uid = self.next_uid;
                self.next_uid += 1;
                self.saved.lock().unwrap().push((uid, message.clone()));
                std::future::ready(Ok((target, MessageUid::new(uid).unwrap())))
            }

            fn move_message(
                &mut self,
                _from: &FolderPath,
                _uid: MessageUid,
                _to: &FolderPath,
            ) -> impl Future<Output = Result<Option<MessageUid>, MailError>> + Send {
                std::future::ready(Ok(None))
            }

            fn append_message(
                &mut self,
                _folder: Option<&FolderPath>,
                _raw_rfc5322: &[u8],
            ) -> impl Future<Output = Result<(FolderPath, MessageUid), MailError>> + Send
            {
                std::future::ready(Err(MailError::Internal("unused".to_owned())))
            }

            fn sync_folder(
                &mut self,
                folder: &FolderPath,
                _cursor: Option<&mail_core::SyncCursor>,
            ) -> impl Future<Output = Result<mail_core::SyncReport, MailError>> + Send {
                std::future::ready(Ok(mail_core::SyncReport {
                    folder: folder.clone(),
                    new_messages: Vec::new(),
                    uid_validity_reset: false,
                    cursor: mail_core::SyncCursor {
                        folder: folder.clone(),
                        uid_validity: mail_core::UidValidity::new(1).unwrap(),
                        uid_next: MessageUid::new(1).unwrap(),
                        highest_modseq: None,
                    },
                }))
            }

            fn idle_once(
                &mut self,
                _folder: &FolderPath,
                _timeout: std::time::Duration,
            ) -> impl Future<Output = Result<mail_core::IdleWakeup, MailError>> + Send {
                std::future::ready(Ok(mail_core::IdleWakeup::Timeout))
            }

            fn noop(&mut self) -> impl Future<Output = Result<(), MailError>> + Send {
                std::future::ready(Ok(()))
            }

            fn search_messages(
                &mut self,
                _folder: &FolderPath,
                _query: &str,
                _limit: u32,
            ) -> impl Future<Output = Result<Vec<MessageSummary>, MailError>> + Send {
                std::future::ready(Ok(Vec::new()))
            }

            fn delete_message(
                &mut self,
                folder: &FolderPath,
                uid: MessageUid,
            ) -> impl Future<Output = Result<(), MailError>> + Send {
                self.deleted
                    .lock()
                    .unwrap()
                    .push((folder.clone(), uid.get()));
                std::future::ready(Ok(()))
            }
        }

        let acc_id = AccountId::new("drafttest").unwrap();
        let drafts = FolderPath::new("Drafts").unwrap();
        let saved = Arc::new(Mutex::new(Vec::new()));
        let deleted = Arc::new(Mutex::new(Vec::new()));
        let sock = temp_socket_path("draft-lifecycle");
        let _ = fs::remove_file(&sock);

        let backend = DraftBackend {
            next_uid: 10,
            drafts_folder: drafts.clone(),
            saved: Arc::clone(&saved),
            deleted: Arc::clone(&deleted),
        };
        let handle = start_with_registry(DaemonConfig::in_memory(sock.clone()), {
            let acc_id = acc_id.clone();
            move |store, event_bus, shutdown, tracker| {
                let actor = spawn_account_actor_with_options(
                    acc_id.clone(),
                    backend,
                    store.clone(),
                    event_bus.clone(),
                    shutdown.clone(),
                    tracker,
                    ActorOptions::default(),
                );
                let mut map = HashMap::new();
                map.insert(acc_id, actor);
                ActorRegistry::new(map, Vec::new())
            }
        })
        .await
        .unwrap();

        let store = handle.store();
        store
            .upsert_account(AccountSummary {
                id: acc_id.clone(),
                display_name: "Draft Test".to_owned(),
                email: EmailAddress::address_only("me@example.com").unwrap(),
                protocol: ProtocolKind::ImapSmtp,
            })
            .await
            .unwrap();
        store
            .upsert_folder(
                acc_id.clone(),
                mail_core::Folder {
                    path: drafts.clone(),
                    name: "Drafts".to_owned(),
                    special_use: Some(mail_core::SpecialUse::Drafts),
                    delimiter: Some('/'),
                    selectable: true,
                    unread_count: None,
                    total_count: None,
                },
            )
            .await
            .unwrap();

        // 1. 允许保存无收件人、无主题的半成品草稿（返回 UID 10）
        let incomplete = OutgoingMessage {
            from: None,
            to: vec![],
            cc: vec![],
            bcc: vec![],
            subject: String::new(),
            text_body: Some("half written".to_owned()),
            html_body: None,
            in_reply_to: None,
            references: vec![],
            attachments: vec![],
            save_to: None,
        };
        let r1 = send_request(
            &sock,
            1,
            Request::SaveDraft {
                account: acc_id.clone(),
                folder: None,
                replace_uid: None,
                message: Box::new(incomplete),
            },
        )
        .await;
        assert!(matches!(
            r1.result,
            ResponseResult::Ok {
                data: Response::DraftSaved { uid, .. }
            } if uid.get() == 10
        ));

        // 把 UID 10 放入本地缓存，验证 replace_uid 会同时清理远端和 SQLite
        store
            .upsert_message_summaries(
                acc_id.clone(),
                vec![MessageSummary {
                    folder: drafts.clone(),
                    uid: MessageUid::new(10).unwrap(),
                    message_id: None,
                    subject: String::new(),
                    from: vec![EmailAddress::address_only("me@example.com").unwrap()],
                    to: vec![],
                    date: None,
                    flags: vec![],
                    has_attachments: false,
                    size_bytes: 64,
                    preview: Some("half written".to_owned()),
                }],
            )
            .await
            .unwrap();

        // 2. 指定 replace_uid = 10 保存新版草稿（UID 11），旧草稿 10 应被自动删除
        let updated = OutgoingMessage {
            from: None,
            to: vec![EmailAddress::address_only("bob@example.com").unwrap()],
            cc: vec![],
            bcc: vec![],
            subject: "Updated Draft".to_owned(),
            text_body: Some("full draft".to_owned()),
            html_body: None,
            in_reply_to: None,
            references: vec![],
            attachments: vec![],
            save_to: None,
        };
        let r2 = send_request(
            &sock,
            2,
            Request::SaveDraft {
                account: acc_id.clone(),
                folder: None,
                replace_uid: Some(MessageUid::new(10).unwrap()),
                message: Box::new(updated),
            },
        )
        .await;
        assert!(matches!(
            r2.result,
            ResponseResult::Ok {
                data: Response::DraftSaved { uid, .. }
            } if uid.get() == 11
        ));
        assert_eq!(*deleted.lock().unwrap(), vec![(drafts.clone(), 10)]);
        assert!(
            store
                .get_message(acc_id.clone(), drafts.clone(), MessageUid::new(10).unwrap())
                .await
                .unwrap()
                .is_none()
        );

        // 3. 显式 DeleteMessage 删除 UID 11
        let r3 = send_request(
            &sock,
            3,
            Request::DeleteMessage {
                account: acc_id,
                folder: drafts.clone(),
                uid: MessageUid::new(11).unwrap(),
            },
        )
        .await;
        assert!(matches!(
            r3.result,
            ResponseResult::Ok {
                data: Response::MessageDeleted { uid, .. }
            } if uid.get() == 11
        ));
        assert_eq!(
            *deleted.lock().unwrap(),
            vec![(drafts.clone(), 10), (drafts, 11)]
        );

        handle.shutdown();
        handle.wait().await.unwrap();
    }
}

#[cfg(test)]
#[allow(clippy::too_many_lines, clippy::type_complexity)]
mod attachment_tests {
    use std::collections::HashSet;
    use std::fs;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use mail_core::{
        AccountId, AccountSummary, AttachmentData, AttachmentMeta, EmailAddress, Folder,
        FolderPath, IdleWakeup, MailBackend, MailError, MailSender, MessageDetail, MessageSummary,
        MessageUid, OutgoingMessage, ProtocolKind, SecretValue, SyncCursor, SyncReport,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    use super::*;
    use crate::uploads::UploadStore;

    struct AttachmentTestBackend {
        payload: Vec<u8>,
    }

    #[allow(clippy::unused_async_trait_impl)]
    impl MailBackend for AttachmentTestBackend {
        async fn list_folders(&mut self) -> Result<Vec<Folder>, MailError> {
            Ok(vec![])
        }
        async fn fetch_summaries(
            &mut self,
            _folder: &FolderPath,
            _limit: u32,
            _offset: u32,
        ) -> Result<Vec<MessageSummary>, MailError> {
            Ok(vec![])
        }
        async fn fetch_message(
            &mut self,
            folder: &FolderPath,
            uid: MessageUid,
        ) -> Result<MessageDetail, MailError> {
            Err(MailError::MessageNotFound {
                folder: folder.clone(),
                uid,
            })
        }
        async fn save_draft(
            &mut self,
            _folder: Option<&FolderPath>,
            _message: &OutgoingMessage,
        ) -> Result<(FolderPath, MessageUid), MailError> {
            Ok((FolderPath::new("Drafts")?, MessageUid::new(1)?))
        }
        async fn move_message(
            &mut self,
            _from: &FolderPath,
            _uid: MessageUid,
            _to: &FolderPath,
        ) -> Result<Option<MessageUid>, MailError> {
            Ok(None)
        }
        async fn append_message(
            &mut self,
            folder: Option<&FolderPath>,
            _raw_rfc5322: &[u8],
        ) -> Result<(FolderPath, MessageUid), MailError> {
            Ok((
                folder.cloned().unwrap_or(FolderPath::new("Sent")?),
                MessageUid::new(2)?,
            ))
        }
        async fn sync_folder(
            &mut self,
            folder: &FolderPath,
            _cursor: Option<&SyncCursor>,
        ) -> Result<SyncReport, MailError> {
            Ok(SyncReport {
                folder: folder.clone(),
                new_messages: vec![],
                uid_validity_reset: false,
                cursor: SyncCursor {
                    folder: folder.clone(),
                    uid_validity: mail_core::UidValidity::new(1)?,
                    uid_next: MessageUid::new(1)?,
                    highest_modseq: None,
                },
            })
        }
        async fn idle_once(
            &mut self,
            _folder: &FolderPath,
            _timeout: Duration,
        ) -> Result<IdleWakeup, MailError> {
            Ok(IdleWakeup::Timeout)
        }
        async fn noop(&mut self) -> Result<(), MailError> {
            Ok(())
        }
        async fn search_messages(
            &mut self,
            _folder: &FolderPath,
            _query: &str,
            _limit: u32,
        ) -> Result<Vec<MessageSummary>, MailError> {
            Ok(vec![])
        }
        async fn fetch_attachment(
            &mut self,
            _folder: &FolderPath,
            _uid: MessageUid,
            part_id: &str,
        ) -> Result<AttachmentData, MailError> {
            if part_id != "1" {
                return Err(MailError::InvalidInput {
                    field: "part_id",
                    reason: "not found".to_owned(),
                });
            }
            Ok(AttachmentData {
                meta: AttachmentMeta {
                    filename: "报告-2026.pdf".to_owned(),
                    content_type: "application/pdf".to_owned(),
                    size_bytes: u64::try_from(self.payload.len()).unwrap(),
                    part_id: part_id.to_owned(),
                },
                bytes: self.payload.clone(),
            })
        }
    }

    struct CapturingSender {
        seen_bytes: Arc<Mutex<Vec<(std::path::PathBuf, Vec<u8>)>>>,
    }

    #[allow(clippy::unused_async_trait_impl)]
    impl MailSender for CapturingSender {
        async fn send(&self, message: &OutgoingMessage) -> Result<Vec<u8>, MailError> {
            let mut captured = self.seen_bytes.lock().unwrap();
            for att in &message.attachments {
                let bytes =
                    fs::read(&att.path).map_err(|err| MailError::Internal(err.to_string()))?;
                captured.push((att.path.clone(), bytes));
            }
            Ok(b"From: me@example.com\r\nSubject: test\r\n\r\nok".to_vec())
        }
    }

    async fn raw_http(addr: std::net::SocketAddr, req_bytes: &[u8]) -> (String, Vec<u8>) {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream.write_all(req_bytes).await.unwrap();
        stream.flush().await.unwrap();
        let mut resp = Vec::new();
        stream.read_to_end(&mut resp).await.unwrap();
        let split = resp.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8_lossy(&resp[..split]).into_owned();
        let body = resp[split + 4..].to_vec();
        (head, body)
    }

    #[tokio::test]
    async fn http_attachment_upload_send_auto_delete_and_lazy_download() {
        let acc_id = AccountId::new("work").unwrap();
        let captured = Arc::new(Mutex::new(Vec::new()));
        let sender_cap = Arc::clone(&captured);
        let download_payload = b"%PDF-1.4 lazy bytes".to_vec();
        let dl_clone = download_payload.clone();
        let token = "test-att-token-123";

        let cfg =
            DaemonConfig::in_memory_http("127.0.0.1:0".to_owned(), Some(SecretValue::new(token)));
        let acc_for_closure = acc_id.clone();
        let handle =
            start_with_actors_and_senders(cfg, move |store, event_bus, shutdown, tracker| {
                let actor = spawn_account_actor(
                    acc_for_closure.clone(),
                    AttachmentTestBackend { payload: dl_clone },
                    store.clone(),
                    event_bus.clone(),
                    shutdown.clone(),
                    tracker,
                );
                let mut actors_map = std::collections::HashMap::new();
                actors_map.insert(acc_for_closure.clone(), actor);
                let mut senders_map = std::collections::HashMap::new();
                senders_map.insert(
                    acc_for_closure,
                    AccountSenderEntry {
                        sender: Arc::new(CapturingSender {
                            seen_bytes: sender_cap,
                        }),
                        rate_limit: Duration::ZERO,
                    },
                );
                (
                    ActorRegistry::new(actors_map, vec![]),
                    SenderRegistry::new(senders_map),
                )
            })
            .await
            .unwrap();

        handle
            .store()
            .upsert_account(AccountSummary {
                id: acc_id.clone(),
                display_name: "Work".to_owned(),
                email: EmailAddress::address_only("me@example.com").unwrap(),
                protocol: ProtocolKind::ImapSmtp,
            })
            .await
            .unwrap();
        let addr = handle.http_addr().unwrap();

        // 1. 懒加载下载附件（带 Bearer Token + 安全响应头）
        let dl_req = format!(
            "GET /api/attachments?account=work&folder=INBOX&uid=7&part_id=1 HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
        );
        let (dl_head, dl_body) = raw_http(addr, dl_req.as_bytes()).await;
        assert!(dl_head.starts_with("HTTP/1.1 200 OK"), "head={dl_head}");
        assert!(dl_head.contains("X-Content-Type-Options: nosniff"));
        assert!(dl_head.contains("Content-Disposition: attachment;"));
        assert!(dl_head.contains("filename*=UTF-8''%E6%8A%A5%E5%91%8A-2026.pdf"));
        assert_eq!(dl_body, download_payload);

        // 2. HTTP /rpc 禁止不经 upload_id 直接引用服务器本地路径
        let bad_rpc = serde_json::json!({
            "id": 1,
            "protocol_version": 1,
            "request": {
                "method": "send_message",
                "params": {
                    "account": "work",
                    "idempotency_key": "k-bad",
                    "message": {
                        "from": null,
                        "to": [{"name": null, "address": "bob@example.com"}],
                        "cc": [],
                        "bcc": [],
                        "subject": "bad",
                        "text_body": "nope",
                        "html_body": null,
                        "in_reply_to": null,
                        "references": [],
                        "attachments": [{"path": "/etc/passwd", "filename": "x", "content_type": null}],
                        "save_to": null
                    }
                }
            }
        })
        .to_string();
        let bad_req = format!(
            "POST /rpc HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bad_rpc}",
            bad_rpc.len()
        );
        let (bad_head, _) = raw_http(addr, bad_req.as_bytes()).await;
        assert!(
            bad_head.starts_with("HTTP/1.1 400 Bad Request"),
            "head={bad_head}"
        );

        // 3. 上传临时附件 -> 通过 DELETE 主动删除
        let tmp_bytes = b"to be deleted";
        let up_req1 = [
            format!(
                "POST /api/attachments/upload?filename=tmp.txt HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                tmp_bytes.len()
            )
            .into_bytes(),
            tmp_bytes.to_vec(),
        ]
        .concat();
        let (up1_head, up1_body) = raw_http(addr, &up_req1).await;
        assert!(up1_head.starts_with("HTTP/1.1 200 OK"), "head={up1_head}");
        let up1_json: serde_json::Value = serde_json::from_slice(&up1_body).unwrap();
        let up1_id = up1_json["upload_id"].as_str().unwrap();

        let remove_req = format!(
            "DELETE /api/attachments/upload?upload_id={up1_id} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
        );
        let (remove_head, remove_body) = raw_http(addr, remove_req.as_bytes()).await;
        assert!(
            remove_head.starts_with("HTTP/1.1 200 OK"),
            "head={remove_head}"
        );
        let remove_json: serde_json::Value = serde_json::from_slice(&remove_body).unwrap();
        assert_eq!(remove_json["deleted"], serde_json::Value::Bool(true));

        // 4. 上传附件 -> 发信 -> 验证发送器收到准确字节 -> 验证临时文件已自动删除
        let file_bytes = b"hello real attachment bytes!".to_vec();
        let up_req2 = [
            format!(
                "POST /api/attachments/upload?filename=doc.txt HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                file_bytes.len()
            )
            .into_bytes(),
            file_bytes.clone(),
        ]
        .concat();
        let (up2_head, up2_body) = raw_http(addr, &up_req2).await;
        assert!(up2_head.starts_with("HTTP/1.1 200 OK"), "head={up2_head}");
        let up2_json: serde_json::Value = serde_json::from_slice(&up2_body).unwrap();
        let up2_id = up2_json["upload_id"].as_str().unwrap().to_owned();

        let send_rpc = serde_json::json!({
            "id": 2,
            "protocol_version": 1,
            "request": {
                "method": "send_message",
                "params": {
                    "account": "work",
                    "idempotency_key": "k-ok-att",
                    "message": {
                        "from": null,
                        "to": [{"name": null, "address": "bob@example.com"}],
                        "cc": [],
                        "bcc": [],
                        "subject": "with attachment",
                        "text_body": "see attached",
                        "html_body": null,
                        "in_reply_to": null,
                        "references": [],
                        "attachments": [{
                            "path": "",
                            "upload_id": up2_id,
                            "filename": "doc.txt",
                            "content_type": "text/plain"
                        }],
                        "save_to": null
                    }
                }
            }
        })
        .to_string();
        let send_req = format!(
            "POST /rpc HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{send_rpc}",
            send_rpc.len()
        );
        let (send_head, send_body) = raw_http(addr, send_req.as_bytes()).await;
        assert!(send_head.starts_with("HTTP/1.1 200 OK"), "head={send_head}");
        let send_json: serde_json::Value = serde_json::from_slice(&send_body).unwrap();
        assert_eq!(send_json["result"]["status"], "ok", "body={send_json}");

        let mut sent_path = None;
        for _ in 0..40 {
            if let Some((path, bytes)) = captured.lock().unwrap().first().cloned() {
                assert_eq!(bytes, file_bytes);
                sent_path = Some(path);
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let sent_path = sent_path.expect("sender should receive uploaded attachment bytes");

        // 等待 OutboxWorker 完成 Sent 状态落盘并自动删除临时上传文件
        for _ in 0..40 {
            if !sent_path.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            !sent_path.exists(),
            "temp upload file should be deleted after send: {}",
            sent_path.display()
        );

        handle.shutdown();
        handle.wait().await.unwrap();
    }

    #[test]
    fn upload_store_purge_orphans_respects_active_ids() {
        let dir = std::env::temp_dir().join(format!("pigeon-purge-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = UploadStore::new(dir.clone());

        let (active_id, active_path, _) = store.create_upload().unwrap();
        let (_stale_id, stale_path, _) = store.create_upload().unwrap();

        let mut active = HashSet::new();
        active.insert(active_id);

        let removed = store.purge_orphans(&active, Duration::ZERO);
        assert_eq!(removed, 1);
        assert!(active_path.exists());
        assert!(!stale_path.exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
