//! Outbox 后台幂等发信 Worker。
//!
//! 这是 Pigeon 根治“SMTP 成功但写入 Sent 失败导致重复发信”的执行器：
//! - `Queued` / 可重试 `Failed` → 推进 `Sending` → 调 `sender.send()` → **立刻落盘 `Sent`**；
//! - `Sent` → **绝不再调 `sender.send()`**，只调用 `actor.append_sent()` 归档到 `--save-to` 或 `\Sent`；
//! - 归档成功 → 推进终态 `ArchivedInSent`。
//! - 按账号独立维护发信限速时间戳（`rate_limit_ms`），支撑群发限速与断点续发。

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use mail_core::{AccountId, MailError, MailSender, OutgoingMessage};
use mail_protocol::Event;
use mail_store::{AsyncMailStore, OutboxRecord};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tracing::{debug, info, warn};

use crate::actor::ActorRegistry;
use crate::event_bus::EventBus;
use crate::uploads::{UPLOAD_ORPHAN_TTL, UploadStore};

/// 轮询兜底间隔（测试下缩短为 150ms，生产环境 5s）。
#[cfg(not(test))]
const POLL_INTERVAL: Duration = Duration::from_secs(5);
#[cfg(test)]
const POLL_INTERVAL: Duration = Duration::from_millis(150);
/// 单轮最多拉取的待处理 Outbox 条数。
const BATCH_LIMIT: u32 = 32;
/// 孤儿上传临时文件定时清理间隔（15 分钟）。
const ORPHAN_SWEEP_INTERVAL: Duration = Duration::from_mins(15);

/// 用于在注册表中统一保存不同协议发送器（SMTP / Gmail API / 内存测试 Sender）的对象安全包装。
pub trait DynSender: Send + Sync {
    /// 执行一次真正的外发操作，返回已发送的 RFC 5322 原始字节流。
    fn send_boxed<'a>(
        &'a self,
        message: &'a OutgoingMessage,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, MailError>> + Send + 'a>>;
}

impl<S: MailSender> DynSender for S {
    fn send_boxed<'a>(
        &'a self,
        message: &'a OutgoingMessage,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, MailError>> + Send + 'a>> {
        Box::pin(self.send(message))
    }
}

/// 单个账号的发信器与限速参数。
#[derive(Clone)]
pub struct AccountSenderEntry {
    /// 实际执行外发的传输器。
    pub sender: Arc<dyn DynSender>,
    /// 连续发信最小间隔（毫秒），防止群发触发服务商风控。
    pub rate_limit: Duration,
}

/// 所有账号发信器的线程安全注册表（支持运行期热增删）。
#[derive(Clone, Default)]
pub struct SenderRegistry {
    senders: Arc<RwLock<HashMap<AccountId, AccountSenderEntry>>>,
}

impl SenderRegistry {
    /// 根据映射构建发送器注册表。
    #[must_use]
    pub fn new(senders: HashMap<AccountId, AccountSenderEntry>) -> Self {
        Self {
            senders: Arc::new(RwLock::new(senders)),
        }
    }

    /// 查找指定账号的发送器配置（返回克隆，绝不跨 `.await` 持锁）。
    #[must_use]
    pub fn get(&self, account: &AccountId) -> Option<AccountSenderEntry> {
        self.senders
            .read()
            .ok()
            .and_then(|g| g.get(account).cloned())
    }

    /// 新增或替换指定账号的发信器。
    pub fn insert(&self, account: AccountId, entry: AccountSenderEntry) {
        if let Ok(mut g) = self.senders.write() {
            g.insert(account, entry);
        }
    }

    /// 移除指定账号的发信器。
    pub fn remove(&self, account: &AccountId) {
        if let Ok(mut g) = self.senders.write() {
            g.remove(account);
        }
    }
}

/// 启动后台 `OutboxWorker` 任务并登记到 `TaskTracker`。
///
/// 返回 `Arc<Notify>`，RPC Router 每次 `SendMessage` 入队后调用 `notify.notify_one()` 即可秒级触发。
#[must_use]
pub fn spawn_outbox_worker(
    store: AsyncMailStore,
    actors: ActorRegistry,
    senders: SenderRegistry,
    event_bus: EventBus,
    shutdown: CancellationToken,
    tracker: &TaskTracker,
) -> Arc<Notify> {
    spawn_outbox_worker_with_uploads(store, actors, senders, event_bus, None, shutdown, tracker)
}

