//! Actor-per-Account 并发模型：每个邮箱账号由一个独立协程独占协议连接。
//!
//! 设计要点（零 `Arc<Mutex<>>` 锁竞争）：
//! - `AccountActor<B>` 独占 `backend: B`（泛型约束 [`MailBackend`]），
//!   外部只能通过 `mpsc::Sender<ActorCommand>` 发送命令，并用 `oneshot` 接回结果；
//! - M5 升级：通过 [`ActorOptions`] 可开启 `IMAP IDLE` 实时推送、超时 `NOOP` 心跳保活、
//!   `UIDVALIDITY` 游标对账以及断线指数退避自动重连；
//! - 实时状态快照通过 `tokio::sync::watch` 无锁发布，供 `pigeon status` 瞬间读取。

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use mail_core::{
    AccountId, AttachmentData, Folder, FolderPath, IdleWakeup, MailBackend, MailError,
    MessageDetail, MessageSummary, MessageUid, OutgoingMessage, SpecialUse,
};
use mail_protocol::{AccountConnectionState, AccountRuntimeStatus, Event};
use mail_store::AsyncMailStore;
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tracing::{debug, warn};

use crate::backoff::ExponentialBackoff;
use crate::event_bus::EventBus;

/// Actor 命令队列默认容量（提供背压）。
const ACTOR_QUEUE_CAPACITY: usize = 64;

/// `AccountActor` 运行时推送、心跳与退避参数。
#[derive(Debug, Clone)]
pub struct ActorOptions {
    /// 是否开启 `IMAP IDLE` 实时推送循环（关闭时仅按 CLI 命令按需连接）。
    pub idle_enabled: bool,
    /// 启动后是否自动执行一次目录列表 + `INBOX` 增量同步（将最近邮件写入 SQLite + `FTS5`）。
    pub initial_sync: bool,
    /// 监听推送的默认目录（通常为 `INBOX`）。
    pub idle_folder: FolderPath,
    /// 单轮 `IDLE` 等待超时（RFC 2177 建议不超过 29 分钟，默认 10 分钟）。
    pub idle_timeout: Duration,
    /// 处理完交互命令后延迟重新进入 `IDLE` 的宽限窗口，避免连续点击反复 `DONE` / `EXAMINE`。
    pub idle_grace: Duration,
    /// 断线重连初始退避时长。
    pub initial_backoff: Duration,
    /// 断线重连最大退避时长。
    pub max_backoff: Duration,
}

impl Default for ActorOptions {
    fn default() -> Self {
        Self {
            idle_enabled: false,
            initial_sync: false,
            idle_folder: FolderPath::new("INBOX").unwrap_or_else(|_| unreachable!()),
            // 缩短至 4 分钟，避免被 NAT / Mihomo Fake-IP TUN 静默掐断成半开连接。
            idle_timeout: Duration::from_secs(240),
            idle_grace: Duration::from_secs(15),
            initial_backoff: Duration::from_secs(2),
            max_backoff: Duration::from_secs(300),
        }
    }
}

/// 外部发往 [`AccountActor`] 的命令消息（每个分支自带一个一次性回包通道 `oneshot`）。
enum ActorCommand {
    ListFolders {
        reply: oneshot::Sender<Result<Vec<Folder>, MailError>>,
    },
    ListMessages {
        folder: FolderPath,
        limit: u32,
        offset: u32,
        reply: oneshot::Sender<Result<Vec<MessageSummary>, MailError>>,
    },
    ReadMessage {
        folder: FolderPath,
        uid: MessageUid,
        reply: oneshot::Sender<Result<MessageDetail, MailError>>,
    },
    FetchAttachment {
        folder: FolderPath,
        uid: MessageUid,
        part_id: String,
        reply: oneshot::Sender<Result<AttachmentData, MailError>>,
    },
    SaveDraft {
        folder: Option<FolderPath>,
        replace_uid: Option<MessageUid>,
        message: Box<OutgoingMessage>,
        reply: oneshot::Sender<Result<(FolderPath, MessageUid), MailError>>,
    },
    DeleteMessage {
        folder: FolderPath,
        uid: MessageUid,
        reply: oneshot::Sender<Result<(), MailError>>,
    },
    MoveMessage {
        from: FolderPath,
        uid: MessageUid,
        to: FolderPath,
        reply: oneshot::Sender<Result<Option<MessageUid>, MailError>>,
    },
    AppendSent {
        folder: Option<FolderPath>,
        raw_rfc5322: Vec<u8>,
        reply: oneshot::Sender<Result<(FolderPath, MessageUid), MailError>>,
    },
    SearchMessages {
        folder: Option<FolderPath>,
        query: String,
        limit: u32,
        reply: oneshot::Sender<Result<Vec<MessageSummary>, MailError>>,
    },
    SetFlags {
        folder: FolderPath,
        uid: MessageUid,
        seen: Option<bool>,
        flagged: Option<bool>,
        reply: oneshot::Sender<Result<(), MailError>>,
    },
}

