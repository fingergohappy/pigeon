//! Pigeon 常驻守护进程引擎（library crate）。

pub mod config;
pub mod event_bus;
pub mod server;

pub use config::{DEFAULT_EVENT_BUS_CAPACITY, DaemonConfig, StoreLocation};
pub use event_bus::EventBus;
pub use server::{DaemonHandle, run, start};

#[cfg(test)]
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
}
