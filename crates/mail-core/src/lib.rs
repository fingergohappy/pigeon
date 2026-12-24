//! Pigeon 核心领域层：强类型标识、错误体系、领域模型与核心抽象。

pub mod error;
pub mod ids;
pub mod model;
pub mod proxy;
pub mod traits;

pub use error::MailError;
pub use ids::{
    AccountId, EmailAddress, FolderPath, IdempotencyKey, MessageId, MessageUid, ModSeq, OutboxId,
    SecretValue, UidValidity,
};
pub use model::{
    AccountSummary, AttachmentData, AttachmentInput, AttachmentMeta, Folder, IdleWakeup,
    MessageDetail, MessageFlag, MessageSummary, OutboxStatus, OutgoingMessage, ProtocolKind,
    SpecialUse, SyncCursor, SyncReport,
};
#[cfg(feature = "tokio")]
pub use proxy::connect_tcp_maybe_proxy;
pub use proxy::{ProxyConfig, ProxyScheme};
pub use traits::{AccessTokenProvider, MailBackend, MailSender, SecretStore};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_newtypes_validate_and_reject_invalid_values() {
        let valid = AccountId::new("work-gmail").unwrap();
        assert_eq!(valid.as_str(), "work-gmail");
        assert_eq!(valid.to_string(), "work-gmail");

        assert!(AccountId::new("").is_err());
        assert!(AccountId::new("   \t ").is_err());
        assert!(AccountId::new("bad\nid").is_err());
        assert!(AccountId::new("bad\rid").is_err());
        assert!(AccountId::new("bad\0id").is_err());

        assert!(FolderPath::new("INBOX").is_ok());
        assert!(MessageId::new("<abc@example.com>").is_ok());
        assert!(IdempotencyKey::new("idem-001").is_ok());
    }

    #[test]
    fn numeric_newtypes_enforce_nonzero_and_niche_optimization() {
        assert_eq!(size_of::<Option<MessageUid>>(), 4);
        assert_eq!(size_of::<Option<UidValidity>>(), 4);

        assert!(MessageUid::new(0).is_err());
        assert!(UidValidity::new(0).is_err());
        assert_eq!(MessageUid::new(42).unwrap().get(), 42);
        assert_eq!(UidValidity::new(99).unwrap().get(), 99);
        assert_eq!(ModSeq::new(7).get(), 7);
        assert_eq!(OutboxId::new(11).get(), 11);
    }

    #[test]
    fn email_address_validates_format_and_blocks_crlf_injection() {
        let addr = EmailAddress::new(Some("  Alice  ".to_owned()), "alice@example.com").unwrap();
        assert_eq!(addr.name(), Some("Alice"));
        assert_eq!(addr.address(), "alice@example.com");
        assert_eq!(addr.to_string(), "Alice <alice@example.com>");

        let blank_name = EmailAddress::new(Some("   ".to_owned()), "bob@example.com").unwrap();
        assert_eq!(blank_name.name(), None);
        assert_eq!(blank_name.to_string(), "bob@example.com");

        assert!(EmailAddress::address_only("").is_err());
        assert!(EmailAddress::address_only("not-an-email").is_err());
        assert!(EmailAddress::address_only("a@b@c.com").is_err());
        assert!(EmailAddress::address_only("@example.com").is_err());
        assert!(EmailAddress::address_only("alice@").is_err());
        assert!(EmailAddress::address_only("alice @example.com").is_err());
        assert!(EmailAddress::address_only("alice@example.com\r\nBcc: evil@x.com").is_err());
        assert!(
            EmailAddress::new(
                Some("Alice\r\nBcc: evil@x.com".to_owned()),
                "alice@example.com"
            )
            .is_err()
        );
    }

    #[test]
    fn secret_value_redacts_debug_output() {
        let secret = SecretValue::new("super-secret-app-password");
        assert_eq!(secret.expose(), "super-secret-app-password");
        let debug = format!("{secret:?}");
        assert_eq!(debug, "SecretValue(\"[REDACTED]\")");
        assert!(!debug.contains("super-secret"));
    }

    #[test]
    fn mail_error_maps_exit_codes_error_codes_and_retryability() {
        let account = AccountId::new("main").unwrap();
        let folder = FolderPath::new("INBOX").unwrap();
        let uid = MessageUid::new(1).unwrap();

        let cases = [
            (
                MailError::InvalidInput {
                    field: "x",
                    reason: "bad".to_owned(),
                },
                2,
                "INVALID_INPUT",
                false,
            ),
            (
                MailError::AuthFailed {
                    account: account.clone(),
                    reason: "expired".to_owned(),
                },
                3,
                "AUTH_FAILED",
                false,
            ),
            (
                MailError::AccountNotFound(account),
                4,
                "ACCOUNT_NOT_FOUND",
                false,
            ),
            (
                MailError::FolderNotFound(folder.clone()),
                4,
                "FOLDER_NOT_FOUND",
                false,
            ),
            (
                MailError::MessageNotFound { folder, uid },
                4,
                "MESSAGE_NOT_FOUND",
                false,
            ),
            (
                MailError::ConnectionFailed {
                    reason: "timeout".to_owned(),
                },
                5,
                "CONNECTION_FAILED",
                true,
            ),
            (
                MailError::ProtocolError {
                    protocol: "imap",
                    reason: "bad tag".to_owned(),
                },
                5,
                "PROTOCOL_ERROR",
                false,
            ),
            (
                MailError::DaemonUnavailable {
                    socket_path: "/tmp/pigeon.sock".to_owned(),
                    reason: "refused".to_owned(),
                },
                6,
                "DAEMON_UNAVAILABLE",
                true,
            ),
            (
                MailError::StorageError {
                    reason: "locked".to_owned(),
                },
                7,
                "STORAGE_ERROR",
                false,
            ),
            (
                MailError::Conflict {
                    reason: "dup key".to_owned(),
                },
                7,
                "CONFLICT",
                false,
            ),
            (
                MailError::Internal("boom".to_owned()),
                1,
                "INTERNAL_ERROR",
                false,
            ),
        ];

        for (err, expected_exit, expected_code, expected_retryable) in cases {
            assert_eq!(err.exit_code(), expected_exit, "exit_code for {err:?}");
            assert_eq!(err.error_code(), expected_code, "error_code for {err:?}");
            assert_eq!(
                err.is_retryable(),
                expected_retryable,
                "is_retryable for {err:?}"
            );
        }
    }

    #[test]
    fn outbox_status_terminal_detection() {
        assert!(!OutboxStatus::Queued.is_terminal());
        assert!(!OutboxStatus::Sending.is_terminal());
        assert!(!OutboxStatus::Sent.is_terminal());
        assert!(OutboxStatus::ArchivedInSent.is_terminal());
        assert!(
            !OutboxStatus::Failed {
                reason: "network".to_owned(),
                retryable: true,
            }
            .is_terminal()
        );
        assert!(
            OutboxStatus::Failed {
                reason: "rejected".to_owned(),
                retryable: false,
            }
            .is_terminal()
        );
    }
}