/// 可低成本克隆的账号 Actor 客户端句柄。
#[derive(Debug, Clone)]
pub struct AccountHandle {
    account_id: AccountId,
    tx: mpsc::Sender<ActorCommand>,
    cmd_notify: Arc<Notify>,
    status_rx: watch::Receiver<AccountRuntimeStatus>,
}

impl AccountHandle {
    /// 读取该账号当前的运行时状态快照（无锁零开销）。
    #[must_use]
    pub fn status(&self) -> AccountRuntimeStatus {
        self.status_rx.borrow().clone()
    }

    /// 请求远端列出目录并同步缓存。
    pub async fn list_folders(&self) -> Result<Vec<Folder>, MailError> {
        let (reply, rx) = oneshot::channel();
        self.send_cmd(ActorCommand::ListFolders { reply }).await?;
        self.recv_reply(rx).await
    }

    /// 请求远端拉取目录摘要列表。
    pub async fn list_messages(
        &self,
        folder: FolderPath,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MessageSummary>, MailError> {
        let (reply, rx) = oneshot::channel();
        self.send_cmd(ActorCommand::ListMessages {
            folder,
            limit,
            offset,
            reply,
        })
        .await?;
        self.recv_reply(rx).await
    }

    /// 请求远端读取单封完整邮件并写入本地 SQLite 缓存。
    pub async fn read_message(
        &self,
        folder: FolderPath,
        uid: MessageUid,
    ) -> Result<MessageDetail, MailError> {
        let (reply, rx) = oneshot::channel();
        self.send_cmd(ActorCommand::ReadMessage { folder, uid, reply })
            .await?;
        self.recv_reply(rx).await
    }

    /// 请求远端按需懒加载单个附件（不写入本地 SQLite 缓存）。
    pub async fn fetch_attachment(
        &self,
        folder: FolderPath,
        uid: MessageUid,
        part_id: String,
    ) -> Result<AttachmentData, MailError> {
        let (reply, rx) = oneshot::channel();
        self.send_cmd(ActorCommand::FetchAttachment {
            folder,
            uid,
            part_id,
            reply,
        })
        .await?;
        self.recv_reply(rx).await
    }

    /// 请求远端原位写入标准草稿（带 `\Draft \Seen` 标记）；若指定 `replace_uid`，保存成功后自动删除旧草稿。
    pub async fn save_draft(
        &self,
        folder: Option<FolderPath>,
        message: OutgoingMessage,
        replace_uid: Option<MessageUid>,
    ) -> Result<(FolderPath, MessageUid), MailError> {
        let (reply, rx) = oneshot::channel();
        self.send_cmd(ActorCommand::SaveDraft {
            folder,
            replace_uid,
            message: Box::new(message),
            reply,
        })
        .await?;
        self.recv_reply(rx).await
    }

    /// 请求远端永久删除指定目录中的单封邮件（并同步清理本地缓存）。
    pub async fn delete_message(
        &self,
        folder: FolderPath,
        uid: MessageUid,
    ) -> Result<(), MailError> {
        let (reply, rx) = oneshot::channel();
        self.send_cmd(ActorCommand::DeleteMessage { folder, uid, reply })
            .await?;
        self.recv_reply(rx).await
    }

    /// 请求远端移动邮件。
    pub async fn move_message(
        &self,
        from: FolderPath,
        uid: MessageUid,
        to: FolderPath,
    ) -> Result<Option<MessageUid>, MailError> {
        let (reply, rx) = oneshot::channel();
        self.send_cmd(ActorCommand::MoveMessage {
            from,
            uid,
            to,
            reply,
        })
        .await?;
        self.recv_reply(rx).await
    }

    /// 请求远端将已发送邮件归档至 `--save-to` 指定目录或 RFC 6154 `\Sent` 目录。
    pub async fn append_sent(
        &self,
        folder: Option<FolderPath>,
        raw_rfc5322: Vec<u8>,
    ) -> Result<(FolderPath, MessageUid), MailError> {
        let (reply, rx) = oneshot::channel();
        self.send_cmd(ActorCommand::AppendSent {
            folder,
            raw_rfc5322,
            reply,
        })
        .await?;
        self.recv_reply(rx).await
    }

    /// 请求远端服务端执行搜索（未指定目录时优先搜索 `SpecialUse::All`，否则回退 `INBOX`）。
    pub async fn search_messages(
        &self,
        folder: Option<FolderPath>,
        query: String,
        limit: u32,
    ) -> Result<Vec<MessageSummary>, MailError> {
        let (reply, rx) = oneshot::channel();
        self.send_cmd(ActorCommand::SearchMessages {
            folder,
            query,
            limit,
            reply,
        })
        .await?;
        self.recv_reply(rx).await
    }

    /// 请求远端修改单封邮件标记（`\Seen` / `\Flagged`）。
    pub async fn set_flags(
        &self,
        folder: FolderPath,
        uid: MessageUid,
        seen: Option<bool>,
        flagged: Option<bool>,
    ) -> Result<(), MailError> {
        let (reply, rx) = oneshot::channel();
        self.send_cmd(ActorCommand::SetFlags {
            folder,
            uid,
            seen,
            flagged,
            reply,
        })
        .await?;
        self.recv_reply(rx).await
    }

    /// 向 Actor 队列发送命令，并立即唤醒可能处于 `IDLE` 中的 Actor。
    async fn send_cmd(&self, cmd: ActorCommand) -> Result<(), MailError> {
        self.tx.send(cmd).await.map_err(|_| {
            MailError::Internal(format!("account actor `{}` has stopped", self.account_id))
        })?;
        self.cmd_notify.notify_one();
        Ok(())
    }

    /// 等待 `oneshot` 应答结果。
    async fn recv_reply<T>(
        &self,
        rx: oneshot::Receiver<Result<T, MailError>>,
    ) -> Result<T, MailError> {
        rx.await.map_err(|_| {
            MailError::Internal(format!(
                "account actor `{}` dropped reply channel",
                self.account_id
            ))
        })?
    }
}

#[derive(Debug, Default)]
struct RegistryInner {
    handles: HashMap<AccountId, (AccountHandle, Option<CancellationToken>)>,
    offline_errors: HashMap<AccountId, AccountRuntimeStatus>,
}

/// 账号 Actor 注册表（支持运行期热注册、替换与移除，绝不跨 `.await` 持锁）。
#[derive(Debug, Clone, Default)]
pub struct ActorRegistry {
    inner: Arc<RwLock<RegistryInner>>,
}

impl ActorRegistry {
    /// 构建注册表，并记录启动期缺少凭证等未能拉起 Actor 的账号错误状态。
    #[must_use]
    pub fn new(
        handles: HashMap<AccountId, AccountHandle>,
        offline_errors: Vec<AccountRuntimeStatus>,
    ) -> Self {
        let mut inner = RegistryInner::default();
        for (id, handle) in handles {
            inner.handles.insert(id, (handle, None));
        }
        for err in offline_errors {
            inner.offline_errors.insert(err.account.clone(), err);
        }
        Self {
            inner: Arc::new(RwLock::new(inner)),
        }
    }

