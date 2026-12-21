//! 面向 Tokio 异步运行时的存储 Actor 句柄（`AsyncMailStore`）。
//!
//! 为什么要单独起一条 OS 线程而不是直接把 `Connection` 放进 `Arc<Mutex<...>>`？
//! 1. `rusqlite` 是同步阻塞 C 库：如果直接在 Tokio 工作线程上执行磁盘 SQLite 查询，
//!    会卡住同一线程上的其它异步任务（如 `IMAP IDLE` 和 Unix Socket 心跳）；
//! 2. `Connection` 不是 `Sync`；用“单条专用 OS 线程独占 `MailStore` + `mpsc` 闭包队列 + `oneshot` 回传结果”
//!    不仅零锁竞争，还天然保证了 SQLite 写事务串行有序、绝不出现锁争抢错误。

use std::path::PathBuf;
use std::thread;

use mail_core::{
    AccountId, AccountSummary, Folder, FolderPath, IdempotencyKey, MailError, MessageDetail,
    MessageSummary, MessageUid, OutboxId, OutboxStatus, OutgoingMessage, SyncCursor,
};
use tokio::sync::{mpsc, oneshot};
use tracing::debug;

use crate::outbox::OutboxRecord;
use crate::store::MailStore;

/// 投递到专用 DB 线程执行的一次性任务闭包。
type StoreJob = Box<dyn FnOnce(&mut MailStore) + Send + 'static>;

/// 默认任务队列容量（提供背压，防止突发请求无限堆积内存）。
const JOB_CHANNEL_CAPACITY: usize = 256;

/// 可低成本克隆的异步存储句柄。
///
/// `Clone` 只会复制 `mpsc::Sender` 句柄，所有请求最终都汇聚到同一条 `pigeon-sqlite` 线程顺序执行。
#[derive(Debug, Clone)]
pub struct AsyncMailStore {
    tx: mpsc::Sender<StoreJob>,
}

impl AsyncMailStore {
    /// 在专用 OS 线程中打开磁盘 SQLite 数据库。
    pub async fn open(path: PathBuf) -> Result<Self, MailError> {
        spawn_store_thread(move || MailStore::open(path)).await
    }

    /// 在专用 OS 线程中打开内存 SQLite 数据库（测试用）。
    pub async fn open_in_memory() -> Result<Self, MailError> {
        spawn_store_thread(MailStore::open_in_memory).await
    }

    /// 把一个同步闭包发往 DB 线程执行，并异步等待其返回值。
    async fn call<R, F>(&self, op: F) -> Result<R, MailError>
    where
        R: Send + 'static,
        F: FnOnce(&mut MailStore) -> Result<R, MailError> + Send + 'static,
    {
        // 每个请求配一根一次性通道 `oneshot`，用来接住 DB 线程算完的结果。
        let (reply_tx, reply_rx) = oneshot::channel();
        let job: StoreJob = Box::new(move |store| {
            let result = op(store);
            // 若调用方因超时或取消提前丢弃了 `reply_rx`，发送失败属正常现象，忽略即可。
            let _ = reply_tx.send(result);
        });

        self.tx
            .send(job)
            .await
            .map_err(|_| MailError::StorageError {
                reason: "sqlite actor thread has stopped".to_owned(),
            })?;

        reply_rx.await.map_err(|_| MailError::StorageError {
            reason: "sqlite actor thread dropped reply channel".to_owned(),
        })?
    }

    /// 新增或更新账号摘要。
    pub async fn upsert_account(&self, account: AccountSummary) -> Result<(), MailError> {
        self.call(move |store| store.upsert_account(&account)).await
    }

    /// 查询单个账号摘要。
    pub async fn get_account(&self, id: AccountId) -> Result<Option<AccountSummary>, MailError> {
        self.call(move |store| store.get_account(&id)).await
    }

    /// 列出全部账号摘要。
    pub async fn list_accounts(&self) -> Result<Vec<AccountSummary>, MailError> {
        self.call(|store| store.list_accounts()).await
    }

