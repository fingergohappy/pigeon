import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertTriangle,
  Archive,
  ChevronLeft,
  ChevronRight,
  FileEdit,
  Folder as FolderIcon,
  Inbox,
  Mail,
  Paperclip,
  PenSquare,
  RefreshCw,
  Search,
  Send,
  Server,
  Star,
  Trash2,
  Wifi,
  WifiOff,
} from 'lucide-react';
import {
  loadActiveProfileId,
  loadProfiles,
  PigeonApiError,
  rpcCall,
  saveActiveProfileId,
  saveProfiles,
  subscribeEvents,
  type SseState,
} from './api';
import { ComposeModal, type DraftPayload } from './components/ComposeModal';
import { ConnectionModal } from './components/ConnectionModal';
import { MessagePane } from './components/MessagePane';
import { OutboxView } from './components/OutboxView';
import {
  formatDateShort,
  formatShortAddress,
  formatUptime,
  isSeen,
  type AccountSummary,
  type DaemonStatus,
  type EventEnvelope,
  type Folder,
  type MessageDetail,
  type MessageSummary,
  type OutboxItem,
  type ServerProfile,
  type SpecialUse,
} from './types';

const PAGE_SIZE = 25;

function folderIcon(specialUse: SpecialUse | null) {
  switch (specialUse) {
    case 'inbox':
      return <Inbox className="h-4 w-4 shrink-0" />;
    case 'drafts':
      return <FileEdit className="h-4 w-4 shrink-0" />;
    case 'sent':
      return <Send className="h-4 w-4 shrink-0" />;
    case 'trash':
      return <Trash2 className="h-4 w-4 shrink-0" />;
    case 'flagged':
      return <Star className="h-4 w-4 shrink-0" />;
    case 'archive':
    case 'all':
      return <Archive className="h-4 w-4 shrink-0" />;
    case 'junk':
      return <AlertTriangle className="h-4 w-4 shrink-0" />;
    default:
      return <FolderIcon className="h-4 w-4 shrink-0" />;
  }
}

function stateDot(state: string): string {
  switch (state) {
    case 'idle':
      return 'bg-emerald-400';
    case 'connecting':
    case 'syncing':
      return 'bg-sky-400 animate-pulse';
    case 'error':
      return 'bg-rose-400';
    default:
      return 'bg-slate-500';
  }
}