    /// 按账号 ID 查找活跃 Actor 句柄（返回克隆，立即释放读锁）。
    #[must_use]
    pub fn get(&self, account: &AccountId) -> Option<AccountHandle> {
        self.inner
            .read()
            .ok()
            .and_then(|g| g.handles.get(account).map(|(h, _)| h.clone()))
    }

    /// 热新增或替换账号 Actor，若已有旧 Actor 则取消其子令牌。
    pub fn upsert(&self, id: &AccountId, handle: AccountHandle, cancel: CancellationToken) {
        if let Ok(mut g) = self.inner.write() {
            if let Some((_old, Some(old_cancel))) =
                g.handles.insert(id.clone(), (handle, Some(cancel)))
            {
                old_cancel.cancel();
            }
            g.offline_errors.remove(id);
        }
    }

    /// 记录离线异常账号状态（热加载失败时更新）。
    pub fn set_offline_error(&self, status: AccountRuntimeStatus) {
        if let Ok(mut g) = self.inner.write() {
            if let Some((_old, Some(old_cancel))) = g.handles.remove(&status.account) {
                old_cancel.cancel();
            }
            g.offline_errors.insert(status.account.clone(), status);
        }
    }

    /// 热移除账号并取消其后台 Actor。
    pub fn remove(&self, id: &AccountId) {
        if let Ok(mut g) = self.inner.write() {
            if let Some((_old, Some(old_cancel))) = g.handles.remove(id) {
                old_cancel.cancel();
            }
            g.offline_errors.remove(id);
        }
    }

