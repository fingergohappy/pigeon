//! Actor-per-Account 并发模型：每个邮箱账号由一个独立协程独占协议连接。
//!
//! 设计要点（零 `Arc<Mutex<>>` 锁竞争）：
//! - `AccountActor<B>` 独占 `backend: B`（泛型约束 [`MailBackend`]），
//!   外部只能通过 `mpsc::Sender<ActorCommand>` 发送命令，并用 `oneshot` 接回结果；
//! - 实时状态快照通过 `tokio::sync::watch` 无锁发布，供 `pigeon status` 瞬间读取；
//! - 所有拉取到的目录与邮件自动异步写回 `AsyncMailStore` 本地缓存，并向 `EventBus` 广播事件。

use std::collections::HashMap;

use mail_core::{
    AccountId, Folder, FolderPath, MailBackend, MailError, MessageDetail, MessageSummary,
    MessageUid, OutgoingMessage,
};
use mail_protocol::{AccountConnectionState, AccountRuntimeStatus, Event};
use mail_store::AsyncMailStore;
use tokio::sync::{mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tracing::{debug, warn};

use crate::event_bus::EventBus;

/// Actor 命令队列默认容量（提供背压）。
const ACTOR_QUEUE_CAPACITY: usize = 64;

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
    SaveDraft {
        folder: Option<FolderPath>,
        message: Box<OutgoingMessage>,
        reply: oneshot::Sender<Result<(FolderPath, MessageUid), MailError>>,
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
}

/// 可低成本克隆的账号 Actor 客户端句柄。
#[derive(Debug, Clone)]
pub struct AccountHandle {
    account_id: AccountId,
    tx: mpsc::Sender<ActorCommand>,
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

    /// 请求远端原位写入标准草稿（带 `\Draft \Seen` 标记）。
    pub async fn save_draft(
        &self,
        folder: Option<FolderPath>,
        message: OutgoingMessage,
    ) -> Result<(FolderPath, MessageUid), MailError> {
        let (reply, rx) = oneshot::channel();
        self.send_cmd(ActorCommand::SaveDraft {
            folder,
            message: Box::new(message),
            reply,
        })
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

    /// 向 Actor 队列发送命令（若 Actor 已退出则返回 `AccountNotFound` 或内部错误）。
    async fn send_cmd(&self, cmd: ActorCommand) -> Result<(), MailError> {
        self.tx.send(cmd).await.map_err(|_| {
            MailError::Internal(format!("account actor `{}` has stopped", self.account_id))
        })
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

/// 账号 Actor 注册表（只读字典，供 RPC Router 按 `AccountId` 零锁分发）。
#[derive(Debug, Clone, Default)]
pub struct ActorRegistry {
    handles: HashMap<AccountId, AccountHandle>,
    offline_errors: Vec<AccountRuntimeStatus>,
}

impl ActorRegistry {
    /// 构建注册表，并记录启动期缺少凭证等未能拉起 Actor 的账号错误状态。
    #[must_use]
    pub fn new(
        handles: HashMap<AccountId, AccountHandle>,
        offline_errors: Vec<AccountRuntimeStatus>,
    ) -> Self {
        Self {
            handles,
            offline_errors,
        }
    }

    /// 按账号 ID 查找活跃 Actor 句柄。
    #[must_use]
    pub fn get(&self, account: &AccountId) -> Option<&AccountHandle> {
        self.handles.get(account)
    }

    /// 汇总全部账号（在线 Actor + 离线异常账号）的运行时状态快照。
    #[must_use]
    pub fn statuses(&self) -> Vec<AccountRuntimeStatus> {
        let mut out: Vec<_> = self.handles.values().map(AccountHandle::status).collect();
        out.extend(self.offline_errors.iter().cloned());
        out.sort_by(|a, b| a.account.cmp(&b.account));
        out
    }
}

/// 泛型 `AccountActor`：启动后会一直运行在独立异步任务中，直到取消令牌触发或所有句柄 Drop。
pub fn spawn_account_actor<B>(
    account_id: AccountId,
    mut backend: B,
    store: AsyncMailStore,
    event_bus: EventBus,
    shutdown: CancellationToken,
    tracker: &TaskTracker,
) -> AccountHandle
where
    B: MailBackend + 'static,
{
    let (tx, mut rx) = mpsc::channel::<ActorCommand>(ACTOR_QUEUE_CAPACITY);
    let initial = AccountRuntimeStatus {
        account: account_id.clone(),
        state: AccountConnectionState::Disconnected,
        last_error: None,
    };
    let (status_tx, status_rx) = watch::channel(initial);
    let handle_id = account_id.clone();

    tracker.spawn(async move {
        loop {
            tokio::select! {
                () = shutdown.cancelled() => {
                    debug!(account = %account_id, "account actor stopping due to shutdown");
                    break;
                }
                maybe_cmd = rx.recv() => {
                    let Some(cmd) = maybe_cmd else {
                        break;
                    };
                    set_state(
                        &account_id,
                        &status_tx,
                        &event_bus,
                        AccountConnectionState::Syncing,
                        None,
                    );
                    let err_msg = execute_command(&account_id, &mut backend, &store, &event_bus, cmd).await;
                    match err_msg {
                        None => set_state(
                            &account_id,
                            &status_tx,
                            &event_bus,
                            AccountConnectionState::Idle,
                            None,
                        ),
                        Some(msg) => set_state(
                            &account_id,
                            &status_tx,
                            &event_bus,
                            AccountConnectionState::Error,
                            Some(msg),
                        ),
                    }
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
        status_rx,
    }
}

/// 在 Actor 独占的 `&mut B` 上执行单条命令，并把结果回写 SQLite 缓存与 `EventBus`。
///
/// 返回 `Some(错误信息)` 表示本次远端操作失败（用于更新账号运行态）。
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
            message,
            reply,
        } => {
            let res = backend.save_draft(folder.as_ref(), &message).await;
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
    }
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