    /// 删除指定账号及其级联缓存数据。
    pub async fn delete_account(&self, id: AccountId) -> Result<bool, MailError> {
        self.call(move |store| store.delete_account(&id)).await
    }

    /// 新增或更新文件夹元信息。
    pub async fn upsert_folder(
        &self,
        account_id: AccountId,
        folder: Folder,
    ) -> Result<(), MailError> {
        self.call(move |store| store.upsert_folder(&account_id, &folder))
            .await
    }

    /// 列出指定账号下的文件夹。
    pub async fn list_folders(&self, account_id: AccountId) -> Result<Vec<Folder>, MailError> {
        self.call(move |store| store.list_folders(&account_id))
            .await
    }

    /// 保存或更新目录同步游标。
    pub async fn upsert_sync_cursor(
        &self,
        account_id: AccountId,
        cursor: SyncCursor,
    ) -> Result<(), MailError> {
        self.call(move |store| store.upsert_sync_cursor(&account_id, &cursor))
            .await
    }

    /// 读取指定目录同步游标。
    pub async fn get_sync_cursor(
        &self,
        account_id: AccountId,
        folder: FolderPath,
    ) -> Result<Option<SyncCursor>, MailError> {
        self.call(move |store| store.get_sync_cursor(&account_id, &folder))
            .await
    }

    /// 清空某个目录下的全部缓存邮件。
    pub async fn clear_folder_messages(
        &self,
        account_id: AccountId,
        folder: FolderPath,
    ) -> Result<u64, MailError> {
        self.call(move |store| store.clear_folder_messages(&account_id, &folder))
            .await
    }

    /// 新增或更新一封邮件详情（自动同步 FTS5）。
    pub async fn upsert_message(
        &self,
        account_id: AccountId,
        detail: MessageDetail,
    ) -> Result<(), MailError> {
        self.call(move |store| store.upsert_message(&account_id, &detail))
            .await
    }

    /// 局部更新缓存邮件的 `Seen` / `Flagged` 标记。
    pub async fn update_message_flags(
        &self,
        account_id: AccountId,
        folder: FolderPath,
        uid: MessageUid,
        seen: Option<bool>,
        flagged: Option<bool>,
    ) -> Result<Option<Vec<mail_core::MessageFlag>>, MailError> {
        self.call(move |store| store.update_message_flags(&account_id, &folder, uid, seen, flagged))
            .await
    }

    /// 清理超出上限的旧邮件正文缓存（保留摘要元数据）。
    pub async fn prune_old_bodies(
        &self,
        account_id: AccountId,
        keep_latest: u32,
    ) -> Result<u64, MailError> {
        self.call(move |store| store.prune_old_bodies(&account_id, keep_latest))
            .await
    }

    /// 从本地缓存删除单封邮件。
    pub async fn delete_message(
        &self,
        account_id: AccountId,
        folder: FolderPath,
        uid: MessageUid,
    ) -> Result<bool, MailError> {
        self.call(move |store| store.delete_message(&account_id, &folder, uid))
            .await
    }

