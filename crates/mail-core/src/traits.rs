//! 协议后端与凭证存储核心抽象。

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use crate::error::MailError;
use crate::ids::{AccountId, FolderPath, MessageUid, SecretValue};
use crate::model::{
    AttachmentData, Folder, IdleWakeup, MessageDetail, MessageSummary, OutgoingMessage, SyncCursor,
    SyncReport,
};

/// 邮件协议后端统一异步抽象（IMAP / JMAP / Gmail API / Microsoft Graph）。
///
/// 采用 Rust 原生 RPITIT（Return Position `impl Trait` in Trait）实现零成本抽象，
/// 无需引入 `async-trait` 宏与额外的堆分配（`Box<dyn Future>`）。
///
/// 方法统一接收 `&mut self`：在 Actor-per-Account 模型下，每个账号的连接由
/// 唯一的 `AccountActor` 独占持有，编译期即可保证无锁独占，无需把 IMAP `Session`
/// 塞进 `Arc<Mutex<...>>`。
pub trait MailBackend: Send {
    /// 列出账号下的所有文件夹及 `SPECIAL-USE` 元信息。
    fn list_folders(&mut self) -> impl Future<Output = Result<Vec<Folder>, MailError>> + Send;

    /// 获取指定文件夹下的邮件摘要列表。
    fn fetch_summaries(
        &mut self,
        folder: &FolderPath,
        limit: u32,
        offset: u32,
    ) -> impl Future<Output = Result<Vec<MessageSummary>, MailError>> + Send;

    /// 读取单封邮件完整详情。
    fn fetch_message(
        &mut self,
        folder: &FolderPath,
        uid: MessageUid,
    ) -> impl Future<Output = Result<MessageDetail, MailError>> + Send;

    /// 原位写入标准草稿（例如 IMAP `APPEND` 携带 `\Draft \Seen` 标记）。
    ///
    /// 返回 `(实际写入的目录, 新草稿 UID)`，便于回传 RFC 6154 自动发现的草稿箱路径。
    fn save_draft(
        &mut self,
        folder: Option<&FolderPath>,
        message: &OutgoingMessage,
    ) -> impl Future<Output = Result<(FolderPath, MessageUid), MailError>> + Send;

    /// 将指定邮件从源目录移动到目标目录。
    fn move_message(
        &mut self,
        from: &FolderPath,
        uid: MessageUid,
        to: &FolderPath,
    ) -> impl Future<Output = Result<Option<MessageUid>, MailError>> + Send;

    /// 将已发送的 RFC 5322 原始邮件以 `\Seen` 标记归档至指定目录（缺省时自动发现 `\Sent`）。
    ///
    /// 返回 `(实际写入目录, 新邮件 UID)`。这是 Outbox `Sent -> ArchivedInSent` 阶段的核心能力。
    fn append_message(
        &mut self,
        folder: Option<&FolderPath>,
        raw_rfc5322: &[u8],
    ) -> impl Future<Output = Result<(FolderPath, MessageUid), MailError>> + Send;

    /// 基于本地 [`SyncCursor`] 执行一次目录增量同步与 `UIDVALIDITY` 对账。
    fn sync_folder(
        &mut self,
        folder: &FolderPath,
        cursor: Option<&SyncCursor>,
    ) -> impl Future<Output = Result<SyncReport, MailError>> + Send;

    /// 进入一次受超时保护的推送等待（例如 `IMAP IDLE`）。
    ///
    /// 后端若不支持推送，应返回 `Ok(IdleWakeup::Timeout)` 让 Actor 回退到定时对账。
    fn idle_once(
        &mut self,
        folder: &FolderPath,
        timeout: Duration,
    ) -> impl Future<Output = Result<IdleWakeup, MailError>> + Send;

