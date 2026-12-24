//! CLI ↔ Daemon 编译期共享的 IPC 协议（Unix Domain Socket + NDJSON Framing）。

use std::env;
use std::path::PathBuf;

pub mod codec;
pub mod envelope;
pub mod event;
pub mod messages;

pub use codec::{CodecError, decode_line, encode_line};
pub use envelope::{RequestEnvelope, ResponseEnvelope, ResponseResult, RpcError};
pub use event::{Event, EventEnvelope};
pub use messages::{
    AccountConnectionState, AccountRuntimeStatus, DaemonStatus, OutboxItem, Request, Response,
};

/// 当前 IPC 协议主版本号。
pub const PROTOCOL_VERSION: u32 = 1;

/// 单条 IPC NDJSON 帧的最大字节数（4 MiB）。
pub const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// 解析默认的 Unix Domain Socket 路径。
///
/// 优先级：`PIGEON_SOCKET` → `$XDG_RUNTIME_DIR/pigeon/pigeon.sock`
/// → `$HOME/.pigeon/pigeon.sock` → `/tmp/pigeon.sock`。
///
/// 注：macOS 上 Unix Socket 路径（`sun_path`）最长只有 104 字节，
/// 因此测试环境或用户名很长时可通过 `PIGEON_SOCKET` 显式指向短路径（如 `/tmp/...`）。
#[must_use]
pub fn default_socket_path() -> PathBuf {
    // 1. 用户或测试通过环境变量显式指定时优先采用。
    if let Some(explicit) = env::var_os("PIGEON_SOCKET").filter(|v| !v.is_empty()) {
        return PathBuf::from(explicit);
    }
    // 2. Linux 等遵循 XDG 规范的环境优先放进临时运行时目录（重启自动清理）。
    if let Some(runtime_dir) = env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(runtime_dir)
            .join("pigeon")
            .join("pigeon.sock");
    }
    // 3. macOS / Windows 通常没有 XDG_RUNTIME_DIR，退回到用户家目录下的隐藏文件夹。
    if let Some(home) = env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
    {
        return PathBuf::from(home).join(".pigeon").join("pigeon.sock");
    }
    // 4. 极端情况下连 HOME/USERPROFILE 都没有时兜底使用系统临时目录。
    env::temp_dir().join("pigeon.sock")
}

#[cfg(test)]
mod tests {
    use mail_core::{
        AccountId, EmailAddress, FolderPath, IdempotencyKey, MailError, MessageSummary, MessageUid,
        OutboxId, OutboxStatus,
    };
    use time::OffsetDateTime;

    use super::*;

    #[test]
    fn request_and_response_envelopes_roundtrip_ndjson() {
        let req = RequestEnvelope::new(
            7,
            Request::ListMessages {
                account: AccountId::new("work").unwrap(),
                folder: FolderPath::new("INBOX").unwrap(),
                limit: 20,
                offset: 0,
            },
        );
        let encoded = encode_line(&req).unwrap();
        assert!(encoded.ends_with(b"\n"));
        assert!(!encoded[..encoded.len() - 1].contains(&b'\n'));

        let decoded: RequestEnvelope = decode_line(&encoded).unwrap();
        assert_eq!(decoded, req);

        let resp = ResponseEnvelope::ok(
            7,
            Response::SendQueued {
                outbox_id: OutboxId::new(101),
                idempotency_key: IdempotencyKey::new("idem-abc").unwrap(),
                status: OutboxStatus::Queued,
            },
        );
        let encoded_resp = encode_line(&resp).unwrap();
        let decoded_resp: ResponseEnvelope = decode_line(&encoded_resp).unwrap();
        assert_eq!(decoded_resp, resp);
    }

    #[test]
    fn event_envelope_roundtrips_ndjson() {
        let ts = OffsetDateTime::from_unix_timestamp(1_760_000_000).unwrap();
        let summary = MessageSummary {
            folder: FolderPath::new("INBOX").unwrap(),
            uid: MessageUid::new(5).unwrap(),
            message_id: None,
            subject: "Hello".to_owned(),
            from: vec![EmailAddress::address_only("alice@example.com").unwrap()],
            to: vec![EmailAddress::address_only("bob@example.com").unwrap()],
            date: Some(ts),
            flags: vec![],
            has_attachments: false,
            size_bytes: 128,
            preview: Some("hi there".to_owned()),
        };
        let event = EventEnvelope::new(
            42,
            ts,
            Event::NewMail {
                account: AccountId::new("personal").unwrap(),
                summary: Box::new(summary),
            },
        );

        let bytes = encode_line(&event).unwrap();
        let decoded: EventEnvelope = decode_line(&bytes).unwrap();
        assert_eq!(decoded, event);
    }

    #[test]
    fn mail_error_converts_to_rpc_error_preserving_semantics() {
        let err = MailError::ConnectionFailed {
            reason: "dns lookup failed".to_owned(),
        };
        let rpc_err = RpcError::from(&err);
        assert_eq!(rpc_err.code, "CONNECTION_FAILED");
        assert_eq!(rpc_err.exit_code, 5);
        assert!(rpc_err.retryable);
        assert!(rpc_err.message.contains("dns lookup failed"));

        let resp = ResponseEnvelope::err(9, err);
        let bytes = encode_line(&resp).unwrap();
        let decoded: ResponseEnvelope = decode_line(&bytes).unwrap();
        assert_eq!(decoded, resp);
    }

    #[test]
    fn codec_rejects_oversized_and_empty_frames() {
        assert!(matches!(
            decode_line::<RequestEnvelope>(b""),
            Err(CodecError::EmptyFrame)
        ));
        assert!(matches!(
            decode_line::<RequestEnvelope>(b"   \r\n"),
            Err(CodecError::EmptyFrame)
        ));

        let oversized = vec![b' '; MAX_FRAME_BYTES + 1];
        assert!(matches!(
            decode_line::<RequestEnvelope>(&oversized),
            Err(CodecError::FrameTooLarge { .. })
        ));

        let big_payload = Request::SaveDraft {
            account: AccountId::new("work").unwrap(),
            folder: None,
            replace_uid: None,
            message: Box::new(mail_core::OutgoingMessage {
                from: None,
                to: vec![],
                cc: vec![],
                bcc: vec![],
                subject: "huge".to_owned(),
                text_body: Some("a".repeat(MAX_FRAME_BYTES)),
                html_body: None,
                in_reply_to: None,
                references: vec![],
                attachments: vec![],
                save_to: None,
            }),
        };
        assert!(matches!(
            encode_line(&RequestEnvelope::new(1, big_payload)),
            Err(CodecError::FrameTooLarge { .. })
        ));
    }

    #[test]
    fn ipc_deserialization_rejects_invalid_account_id() {
        let bad_json = br#"{"id":1,"protocol_version":1,"request":{"method":"list_folders","params":{"account":"   "}}}"#;
        let result = decode_line::<RequestEnvelope>(bad_json);
        assert!(matches!(result, Err(CodecError::InvalidJson(_))));
    }
}