    /// 分页列出指定目录下的邮件摘要。
    pub async fn list_messages(
        &self,
        account_id: AccountId,
        folder: FolderPath,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MessageSummary>, MailError> {
        self.call(move |store| store.list_messages(&account_id, &folder, limit, offset))
            .await
    }

    /// 批量写入或刷新邮件摘要元数据（不覆盖已缓存的正文）。
    pub async fn upsert_message_summaries(
        &self,
        account_id: AccountId,
        summaries: Vec<MessageSummary>,
    ) -> Result<(), MailError> {
        self.call(move |store| store.upsert_message_summaries(&account_id, &summaries))
            .await
    }

    /// 读取单封缓存邮件的完整详情。
    pub async fn get_message(
        &self,
        account_id: AccountId,
        folder: FolderPath,
        uid: MessageUid,
    ) -> Result<Option<MessageDetail>, MailError> {
        self.call(move |store| store.get_message(&account_id, &folder, uid))
            .await
    }

    /// 读取单封缓存邮件详情；若当前目录行仅有摘要，则按同账号 `message_id` 跨目录复用正文缓存。
    pub async fn get_message_with_body_fallback(
        &self,
        account_id: AccountId,
        folder: FolderPath,
        uid: MessageUid,
    ) -> Result<Option<MessageDetail>, MailError> {
        self.call(move |store| store.get_message_with_body_fallback(&account_id, &folder, uid))
            .await
    }

    /// 使用 FTS5 全文检索指定账号的邮件。
    pub async fn search_messages(
        &self,
        account_id: AccountId,
        query: String,
        limit: u32,
    ) -> Result<Vec<MessageSummary>, MailError> {
        self.call(move |store| store.search_messages(&account_id, &query, limit))
            .await
    }

    /// 幂等写入 Outbox 发信任务。
    pub async fn enqueue_outbox(
        &self,
        account_id: AccountId,
        idempotency_key: IdempotencyKey,
        message: OutgoingMessage,
    ) -> Result<OutboxRecord, MailError> {
        self.call(move |store| store.enqueue_outbox(&account_id, &idempotency_key, &message))
            .await
    }

    /// 按状态机规则推进 Outbox 状态。
    pub async fn transition_outbox_status(
        &self,
        id: OutboxId,
        next: OutboxStatus,
    ) -> Result<OutboxRecord, MailError> {
        self.call(move |store| store.transition_outbox_status(id, &next))
            .await
    }

    /// 查询单条 Outbox 任务。
    pub async fn get_outbox(&self, id: OutboxId) -> Result<Option<OutboxRecord>, MailError> {
        self.call(move |store| store.get_outbox(id)).await
    }

    /// 列出所有尚未进入终态的 Outbox 任务。
    pub async fn list_pending_outbox(&self, limit: u32) -> Result<Vec<OutboxRecord>, MailError> {
        self.call(move |store| store.list_pending_outbox(limit))
            .await
    }

    /// 列出 Outbox 发信记录（可选仅返回待处理记录）。
    pub async fn list_outbox(
        &self,
        pending_only: bool,
        limit: u32,
    ) -> Result<Vec<OutboxRecord>, MailError> {
        self.call(move |store| store.list_outbox(pending_only, limit))
            .await
    }
}

/// 启动专用 OS 线程 `pigeon-sqlite` 并在内部循环消费闭包任务。
///
/// 当所有 `AsyncMailStore` 句柄都被 Drop 后，`rx.blocking_recv()` 返回 `None`，
/// 线程会自动优雅退出并关闭 SQLite 连接（无需手动 shutdown）。
async fn spawn_store_thread<F>(init: F) -> Result<AsyncMailStore, MailError>
where
    F: FnOnce() -> Result<MailStore, MailError> + Send + 'static,
{
    let (ready_tx, ready_rx) = oneshot::channel();
    let (tx, mut rx) = mpsc::channel::<StoreJob>(JOB_CHANNEL_CAPACITY);

    thread::Builder::new()
        .name("pigeon-sqlite".to_owned())
        .spawn(move || match init() {
            Ok(mut store) => {
                // 初始化成功，通知异步调用方可以开始投递任务了。
                let _ = ready_tx.send(Ok(()));
                while let Some(job) = rx.blocking_recv() {
                    job(&mut store);
                }
                debug!("sqlite actor thread exiting cleanly");
            }
            Err(err) => {
                let _ = ready_tx.send(Err(err));
            }
        })
        .map_err(|err| MailError::StorageError {
            reason: format!("failed to spawn sqlite actor thread: {err}"),
        })?;

    ready_rx.await.map_err(|_| MailError::StorageError {
        reason: "sqlite actor thread failed during initialization".to_owned(),
    })??;

    Ok(AsyncMailStore { tx })
}