    /// 进入一次可外部优雅打断的推送等待（收到 `cancel` 时返回 `Ok(IdleWakeup::Interrupted)`）。
    ///
    /// 默认实现通过零 `unsafe` 的 `Pin<Box<_>>` 轮询包装 [`Self::idle_once`]；
    /// `ImapBackend` 等长连接后端可覆写本方法，在打断时发送 `DONE` 以复用 TLS 会话。
    fn idle_once_with_cancel(
        &mut self,
        folder: &FolderPath,
        timeout: Duration,
        cancel: Pin<Box<dyn Future<Output = ()> + Send>>,
    ) -> impl Future<Output = Result<IdleWakeup, MailError>> + Send {
        struct CancelableIdle<F> {
            idle: Pin<Box<F>>,
            cancel: Pin<Box<dyn Future<Output = ()> + Send>>,
        }

        impl<F: Future<Output = Result<IdleWakeup, MailError>>> Future for CancelableIdle<F> {
            type Output = Result<IdleWakeup, MailError>;

            fn poll(
                self: Pin<&mut Self>,
                cx: &mut std::task::Context<'_>,
            ) -> std::task::Poll<Self::Output> {
                let this = self.get_mut();
                if this.cancel.as_mut().poll(cx).is_ready() {
                    return std::task::Poll::Ready(Ok(IdleWakeup::Interrupted));
                }
                this.idle.as_mut().poll(cx)
            }
        }

        CancelableIdle {
            idle: Box::pin(self.idle_once(folder, timeout)),
            cancel,
        }
    }

    /// 发送轻量心跳（如 IMAP `NOOP`）以主动探测 TCP 半开假死连接。
    fn noop(&mut self) -> impl Future<Output = Result<(), MailError>> + Send;

    /// 在远端邮箱执行服务端搜索（如 IMAP `UID SEARCH` / Gmail `X-GM-RAW` / `JMAP` / `Graph`）。
    fn search_messages(
        &mut self,
        folder: &FolderPath,
        query: &str,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<MessageSummary>, MailError>> + Send;

    /// 修改单封邮件的远端标记（如 `\Seen` 已读、`\Flagged` 星标）。
    ///
    /// 默认为空操作，供只读/内存测试后端直接继承。
    fn set_flags(
        &mut self,
        _folder: &FolderPath,
        _uid: MessageUid,
        _seen: Option<bool>,
        _flagged: Option<bool>,
    ) -> impl Future<Output = Result<(), MailError>> + Send {
        std::future::ready(Ok(()))
    }

    /// 永久删除指定目录中的单封邮件（如替换旧草稿、丢弃草稿）。
    ///
    /// 默认为空操作，供只读/内存测试后端直接继承。
    fn delete_message(
        &mut self,
        _folder: &FolderPath,
        _uid: MessageUid,
    ) -> impl Future<Output = Result<(), MailError>> + Send {
        std::future::ready(Ok(()))
    }

    /// 按需懒加载单封邮件的指定附件（不写入 SQLite 缓存）。
    ///
    /// 默认返回不支持错误，供尚未实现附件流式拉取的后端继承。
    fn fetch_attachment(
        &mut self,
        _folder: &FolderPath,
        _uid: MessageUid,
        _part_id: &str,
    ) -> impl Future<Output = Result<AttachmentData, MailError>> + Send {
        std::future::ready(Err(MailError::Internal(
            "attachment download is not supported by this backend".to_owned(),
        )))
    }
}

/// 邮件外发传输层统一异步抽象（SMTP / Gmail API / JMAP）。
///
/// 成功后返回实际发出的 RFC 5322 原始字节流，供 Outbox Worker 在 `Sent` 状态之后
/// 独立归档至 `Sent` 或 `--save-to` 目录（双阶段防重发）。
pub trait MailSender: Send + Sync {
    /// 执行一次真正的外发操作，并返回完整 RFC 5322 报文。
    fn send(
        &self,
        message: &OutgoingMessage,
    ) -> impl Future<Output = Result<Vec<u8>, MailError>> + Send;
}

/// 操作系统 Keychain / 安全凭证存储抽象。
///
/// 仅由 `mail-daemon` 持有和调用，CLI 与 AI Agent 进程永不直接访问敏感凭证。
pub trait SecretStore: Send + Sync {
    /// 读取指定账号的凭证；不存在时返回 `Ok(None)`。
    fn get_secret(&self, account: &AccountId) -> Result<Option<SecretValue>, MailError>;

    /// 写入或覆盖指定账号的凭证。
    fn set_secret(&self, account: &AccountId, secret: &SecretValue) -> Result<(), MailError>;

    /// 删除指定账号的凭证。
    fn delete_secret(&self, account: &AccountId) -> Result<(), MailError>;
}

/// 动态 `OAuth2` `access_token` 提供者（对象安全，可跨 IMAP/SMTP 重连与发信复用）。
///
/// 实现者在每次调用时按需检查过期并静默续期，彻底解决长跑 Daemon 1 小时后 `XOAUTH2` 过期失效的问题。
pub trait AccessTokenProvider: Send + Sync {
    /// 获取当前有效的 `access_token`（必要时触发 `refresh_token` 续期）。
    fn get_access_token(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<SecretValue, MailError>> + Send + '_>>;
}