/// 启动带临时上传自动清理能力的后台 `OutboxWorker`。
#[must_use]
pub(crate) fn spawn_outbox_worker_with_uploads(
    store: AsyncMailStore,
    actors: ActorRegistry,
    senders: SenderRegistry,
    event_bus: EventBus,
    uploads: Option<UploadStore>,
    shutdown: CancellationToken,
    tracker: &TaskTracker,
) -> Arc<Notify> {
    let notify = Arc::new(Notify::new());
    let notify_handle = Arc::clone(&notify);

    tracker.spawn(async move {
        // 内存缓存：记录每条已 `Sent` 但尚未完成归档的报文，避免进程内重试丢失原始字节。
        let mut sent_raw_cache: HashMap<mail_core::OutboxId, Vec<u8>> = HashMap::new();
        // 记录各账号上次成功发信时间，用于 `rate_limit` 限速。
        let mut last_sent_at: HashMap<AccountId, Instant> = HashMap::new();
        let mut last_sweep_at: Option<Instant> = None;

        loop {
            if let Some(upload_store) = uploads.as_ref()
                && last_sweep_at.is_none_or(|t| t.elapsed() >= ORPHAN_SWEEP_INTERVAL)
            {
                sweep_orphan_uploads(&store, upload_store).await;
                last_sweep_at = Some(Instant::now());
            }

            if let Err(err) = drain_pending(
                &store,
                &actors,
                &senders,
                &event_bus,
                uploads.as_ref(),
                &mut sent_raw_cache,
                &mut last_sent_at,
            )
            .await
            {
                warn!(error = %err, "outbox worker drain iteration failed");
            }

            tokio::select! {
                () = shutdown.cancelled() => {
                    debug!("outbox worker stopping due to shutdown");
                    break;
                }
                () = notify_handle.notified() => {}
                () = tokio::time::sleep(POLL_INTERVAL) => {}
            }
        }
    });

    notify
}

/// 清理超时且未被任何待发 Outbox 引用的临时上传文件。
async fn sweep_orphan_uploads(store: &AsyncMailStore, uploads: &UploadStore) {
    let active_ids: HashSet<String> = match store.list_pending_outbox(1000).await {
        Ok(records) => records
            .into_iter()
            .flat_map(|r| r.message.attachments)
            .filter_map(|att| att.upload_id)
            .collect(),
        Err(err) => {
            warn!(error = %err, "failed to list pending outbox for upload orphan sweep");
            return;
        }
    };
    let _ = uploads.purge_orphans(&active_ids, UPLOAD_ORPHAN_TTL);
}

/// 扫描并尝试推进所有尚未到达终态的 Outbox 任务。
async fn drain_pending(
    store: &AsyncMailStore,
    actors: &ActorRegistry,
    senders: &SenderRegistry,
    event_bus: &EventBus,
    uploads: Option<&UploadStore>,
    sent_raw_cache: &mut HashMap<mail_core::OutboxId, Vec<u8>>,
    last_sent_at: &mut HashMap<AccountId, Instant>,
) -> Result<(), MailError> {
    let pending = store.list_pending_outbox(BATCH_LIMIT).await?;
    for record in pending {
        process_single_record(
            store,
            actors,
            senders,
            event_bus,
            uploads,
            sent_raw_cache,
            last_sent_at,
            record,
        )
        .await;
    }
    Ok(())
}