    /// 汇总全部账号（在线 Actor + 离线异常账号）的运行时状态快照。
    #[must_use]
    pub fn statuses(&self) -> Vec<AccountRuntimeStatus> {
        let Ok(g) = self.inner.read() else {
            return Vec::new();
        };
        let mut out: Vec<_> = g.handles.values().map(|(h, _)| h.status()).collect();
        out.extend(g.offline_errors.values().cloned());
        out.sort_by(|a, b| a.account.cmp(&b.account));
        out
    }
}

/// 使用默认参数（按需连接，不主动开启 `IDLE`）启动 `AccountActor`。
pub fn spawn_account_actor<B>(
    account_id: AccountId,
    backend: B,
    store: AsyncMailStore,
    event_bus: EventBus,
    shutdown: CancellationToken,
    tracker: &TaskTracker,
) -> AccountHandle
where
    B: MailBackend + 'static,
{
    spawn_account_actor_with_options(
        account_id,
        backend,
        store,
        event_bus,
        shutdown,
        tracker,
        ActorOptions::default(),
    )
}

/// 使用自定义 [`ActorOptions`] 启动 `AccountActor`（可开启 `IDLE` 推送、心跳与退避重连）。
#[allow(clippy::too_many_lines)]
pub fn spawn_account_actor_with_options<B>(
    account_id: AccountId,
    mut backend: B,
    store: AsyncMailStore,
    event_bus: EventBus,
    shutdown: CancellationToken,
    tracker: &TaskTracker,
    options: ActorOptions,
) -> AccountHandle
where
    B: MailBackend + 'static,
{
    let (tx, mut rx) = mpsc::channel::<ActorCommand>(ACTOR_QUEUE_CAPACITY);
    let cmd_notify = Arc::new(Notify::new());
    let cmd_notify_task = Arc::clone(&cmd_notify);
    let initial = AccountRuntimeStatus {
        account: account_id.clone(),
        state: AccountConnectionState::Disconnected,
        last_error: None,
    };
    let (status_tx, status_rx) = watch::channel(initial);
    let handle_id = account_id.clone();

    tracker.spawn(async move {
        let mut backoff = ExponentialBackoff::new(options.initial_backoff, options.max_backoff);
        let mut pending_backoff: Option<Duration> = None;
        let mut initial_synced = false;
        let mut idle_folder = options.idle_folder.clone();
        let mut idle_resume_at: Option<tokio::time::Instant> = None;

        loop {
            if shutdown.is_cancelled() {
                debug!(account = %account_id, "account actor stopping due to shutdown");
                break;
            }

            // 先非阻塞优先处理 CLI 命令，保证交互请求不会被 `IDLE` 饿死。
            while let Ok(cmd) = rx.try_recv() {
                set_state(
                    &account_id,
                    &status_tx,
                    &event_bus,
                    AccountConnectionState::Syncing,
                    None,
                );
                match execute_command(&account_id, &mut backend, &store, &event_bus, cmd).await {
                    None => {
                        backoff.reset();
                        pending_backoff = None;
                        set_state(
                            &account_id,
                            &status_tx,
                            &event_bus,
                            AccountConnectionState::Idle,
                            None,
                        );
                    }
                    Some(msg) => set_state(
                        &account_id,
                        &status_tx,
                        &event_bus,
                        AccountConnectionState::Error,
                        Some(msg),
                    ),
                }
                if !options.idle_grace.is_zero() {
                    idle_resume_at = Some(tokio::time::Instant::now() + options.idle_grace);
                }
            }

            // 清理已处理命令遗留的 notify permit，若期间又有新命令入队则立即回到顶部处理。
            tokio::select! {
                biased;
                () = cmd_notify_task.notified() => {}
                () = std::future::ready(()) => {}
            }
            if !rx.is_empty() {
                continue;
            }

            if !options.idle_enabled {
                tokio::select! {
                    () = shutdown.cancelled() => break,
                    maybe_cmd = rx.recv() => {
                        let Some(cmd) = maybe_cmd else { break; };
                        handle_single_cmd(&account_id, &mut backend, &store, &event_bus, &status_tx, cmd).await;
                    }
                }
                continue;
            }

            // 处于断线退避窗口时：一边倒计时等待重连，一边仍及时响应退出与 CLI 命令。
            if let Some(delay) = pending_backoff.take() {
                tokio::select! {
                    () = shutdown.cancelled() => break,
                    maybe_cmd = rx.recv() => {
                        let Some(cmd) = maybe_cmd else { break; };
                        handle_single_cmd(&account_id, &mut backend, &store, &event_bus, &status_tx, cmd).await;
                        if !options.idle_grace.is_zero() {
                            idle_resume_at = Some(tokio::time::Instant::now() + options.idle_grace);
                        }
                        continue;
                    }
                    () = tokio::time::sleep(delay) => {}
                }
            }

            // 开启 `initial_sync` 时，启动后立即拉取目录与 INBOX 最近邮件写入 SQLite + FTS5。
            if options.initial_sync && !initial_synced {
                set_state(
                    &account_id,
                    &status_tx,
                    &event_bus,
                    AccountConnectionState::Connecting,
                    None,
                );
                let sync_res = tokio::select! {
                    () = shutdown.cancelled() => break,
                    res = run_initial_sync(&account_id, &mut backend, &store, &event_bus, &mut idle_folder) => res,
                };
                match sync_res {
                    Ok(()) => {
                        initial_synced = true;
                        backoff.reset();
                        set_state(
                            &account_id,
                            &status_tx,
                            &event_bus,
                            AccountConnectionState::Idle,
                            None,
                        );
                    }
                    Err(err) => {
                        let delay = backoff.next_delay();
                        pending_backoff = Some(delay);
                        set_state(
                            &account_id,
                            &status_tx,
                            &event_bus,
                            AccountConnectionState::Error,
                            Some(err.to_string()),
                        );
                        continue;
                    }
                }
            }

            if shutdown.is_cancelled() {
                debug!(account = %account_id, "account actor stopping due to shutdown");
                break;
            }
            if !rx.is_empty() {
                continue;
            }

            // 若刚处理完交互命令，先在宽限窗口内保持当前目录会话，避免连续点击反复 `DONE` / `EXAMINE`。
            if let Some(deadline) = idle_resume_at {
                tokio::select! {
                    () = shutdown.cancelled() => break,
                    maybe_cmd = rx.recv() => {
                        let Some(cmd) = maybe_cmd else { break; };
                        handle_single_cmd(&account_id, &mut backend, &store, &event_bus, &status_tx, cmd).await;
                        if !options.idle_grace.is_zero() {
                            idle_resume_at = Some(tokio::time::Instant::now() + options.idle_grace);
                        }
                        continue;
                    }
                    () = tokio::time::sleep_until(deadline) => {
                        idle_resume_at = None;
                    }
                }
            }

            // 进入一轮可优雅打断的 `IDLE` 监听：收到命令或退出信号时先发 `DONE` 归还 TLS 会话。
            let cancel_shutdown = shutdown.clone();
            let cancel_notify = Arc::clone(&cmd_notify_task);
            let cancel_fut: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> =
                Box::pin(async move {
                    tokio::select! {
                        () = cancel_shutdown.cancelled() => {}
                        () = cancel_notify.notified() => {}
                    }
                });

            match backend
                .idle_once_with_cancel(&idle_folder, options.idle_timeout, cancel_fut)
                .await
            {
                Ok(IdleWakeup::Interrupted) => {}
                Ok(IdleWakeup::MailboxChanged) => {
                    if let Err(err) =
                        reconcile_folder(&account_id, &mut backend, &store, &event_bus, &idle_folder)
                            .await
                    {
                        let delay = backoff.next_delay();
                        pending_backoff = Some(delay);
                        set_state(
                            &account_id,
                            &status_tx,
                            &event_bus,
                            AccountConnectionState::Error,
                            Some(err.to_string()),
                        );
                    } else {
                        backoff.reset();
                        set_state(
                            &account_id,
                            &status_tx,
                            &event_bus,
                            AccountConnectionState::Idle,
                            None,
                        );
                    }
                }
                Ok(IdleWakeup::Timeout) => {
                    // 超时后发一条轻量 `NOOP` 主动探测半开假死连接。
                    if let Err(err) = backend.noop().await {
                        let delay = backoff.next_delay();
                        pending_backoff = Some(delay);
                        set_state(
                            &account_id,
                            &status_tx,
                            &event_bus,
                            AccountConnectionState::Error,
                            Some(err.to_string()),
                        );
                    } else {
                        backoff.reset();
                        set_state(
                            &account_id,
                            &status_tx,
                            &event_bus,
                            AccountConnectionState::Idle,
                            None,
                        );
                    }
                }
                Ok(IdleWakeup::Disconnected) => {
                    let delay = backoff.next_delay();
                    pending_backoff = Some(delay);
                    set_state(
                        &account_id,
                        &status_tx,
                        &event_bus,
                        AccountConnectionState::Error,
                        Some("idle disconnected".to_owned()),
                    );
                }
                Err(err) => {
                    let delay = backoff.next_delay();
                    pending_backoff = Some(delay);
                    set_state(
                        &account_id,
                        &status_tx,
                        &event_bus,
                        AccountConnectionState::Error,
                        Some(err.to_string()),
                    );
                }
            }
        }

        set_state(
            &account_id,
            &status_tx,
            &event_bus,
            AccountConnectionState::Disconnected,
            None,
        );
    });

    AccountHandle {
        account_id: handle_id,
        tx,
        cmd_notify,
        status_rx,
    }
}

/// 启动期执行一次目录同步与默认收件箱对账，确保 `status` 立刻进入 `Idle` 且 `FTS5` 搜索立即可用。
async fn run_initial_sync<B: MailBackend>(
    account_id: &AccountId,
    backend: &mut B,
    store: &AsyncMailStore,
    event_bus: &EventBus,
    idle_folder: &mut FolderPath,
) -> Result<(), MailError> {
    let folders = backend.list_folders().await?;
    for folder in &folders {
        if folder.special_use == Some(SpecialUse::Inbox) {
            *idle_folder = folder.path.clone();
        }
        store
            .upsert_folder(account_id.clone(), folder.clone())
            .await?;
    }
    reconcile_folder(account_id, backend, store, event_bus, idle_folder).await
}

/// 统一执行单条命令并更新账号连接状态快照。
async fn handle_single_cmd<B: MailBackend>(
    account_id: &AccountId,
    backend: &mut B,
    store: &AsyncMailStore,
    event_bus: &EventBus,
    status_tx: &watch::Sender<AccountRuntimeStatus>,
    cmd: ActorCommand,
) {
    set_state(
        account_id,
        status_tx,
        event_bus,
        AccountConnectionState::Syncing,
        None,
    );
    match execute_command(account_id, backend, store, event_bus, cmd).await {
        None => set_state(
            account_id,
            status_tx,
            event_bus,
            AccountConnectionState::Idle,
            None,
        ),
        Some(msg) => set_state(
            account_id,
            status_tx,
            event_bus,
            AccountConnectionState::Error,
            Some(msg),
        ),
    }
}

/// 执行单次目录增量对账：处理 `UIDVALIDITY` 重置、落盘游标与邮件、广播 `NewMail` 与 `SyncCompleted`。
async fn reconcile_folder<B: MailBackend>(
    account_id: &AccountId,
    backend: &mut B,
    store: &AsyncMailStore,
    event_bus: &EventBus,
    folder: &FolderPath,
) -> Result<(), MailError> {
    let cursor = store
        .get_sync_cursor(account_id.clone(), folder.clone())
        .await?;
    let report = backend.sync_folder(folder, cursor.as_ref()).await?;

    if report.uid_validity_reset {
        store
            .clear_folder_messages(account_id.clone(), folder.clone())
            .await?;
    }

    for detail in &report.new_messages {
        store
            .upsert_message(account_id.clone(), detail.clone())
            .await?;
        event_bus.publish(Event::NewMail {
            account: account_id.clone(),
            summary: Box::new(detail.summary.clone()),
        });
    }

    store
        .upsert_sync_cursor(account_id.clone(), report.cursor)
        .await?;
    let updated_count = u32::try_from(report.new_messages.len()).unwrap_or(u32::MAX);
    event_bus.publish(Event::SyncCompleted {
        account: account_id.clone(),
        folder: folder.clone(),
        updated_count,
    });
    Ok(())
}

/// 在 Actor 独占的 `&mut B` 上执行单条命令，并把结果回写 SQLite 缓存与 `EventBus`。
#[allow(clippy::too_many_lines)]
async fn execute_command<B: MailBackend>(
    account_id: &AccountId,
    backend: &mut B,
    store: &AsyncMailStore,
    event_bus: &EventBus,
    cmd: ActorCommand,
) -> Option<String> {
    match cmd {
        ActorCommand::ListFolders { reply } => {
            let res = backend.list_folders().await;
            if let Ok(ref folders) = res {
                for folder in folders {
                    if let Err(err) = store
                        .upsert_folder(account_id.clone(), folder.clone())
                        .await
                    {
                        warn!(account = %account_id, error = %err, "failed to cache folder");
                    }
                }
            }
            let err = res.as_ref().err().map(ToString::to_string);
            let _ = reply.send(res);
            err
        }
        ActorCommand::ListMessages {
            folder,
            limit,
            offset,
            reply,
        } => {
            let res = backend.fetch_summaries(&folder, limit, offset).await;
            if let Ok(ref summaries) = res {
                if !summaries.is_empty()
                    && let Err(err) = store
                        .upsert_message_summaries(account_id.clone(), summaries.clone())
                        .await
                {
                    warn!(account = %account_id, folder = %folder, error = %err, "failed to cache message summaries");
                }
                let count = u32::try_from(summaries.len()).unwrap_or(u32::MAX);
                event_bus.publish(Event::SyncCompleted {
                    account: account_id.clone(),
                    folder,
                    updated_count: count,
                });
            }
            let err = res.as_ref().err().map(ToString::to_string);
            let _ = reply.send(res);
            err
        }
        ActorCommand::ReadMessage { folder, uid, reply } => {
            let res = backend.fetch_message(&folder, uid).await;
            if let Ok(ref detail) = res
                && let Err(err) = store
                    .upsert_message(account_id.clone(), detail.clone())
                    .await
            {
                warn!(account = %account_id, uid = %uid, error = %err, "failed to cache message");
            }
            let err = res.as_ref().err().map(ToString::to_string);
            let _ = reply.send(res);
            err
        }
        ActorCommand::SaveDraft {
            folder,
            replace_uid,
            message,
            reply,
        } => {
            let res = backend.save_draft(folder.as_ref(), &message).await;
            if let Ok((ref saved_folder, new_uid)) = res
                && let Some(old_uid) = replace_uid
                && old_uid != new_uid
            {
                if let Err(err) = backend.delete_message(saved_folder, old_uid).await {
                    warn!(
                        account = %account_id,
                        folder = %saved_folder,
                        old_uid = %old_uid,
                        new_uid = %new_uid,
                        error = %err,
                        "failed to remove previous draft revision on remote"
                    );
                }
                if let Err(err) = store
                    .delete_message(account_id.clone(), saved_folder.clone(), old_uid)
                    .await
                {
                    warn!(
                        account = %account_id,
                        folder = %saved_folder,
                        old_uid = %old_uid,
                        error = %err,
                        "failed to remove previous draft revision from local cache"
                    );
                }
            }
            let err = res.as_ref().err().map(ToString::to_string);
            let _ = reply.send(res);
            err
        }
        ActorCommand::DeleteMessage { folder, uid, reply } => {
            let res = backend.delete_message(&folder, uid).await;
            if res.is_ok()
                && let Err(err) = store.delete_message(account_id.clone(), folder, uid).await
            {
                warn!(account = %account_id, uid = %uid, error = %err, "failed to delete message from local cache");
            }
            let err = res.as_ref().err().map(ToString::to_string);
            let _ = reply.send(res);
            err
        }
        ActorCommand::MoveMessage {
            from,
            uid,
            to,
            reply,
        } => {
            let res = backend.move_message(&from, uid, &to).await;
            let err = res.as_ref().err().map(ToString::to_string);
            let _ = reply.send(res);
            err
        }
        ActorCommand::AppendSent {
            folder,
            raw_rfc5322,
            reply,
        } => {
            let res = backend.append_message(folder.as_ref(), &raw_rfc5322).await;
            let err = res.as_ref().err().map(ToString::to_string);
            let _ = reply.send(res);
            err
        }
        ActorCommand::SearchMessages {
            folder,
            query,
            limit,
            reply,
        } => {
            let target = resolve_search_folder(account_id, backend, store, folder).await;
            let res = backend.search_messages(&target, &query, limit).await;
            let err = res.as_ref().err().map(ToString::to_string);
            let _ = reply.send(res);
            err
        }
        ActorCommand::SetFlags {
            folder,
            uid,
            seen,
            flagged,
            reply,
        } => {
            let res = backend.set_flags(&folder, uid, seen, flagged).await;
            if res.is_ok()
                && let Err(err) = store
                    .update_message_flags(account_id.clone(), folder, uid, seen, flagged)
                    .await
            {
                warn!(account = %account_id, uid = %uid, error = %err, "failed to update local message flags");
            }
            let err = res.as_ref().err().map(ToString::to_string);
            let _ = reply.send(res);
            err
        }
        ActorCommand::FetchAttachment {
            folder,
            uid,
            part_id,
            reply,
        } => {
            // 附件严格懒加载，直接回传原始字节，不写入 SQLite。
            let res = backend.fetch_attachment(&folder, uid, &part_id).await;
            let err = res.as_ref().err().map(ToString::to_string);
            let _ = reply.send(res);
            err
        }
    }
}

/// 解析远端搜索目标目录：显式指定优先，否则优先选择 `SpecialUse::All`（覆盖整个邮箱历史），最终回退 `INBOX`。
async fn resolve_search_folder<B: MailBackend>(
    account_id: &AccountId,
    backend: &mut B,
    store: &AsyncMailStore,
    explicit: Option<FolderPath>,
) -> FolderPath {
    if let Some(folder) = explicit {
        return folder;
    }
    let cached = store
        .list_folders(account_id.clone())
        .await
        .unwrap_or_default();
    let folders = if cached.is_empty() {
        backend.list_folders().await.unwrap_or_default()
    } else {
        cached
    };
    if let Some(all) = folders
        .iter()
        .find(|f| f.selectable && f.special_use == Some(SpecialUse::All))
    {
        return all.path.clone();
    }
    FolderPath::new("INBOX").unwrap_or_else(|_| unreachable!())
}

/// 原子更新 `watch` 状态快照，并在状态变化时向 `EventBus` 广播 `AccountStateChanged`。
fn set_state(
    account_id: &AccountId,
    status_tx: &watch::Sender<AccountRuntimeStatus>,
    event_bus: &EventBus,
    state: AccountConnectionState,
    last_error: Option<String>,
) {
    let next = AccountRuntimeStatus {
        account: account_id.clone(),
        state,
        last_error: last_error.clone(),
    };
    let changed = status_tx.borrow().state != state || status_tx.borrow().last_error != last_error;
    let _ = status_tx.send(next);
    if changed {
        event_bus.publish(Event::AccountStateChanged {
            account: account_id.clone(),
            state,
            detail: last_error,
        });
    }
}