export default function App() {
  const [profiles, setProfiles] = useState<ServerProfile[]>(() => loadProfiles());
  const [activeProfileId, setActiveProfileId] = useState<string>(() =>
    loadActiveProfileId(loadProfiles()),
  );
  const activeProfile = useMemo(
    () => profiles.find((p) => p.id === activeProfileId) ?? profiles[0],
    [profiles, activeProfileId],
  );

  const [showConnModal, setShowConnModal] = useState(false);
  const [status, setStatus] = useState<DaemonStatus | null>(null);
  const [sseState, setSseState] = useState<SseState>('closed');
  const [authError, setAuthError] = useState<string | null>(null);

  const [accounts, setAccounts] = useState<AccountSummary[]>([]);
  const [activeAccount, setActiveAccount] = useState<string>('');
  const [folders, setFolders] = useState<Folder[]>([]);
  const [activeFolder, setActiveFolder] = useState<string>('INBOX');
  const [view, setView] = useState<'mail' | 'outbox'>('mail');

  const [messages, setMessages] = useState<MessageSummary[]>([]);
  const [loadingList, setLoadingList] = useState(false);
  const [offset, setOffset] = useState(0);
  const [searchInput, setSearchInput] = useState('');
  const [searchRemote, setSearchRemote] = useState(true);
  const [activeQuery, setActiveQuery] = useState('');

  const [selectedDetail, setSelectedDetail] = useState<MessageDetail | null>(null);
  const [loadingDetail, setLoadingDetail] = useState(false);

  const [outbox, setOutbox] = useState<OutboxItem[]>([]);
  const [outboxPendingOnly, setOutboxPendingOnly] = useState(false);
  const [loadingOutbox, setLoadingOutbox] = useState(false);

  const [composeOpen, setComposeOpen] = useState(false);
  const [replyTarget, setReplyTarget] = useState<MessageDetail | null>(null);
  const [toast, setToast] = useState<string | null>(null);
  const toastTimer = useRef<number | null>(null);

  const showToast = useCallback((text: string) => {
    setToast(text);
    if (toastTimer.current) window.clearTimeout(toastTimer.current);
    toastTimer.current = window.setTimeout(() => setToast(null), 3500);
  }, []);

  const handleApiError = useCallback(
    (err: unknown) => {
      if (err instanceof PigeonApiError && err.code === 'UNAUTHORIZED') {
        setAuthError('需要有效的 Bearer API Token，点击右上角节点配置填写');
        setShowConnModal(true);
      } else {
        showToast(`错误：${(err as Error).message}`);
      }
    },
    [showToast],
  );

  const loadBootstrap = useCallback(async () => {
    setAuthError(null);
    try {
      const [st, accs] = await Promise.all([
        rpcCall<DaemonStatus>(activeProfile, 'status'),
        rpcCall<AccountSummary[]>(activeProfile, 'list_accounts'),
      ]);
      setStatus(st);
      setAccounts(accs);
      setActiveAccount((prev) => (prev && accs.some((a) => a.id === prev) ? prev : accs[0]?.id ?? ''));
    } catch (err) {
      setStatus(null);
      handleApiError(err);
    }
  }, [activeProfile, handleApiError]);

  const loadFolders = useCallback(
    async (account: string) => {
      if (!account) return;
      try {
        const list = await rpcCall<Folder[]>(activeProfile, 'list_folders', { account });
        setFolders(list);
        const inbox = list.find((f) => f.special_use === 'inbox');
        if (inbox) setActiveFolder((prev) => prev || inbox.path);
      } catch (err) {
        handleApiError(err);
      }
    },
    [activeProfile, handleApiError],
  );

  const loadMessages = useCallback(
    async (account: string, folder: string, nextOffset: number, query: string, remote: boolean) => {
      if (!account) return;
      setLoadingList(true);
      try {
        if (query.trim()) {
          const params: Record<string, unknown> = {
            account,
            query: query.trim(),
            limit: PAGE_SIZE,
            remote,
          };
          const hits = await rpcCall<MessageSummary[]>(activeProfile, 'search_messages', params);
          setMessages(hits);
        } else {
          const list = await rpcCall<MessageSummary[]>(activeProfile, 'list_messages', {
            account,
            folder,
            limit: PAGE_SIZE,
            offset: nextOffset,
          });
          setMessages(list);
        }
      } catch (err) {
        handleApiError(err);
      } finally {
        setLoadingList(false);
      }
    },
    [activeProfile, handleApiError],
  );

  const loadOutbox = useCallback(async () => {
    setLoadingOutbox(true);
    try {
      const items = await rpcCall<OutboxItem[]>(activeProfile, 'list_outbox', {
        pending_only: outboxPendingOnly,
        limit: 50,
      });
      setOutbox(items);
    } catch (err) {
      handleApiError(err);
    } finally {
      setLoadingOutbox(false);
    }
  }, [activeProfile, outboxPendingOnly, handleApiError]);

  const openMessage = async (summary: MessageSummary) => {
    setView('mail');
    setLoadingDetail(true);
    try {
      const detail = await rpcCall<MessageDetail>(activeProfile, 'read_message', {
        account: activeAccount,
        folder: summary.folder,
        uid: summary.uid,
      });
      setSelectedDetail(detail);
    } catch (err) {
      handleApiError(err);
    } finally {
      setLoadingDetail(false);
    }
  };

  useEffect(() => {
    void loadBootstrap();
  }, [loadBootstrap]);

  useEffect(() => {
    if (activeAccount) {
      void loadFolders(activeAccount);
    }
  }, [activeAccount, loadFolders]);

  useEffect(() => {
    if (activeAccount && activeFolder) {
      void loadMessages(activeAccount, activeFolder, offset, activeQuery, searchRemote);
    }
  }, [activeAccount, activeFolder, offset, activeQuery, searchRemote, loadMessages]);

  useEffect(() => {
    if (view === 'outbox') {
      void loadOutbox();
    }
  }, [view, loadOutbox]);

  // 实时 SSE 订阅：收到新邮件 / Outbox 状态变更 / 账号状态变化即时刷新。
  useEffect(() => {
    if (!activeProfile) return;
    const unsub = subscribeEvents(
      activeProfile,
      (ev: EventEnvelope) => {
        const e = ev.event;
        if (e.event === 'new_mail') {
          showToast(`收到新邮件：${e.summary.subject}`);
          if (e.account === activeAccount && !activeQuery) {
            void loadMessages(activeAccount, activeFolder, offset, '', searchRemote);
          }
        } else if (e.event === 'outbox_updated') {
          if (view === 'outbox') void loadOutbox();
        } else if (e.event === 'account_state_changed') {
          setStatus((prev) => {
            if (!prev) return prev;
            const nextAccounts = prev.accounts.map((a) =>
              a.account === e.account ? { ...a, state: e.state, last_error: e.detail } : a,
            );
            return { ...prev, accounts: nextAccounts };
          });
        }
      },
      setSseState,
    );
    return unsub;
  }, [
    activeProfile,
    activeAccount,
    activeFolder,
    offset,
    activeQuery,
    searchRemote,
    view,
    loadMessages,
    loadOutbox,
    showToast,
  ]);

  const handleSaveProfiles = (next: ServerProfile[], nextActiveId: string) => {
    setProfiles(next);
    setActiveProfileId(nextActiveId);
    saveProfiles(next);
    saveActiveProfileId(nextActiveId);
  };

  const handleSearchSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    setOffset(0);
    setActiveQuery(searchInput.trim());
  };

  const clearSearch = () => {
    setSearchInput('');
    setActiveQuery('');
    setOffset(0);
  };

  const buildOutgoing = (payload: DraftPayload) => ({
    from: null,
    to: payload.to.map((address) => ({ name: null, address })),
    cc: payload.cc.map((address) => ({ name: null, address })),
    bcc: [],
    subject: payload.subject,
    text_body: payload.textBody,
    html_body: null,
    in_reply_to: payload.inReplyTo,
    references: payload.references,
    attachments: [],
    save_to: null,
  });

  const handleSaveDraft = async (payload: DraftPayload) => {
    const res = await rpcCall<{ folder: string; uid: number }>(activeProfile, 'save_draft', {
      account: activeAccount,
      folder: null,
      message: buildOutgoing(payload),
    });
    showToast(`草稿已保存到 ${res.folder} (UID ${res.uid})`);
  };

  const handleSend = async (payload: DraftPayload & { idempotencyKey: string }) => {
    await rpcCall(activeProfile, 'send_message', {
      account: activeAccount,
      idempotency_key: payload.idempotencyKey,
      message: buildOutgoing(payload),
    });
    showToast('已提交至 Outbox 幂等发信队列');
    if (view === 'outbox') void loadOutbox();
  };

  const handleMove = async (detail: MessageDetail, targetFolder: string) => {
    try {
      await rpcCall(activeProfile, 'move_message', {
        account: activeAccount,
        from: detail.summary.folder,
        uid: detail.summary.uid,
        to: targetFolder,
      });
      setSelectedDetail(null);
      showToast('邮件已移动');
      void loadMessages(activeAccount, activeFolder, offset, activeQuery, searchRemote);
    } catch (err) {
      handleApiError(err);
    }
  };

  return (
    <div className="flex h-full flex-col bg-slate-950 text-slate-100">
      {/* 顶栏状态条 */}
      <header className="flex h-12 shrink-0 items-center justify-between border-b border-slate-800/90 bg-slate-900/70 px-4 backdrop-blur">
        <div className="flex items-center gap-3">
          <div className="flex items-center gap-2 font-semibold tracking-tight text-slate-100">
            <Mail className="h-4 w-4 text-sky-400" />
            <span>Pigeon</span>
            <span className="rounded bg-slate-800 px-1.5 py-0.5 text-[10px] font-normal text-slate-400">
              WebUI
            </span>
          </div>

          {status && (
            <div className="hidden items-center gap-2 text-xs text-slate-400 md:flex">
              <span className="font-mono">pid={status.pid}</span>
              <span>·</span>
              <span>up {formatUptime(status.uptime_secs)}</span>
              {status.accounts.map((acc) => (
                <span
                  key={acc.account}
                  className="inline-flex items-center gap-1.5 rounded-full bg-slate-800/80 px-2 py-0.5 text-[11px] text-slate-300"
                >
                  <span className={`h-1.5 w-1.5 rounded-full ${stateDot(acc.state)}`} />
                  {acc.account}: {acc.state}
                </span>
              ))}
            </div>
          )}
        </div>

        <div className="flex items-center gap-2">
          <span
            className={`inline-flex items-center gap-1 rounded-full px-2.5 py-1 text-[11px] ring-1 ${
              sseState === 'open'
                ? 'bg-emerald-500/10 text-emerald-300 ring-emerald-500/30'
                : 'bg-slate-800 text-slate-400 ring-slate-700'
            }`}
          >
            {sseState === 'open' ? (
              <Wifi className="h-3 w-3" />
            ) : (
              <WifiOff className="h-3 w-3" />
            )}
            {sseState === 'open' ? '实时推送' : '未连接'}
          </span>

          <button
            type="button"
            onClick={() => setShowConnModal(true)}
            className="flex items-center gap-1.5 rounded-lg border border-slate-700 bg-slate-800/70 px-3 py-1 text-xs font-medium text-slate-200 hover:bg-slate-700"
          >
            <Server className="h-3.5 w-3.5 text-sky-400" />
            <span>{activeProfile.name}</span>
          </button>
        </div>
      </header>

      {authError && (
        <div className="flex items-center justify-between bg-amber-500/10 px-4 py-2 text-xs text-amber-300 ring-1 ring-amber-500/20">
          <span>{authError}</span>
          <button
            type="button"
            onClick={() => setShowConnModal(true)}
            className="rounded bg-amber-500/20 px-2.5 py-1 font-medium hover:bg-amber-500/30"
          >
            配置 Token
          </button>
        </div>
      )}

      {/* 三栏工作台 */}
      <div className="flex min-h-0 flex-1">
        {/* 左栏：账号与目录 */}
        <aside className="flex w-56 shrink-0 flex-col border-r border-slate-800/90 bg-slate-900/40">
          <div className="space-y-2 p-3">
            <button
              type="button"
              disabled={!activeAccount}
              onClick={() => {
                setReplyTarget(null);
                setComposeOpen(true);
              }}
              className="flex w-full items-center justify-center gap-2 rounded-xl bg-sky-500 px-3 py-2 text-xs font-semibold text-slate-950 transition hover:bg-sky-400 disabled:opacity-40"
            >
              <PenSquare className="h-3.5 w-3.5" /> 写邮件 / 草稿
            </button>

            {accounts.length > 0 && (
              <select
                value={activeAccount}
                onChange={(e) => {
                  setActiveAccount(e.target.value);
                  setActiveFolder('INBOX');
                  setSelectedDetail(null);
                  setOffset(0);
                }}
                className="w-full rounded-lg border border-slate-800 bg-slate-950 px-2.5 py-1.5 text-xs text-slate-200 outline-none focus:border-sky-500"
              >
                {accounts.map((acc) => (
                  <option key={acc.id} value={acc.id}>
                    {acc.display_name} ({acc.email.address})
                  </option>
                ))}
              </select>
            )}
          </div>

          <nav className="flex-1 space-y-0.5 overflow-y-auto px-2 pb-3">
            {folders
              .filter((f) => f.selectable)
              .map((f) => {
                const selected = view === 'mail' && activeFolder === f.path;
                return (
                  <button
                    key={f.path}
                    type="button"
                    onClick={() => {
                      setView('mail');
                      setActiveFolder(f.path);
                      setActiveQuery('');
                      setSearchInput('');
                      setOffset(0);
                      setSelectedDetail(null);
                    }}
                    className={`flex w-full items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-xs transition ${
                      selected
                        ? 'bg-sky-500/15 font-medium text-sky-300'
                        : 'text-slate-300 hover:bg-slate-800/70'
                    }`}
                  >
                    {folderIcon(f.special_use)}
                    <span className="truncate">{f.name}</span>
                  </button>
                );
              })}

            <div className="my-2 border-t border-slate-800/80" />
            <button
              type="button"
              onClick={() => setView('outbox')}
              className={`flex w-full items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-xs transition ${
                view === 'outbox'
                  ? 'bg-sky-500/15 font-medium text-sky-300'
                  : 'text-slate-300 hover:bg-slate-800/70'
              }`}
            >
              <Send className="h-4 w-4 shrink-0" />
              <span>Outbox 队列</span>
            </button>
          </nav>
        </aside>

        {/* 中栏：搜索与邮件列表 */}
        {view === 'mail' && (
          <section className="flex w-80 shrink-0 flex-col border-r border-slate-800/90 bg-slate-950/60 lg:w-96">
            <div className="space-y-2 border-b border-slate-800/90 p-3">
              <form onSubmit={handleSearchSubmit} className="relative flex items-center">
                <Search className="pointer-events-none absolute left-2.5 h-3.5 w-3.5 text-slate-500" />
                <input
                  value={searchInput}
                  onChange={(e) => setSearchInput(e.target.value)}
                  placeholder={searchRemote ? '全邮箱远程搜索 (from:thunes)' : '本地 FTS5 毫秒搜索'}
                  className="w-full rounded-lg border border-slate-800 bg-slate-900 py-1.5 pl-8 pr-3 text-xs text-slate-100 outline-none placeholder:text-slate-500 focus:border-sky-500"
                />
              </form>
              <div className="flex items-center justify-between text-[11px]">
                <div className="inline-flex rounded-md bg-slate-900 p-0.5 ring-1 ring-slate-800">
                  <button
                    type="button"
                    onClick={() => setSearchRemote(true)}
                    className={`rounded px-2 py-0.5 font-medium ${
                      searchRemote ? 'bg-sky-500/20 text-sky-300' : 'text-slate-400'
                    }`}
                  >
                    远程全邮箱
                  </button>
                  <button
                    type="button"
                    onClick={() => setSearchRemote(false)}
                    className={`rounded px-2 py-0.5 font-medium ${
                      !searchRemote ? 'bg-sky-500/20 text-sky-300' : 'text-slate-400'
                    }`}
                  >
                    本地缓存
                  </button>
                </div>

                <div className="flex items-center gap-1.5">
                  {activeQuery && (
                    <button
                      type="button"
                      onClick={clearSearch}
                      className="text-sky-400 hover:underline"
                    >
                      清除
                    </button>
                  )}
                  <button
                    type="button"
                    onClick={() =>
                      void loadMessages(
                        activeAccount,
                        activeFolder,
                        offset,
                        activeQuery,
                        searchRemote,
                      )
                    }
                    className="rounded p-1 text-slate-400 hover:bg-slate-800 hover:text-slate-100"
                    title="刷新"
                  >
                    <RefreshCw className={`h-3.5 w-3.5 ${loadingList ? 'animate-spin' : ''}`} />
                  </button>
                </div>
              </div>
            </div>

            <div className="flex-1 overflow-y-auto divide-y divide-slate-800/60">
              {loadingList && messages.length === 0 ? (
                <div className="p-6 text-center text-xs text-slate-500">加载中...</div>
              ) : messages.length === 0 ? (
                <div className="p-6 text-center text-xs text-slate-500">没有匹配的邮件</div>
              ) : (
                messages.map((m) => {
                  const seen = isSeen(m.flags);
                  const active =
                    selectedDetail?.summary.uid === m.uid &&
                    selectedDetail?.summary.folder === m.folder;
                  return (
                    <button
                      key={`${m.folder}-${m.uid}`}
                      type="button"
                      onClick={() => void openMessage(m)}
                      className={`flex w-full flex-col gap-1 px-3.5 py-3 text-left transition ${
                        active ? 'bg-sky-500/10' : 'hover:bg-slate-900/70'
                      }`}
                    >
                      <div className="flex items-center justify-between gap-2">
                        <div className="flex min-w-0 items-center gap-2">
                          {!seen && <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-sky-400" />}
                          <span
                            className={`truncate text-xs ${
                              seen ? 'text-slate-300' : 'font-semibold text-slate-100'
                            }`}
                          >
                            {formatShortAddress(m.from[0])}
                          </span>
                        </div>
                        <span className="shrink-0 text-[10px] text-slate-500">
                          {formatDateShort(m.date)}
                        </span>
                      </div>
                      <div
                        className={`truncate text-xs ${
                          seen ? 'text-slate-400' : 'font-medium text-slate-200'
                        }`}
                      >
                        {m.subject || '（无主题）'}
                      </div>
                      <div className="flex items-center justify-between gap-2">
                        <span className="truncate text-[11px] text-slate-500">
                          {m.preview || `UID ${m.uid}`}
                        </span>
                        {m.has_attachments && (
                          <Paperclip className="h-3 w-3 shrink-0 text-slate-500" />
                        )}
                      </div>
                    </button>
                  );
                })
              )}
            </div>

            {!activeQuery && (
              <div className="flex items-center justify-between border-t border-slate-800/90 px-3 py-2 text-[11px] text-slate-400">
                <span>偏移 {offset}</span>
                <div className="flex gap-1">
                  <button
                    type="button"
                    disabled={offset === 0}
                    onClick={() => setOffset((o) => Math.max(0, o - PAGE_SIZE))}
                    className="rounded p-1 hover:bg-slate-800 disabled:opacity-30"
                  >
                    <ChevronLeft className="h-3.5 w-3.5" />
                  </button>
                  <button
                    type="button"
                    disabled={messages.length < PAGE_SIZE}
                    onClick={() => setOffset((o) => o + PAGE_SIZE)}
                    className="rounded p-1 hover:bg-slate-800 disabled:opacity-30"
                  >
                    <ChevronRight className="h-3.5 w-3.5" />
                  </button>
                </div>
              </div>
            )}
          </section>
        )}

        {/* 右栏：正文阅读或 Outbox 队列 */}
        <main className="min-w-0 flex-1 bg-slate-950">
          {view === 'outbox' ? (
            <OutboxView
              items={outbox}
              pendingOnly={outboxPendingOnly}
              loading={loadingOutbox}
              onTogglePending={setOutboxPendingOnly}
              onRefresh={() => void loadOutbox()}
            />
          ) : (
            <MessagePane
              detail={selectedDetail}
              loading={loadingDetail}
              folders={folders}
              onReply={(detail) => {
                setReplyTarget(detail);
                setComposeOpen(true);
              }}
              onMove={handleMove}
            />
          )}
        </main>
      </div>

      {toast && (
        <div className="fixed right-5 bottom-5 z-50 rounded-xl border border-slate-700 bg-slate-900/95 px-4 py-2.5 text-xs text-slate-100 shadow-xl backdrop-blur">
          {toast}
        </div>
      )}

      {showConnModal && (
        <ConnectionModal
          profiles={profiles}
          activeId={activeProfile.id}
          onSelect={(id) => {
            setActiveProfileId(id);
            saveActiveProfileId(id);
          }}
          onSave={handleSaveProfiles}
          onClose={() => setShowConnModal(false)}
        />
      )}

      {composeOpen && (
        <ComposeModal
          accountId={activeAccount}
          replyTo={replyTarget}
          onSaveDraft={handleSaveDraft}
          onSend={handleSend}
          onClose={() => setComposeOpen(false)}
        />
      )}
    </div>
  );
}