/// 处理单条 Outbox 记录（严格遵守 `Queued -> Sending -> Sent -> ArchivedInSent` 铁律）。
#[allow(clippy::too_many_arguments)]
async fn process_single_record(
    store: &AsyncMailStore,
    actors: &ActorRegistry,
    senders: &SenderRegistry,
    event_bus: &EventBus,
    uploads: Option<&UploadStore>,
    sent_raw_cache: &mut HashMap<mail_core::OutboxId, Vec<u8>>,
    last_sent_at: &mut HashMap<AccountId, Instant>,
    record: OutboxRecord,
) {
    let is_already_sent = matches!(record.status, mail_core::OutboxStatus::Sent);

    // 第 1 阶段：若尚未达到 `Sent`，才允许调用传输层外发（一旦到 `Sent` 永远跳过）。
    let raw_bytes = if is_already_sent {
        sent_raw_cache.get(&record.id).cloned()
    } else {
        let Some(entry) = senders.get(&record.account_id) else {
            return;
        };
        if let Some(prev) = last_sent_at.get(&record.account_id)
            && let Some(wait) = entry.rate_limit.checked_sub(prev.elapsed())
            && !wait.is_zero()
        {
            tokio::time::sleep(wait).await;
        }

        // 先落盘 `Sending`，再真正执行网络发信。
        if matches!(
            record.status,
            mail_core::OutboxStatus::Queued
                | mail_core::OutboxStatus::Failed {
                    retryable: true,
                    ..
                }
        ) {
            let Ok(updated) = store
                .transition_outbox_status(record.id, mail_core::OutboxStatus::Sending)
                .await
            else {
                return;
            };
            publish_outbox_event(event_bus, &updated);
        }

        match entry.sender.send_boxed(&record.message).await {
            Ok(bytes) => {
                last_sent_at.insert(record.account_id.clone(), Instant::now());
                sent_raw_cache.insert(record.id, bytes.clone());
                if let Ok(sent_rec) = store
                    .transition_outbox_status(record.id, mail_core::OutboxStatus::Sent)
                    .await
                {
                    publish_outbox_event(event_bus, &sent_rec);
                }
                // 外发已成功且完整报文已缓存用于归档，立刻删除临时上传文件（绝不影响本地 CLI 附件）。
                if let Some(upload_store) = uploads {
                    upload_store.cleanup_message_uploads(&record.message);
                }
                info!(outbox_id = %record.id, account = %record.account_id, "outbox message sent");
                Some(bytes)
            }
            Err(err) => {
                let retryable = err.is_retryable();
                let fail_status = mail_core::OutboxStatus::Failed {
                    reason: err.to_string(),
                    retryable,
                };
                if let Ok(failed_rec) = store.transition_outbox_status(record.id, fail_status).await
                {
                    publish_outbox_event(event_bus, &failed_rec);
                }
                // 不可重试的永久失败直接清理临时上传文件；可重试错误保留以便下轮重发。
                if !retryable && let Some(upload_store) = uploads {
                    upload_store.cleanup_message_uploads(&record.message);
                }
                warn!(outbox_id = %record.id, error = %err, "outbox send failed");
                return;
            }
        }
    };

    // 第 2 阶段：归档至 `--save-to` 指定目录或 RFC 6154 `\Sent` 目录。
    let Some(bytes) = raw_bytes else {
        // 若进程重启前已 `Sent` 但未留存原始字节，则保持 `Sent` 状态等待人工或后续策略处理，绝不重发！
        return;
    };
    let Some(actor) = actors.get(&record.account_id) else {
        return;
    };
    match actor
        .append_sent(record.message.save_to.clone(), bytes)
        .await
    {
        Ok((folder, uid)) => {
            sent_raw_cache.remove(&record.id);
            if let Ok(done_rec) = store
                .transition_outbox_status(record.id, mail_core::OutboxStatus::ArchivedInSent)
                .await
            {
                publish_outbox_event(event_bus, &done_rec);
            }
            info!(
                outbox_id = %record.id,
                folder = %folder,
                uid = %uid,
                "outbox message archived"
            );
        }
        Err(err) => {
            // 归档失败绝不回退 `Sending`，保留 `Sent` 状态等下轮轮询仅补写归档！
            warn!(
                outbox_id = %record.id,
                error = %err,
                "archive to sent folder failed; will retry archive only without resending"
            );
        }
    }
}

/// 向 `EventBus` 广播 Outbox 状态变更事件。
fn publish_outbox_event(event_bus: &EventBus, record: &OutboxRecord) {
    event_bus.publish(Event::OutboxUpdated {
        account: record.account_id.clone(),
        outbox_id: record.id,
        status: record.status.clone(),
    });
}
