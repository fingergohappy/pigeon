import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertTriangle,
  Archive,
  ChevronLeft,
  ChevronRight,
  FileEdit,
  Folder as FolderIcon,
  Inbox,
  Layers,
  Mail,
  Paperclip,
  PenSquare,
  Plus,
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
import { AccountsModal } from './components/AccountsModal';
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
const ALL_ACCOUNTS = '__all__';

interface AccountMessage extends MessageSummary {
  accountId: string;
}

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

function sortByDateDesc(list: AccountMessage[]): AccountMessage[] {
  return [...list].sort((a, b) => {
    const ta = a.date ? Date.parse(a.date) : 0;
    const tb = b.date ? Date.parse(b.date) : 0;
    if (ta !== tb) return tb - ta;
    return b.uid - a.uid;
  });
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
  const [showAccountsModal, setShowAccountsModal] = useState(false);
  const [status, setStatus] = useState<DaemonStatus | null>(null);
  const [sseState, setSseState] = useState<SseState>('closed');
  const [authError, setAuthError] = useState<string | null>(null);

  const [accounts, setAccounts] = useState<AccountSummary[]>([]);
  const [activeAccount, setActiveAccount] = useState<string>('');
  const [foldersByAccount, setFoldersByAccount] = useState<Record<string, Folder[]>>({});
  const [activeFolder, setActiveFolder] = useState<string>('INBOX');
  const [view, setView] = useState<'mail' | 'drafts' | 'outbox'>('mail');

  const [messages, setMessages] = useState<AccountMessage[]>([]);
  const [loadingList, setLoadingList] = useState(false);
  const [offset, setOffset] = useState(0);
  const [searchInput, setSearchInput] = useState('');
  const [searchRemote, setSearchRemote] = useState(true);
  const [activeQuery, setActiveQuery] = useState('');

  const [selectedAccountId, setSelectedAccountId] = useState<string>('');
  const [selectedDetail, setSelectedDetail] = useState<MessageDetail | null>(null);
  const [loadingDetail, setLoadingDetail] = useState(false);

  const [outbox, setOutbox] = useState<OutboxItem[]>([]);
  const [outboxPendingOnly, setOutboxPendingOnly] = useState(false);
  const [loadingOutbox, setLoadingOutbox] = useState(false);

  const [composeOpen, setComposeOpen] = useState(false);
  const [composeAccountId, setComposeAccountId] = useState<string>('');
  const [replyTarget, setReplyTarget] = useState<MessageDetail | null>(null);
  const [editDraftTarget, setEditDraftTarget] = useState<MessageDetail | null>(null);
  const [toast, setToast] = useState<string | null>(null);
  const toastTimer = useRef<number | null>(null);

  const isUnified = activeAccount === ALL_ACCOUNTS;
  const activeFolders = isUnified ? [] : foldersByAccount[activeAccount] ?? [];
  const selectedFolders = selectedAccountId ? foldersByAccount[selectedAccountId] ?? [] : [];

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
      setActiveAccount((prev) => {
        if (prev === ALL_ACCOUNTS && accs.length > 1) return prev;
        if (prev && accs.some((a) => a.id === prev)) return prev;
        return accs.length > 1 ? ALL_ACCOUNTS : accs[0]?.id ?? '';
      });
    } catch (err) {
      setStatus(null);
      handleApiError(err);
    }
  }, [activeProfile, handleApiError]);

  const loadFolders = useCallback(
    async (account: string) => {
      if (!account || account === ALL_ACCOUNTS) return;
      try {
        const list = await rpcCall<Folder[]>(activeProfile, 'list_folders', { account });
        setFoldersByAccount((prev) => ({ ...prev, [account]: list }));
      } catch (err) {
        handleApiError(err);
      }
    },
    [activeProfile, handleApiError],
  );

  const loadMessages = useCallback(
    async (
      account: string,
      folder: string,
      nextOffset: number,
      query: string,
      remote: boolean,
      allAccounts: AccountSummary[],
    ) => {
      if (!account) return;
      setLoadingList(true);
      try {
        if (account === ALL_ACCOUNTS) {
          const targets = allAccounts.map((a) => a.id);
          const settled = await Promise.allSettled(
            targets.map(async (accId) => {
              const rows = query.trim()
                ? await rpcCall<MessageSummary[]>(activeProfile, 'search_messages', {
                    account: accId,
                    query: query.trim(),
                    limit: PAGE_SIZE,
                    remote,
                  })
                : await rpcCall<MessageSummary[]>(activeProfile, 'list_messages', {
                    account: accId,
                    folder: 'INBOX',
                    limit: PAGE_SIZE,
                    offset: nextOffset,
                  });
              return rows.map((r): AccountMessage => ({ ...r, accountId: accId }));
            }),
          );
          const merged: AccountMessage[] = [];
          for (const res of settled) {
            if (res.status === 'fulfilled') merged.push(...res.value);
          }
          setMessages(sortByDateDesc(merged));
          return;
        }

        const rows = query.trim()
          ? await rpcCall<MessageSummary[]>(activeProfile, 'search_messages', {
              account,
              query: query.trim(),
              limit: PAGE_SIZE,
              remote,
            })
          : await rpcCall<MessageSummary[]>(activeProfile, 'list_messages', {
              account,
              folder,
              limit: PAGE_SIZE,
              offset: nextOffset,
            });
        setMessages(rows.map((r): AccountMessage => ({ ...r, accountId: account })));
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

  const findDraftsFolder = useCallback(
    async (accId: string): Promise<string> => {
      let list = foldersByAccount[accId];
      if (!list) {
        try {
          list = await rpcCall<Folder[]>(activeProfile, 'list_folders', { account: accId });
          setFoldersByAccount((prev) => ({ ...prev, [accId]: list! }));
        } catch {
          return 'Drafts';
        }
      }
      const match =
        list.find((f) => f.selectable && f.special_use === 'drafts') ??
        list.find(
          (f) =>
            f.selectable &&
            (/draft/i.test(f.path) || /draft|草稿/i.test(f.name)),
        );
      return match?.path ?? 'Drafts';
    },
    [activeProfile, foldersByAccount],
  );

  const loadDrafts = useCallback(async () => {
    const targets = isUnified
      ? accounts.map((a) => a.id)
      : activeAccount
        ? [activeAccount]
        : [];
    if (targets.length === 0) return;
    setLoadingList(true);
    setMessages([]);
    try {
      const settled = await Promise.allSettled(
        targets.map(async (accId) => {
          const draftFolder = await findDraftsFolder(accId);
          const rows = await rpcCall<MessageSummary[]>(activeProfile, 'list_messages', {
            account: accId,
            folder: draftFolder,
            limit: PAGE_SIZE,
            offset: 0,
          });
          return rows.map((r): AccountMessage => ({ ...r, accountId: accId }));
        }),
      );
      const merged: AccountMessage[] = [];
      for (const res of settled) {
        if (res.status === 'fulfilled') merged.push(...res.value);
      }
      setMessages(sortByDateDesc(merged));
    } catch (err) {
      handleApiError(err);
    } finally {
      setLoadingList(false);
    }
  }, [activeAccount, accounts, isUnified, activeProfile, findDraftsFolder, handleApiError]);

  const openMessage = async (summary: AccountMessage) => {
    if (view === 'outbox') setView('mail');
    setSelectedAccountId(summary.accountId);
    setLoadingDetail(true);
    if (!foldersByAccount[summary.accountId]) {
      void loadFolders(summary.accountId);
    }
    try {
      const detail = await rpcCall<MessageDetail>(activeProfile, 'read_message', {
        account: summary.accountId,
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
    if (activeAccount && activeAccount !== ALL_ACCOUNTS) {
      void loadFolders(activeAccount);
    } else if (activeAccount === ALL_ACCOUNTS) {
      accounts.forEach((acc) => {
        if (!foldersByAccount[acc.id]) void loadFolders(acc.id);
      });
    }
  }, [activeAccount, accounts, foldersByAccount, loadFolders]);

  useEffect(() => {
    if (view === 'drafts') {
      void loadDrafts();
    } else if (view === 'mail' && activeAccount) {
      void loadMessages(activeAccount, activeFolder, offset, activeQuery, searchRemote, accounts);
    }
  }, [view, activeAccount, activeFolder, offset, activeQuery, searchRemote, accounts, loadMessages, loadDrafts]);

  useEffect(() => {
    if (view === 'outbox') {
      void loadOutbox();
    }
  }, [view, loadOutbox]);

  useEffect(() => {
    if (!activeProfile) return;
    const unsub = subscribeEvents(
      activeProfile,
      (ev: EventEnvelope) => {
        const e = ev.event;
        if (e.event === 'new_mail') {
          showToast(`[${e.account}] 新邮件：${e.summary.subject}`);
          if ((isUnified || e.account === activeAccount) && !activeQuery) {
            void loadMessages(activeAccount, activeFolder, offset, '', searchRemote, accounts);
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
    isUnified,
    accounts,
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

  const handleSaveDraft = async (accountId: string, payload: DraftPayload) => {
    const res = await rpcCall<{ folder: string; uid: number }>(activeProfile, 'save_draft', {
      account: accountId,
      folder: null,
      message: buildOutgoing(payload),
    });
    showToast(`草稿已保存到 ${res.folder} (UID ${res.uid})`);
    if (view === 'drafts') void loadDrafts();
  };

  const handleUpsertAccount = async (params: Record<string, unknown>) => {
    await rpcCall(activeProfile, 'upsert_account', params);
    await loadBootstrap();
    if (typeof params.id === 'string') {
      void loadFolders(params.id);
    }
  };

  const handleDeleteAccount = async (accountId: string) => {
    await rpcCall(activeProfile, 'delete_account', { account: accountId });
    setFoldersByAccount((prev) => {
      const next = { ...prev };
      delete next[accountId];
      return next;
    });
    if (selectedAccountId === accountId) {
      setSelectedDetail(null);
      setSelectedAccountId('');
    }
    await loadBootstrap();
  };

  const handleSend = async (
    accountId: string,
    payload: DraftPayload & { idempotencyKey: string },
  ) => {
    await rpcCall(activeProfile, 'send_message', {
      account: accountId,
      idempotency_key: payload.idempotencyKey,
      message: buildOutgoing(payload),
    });
    showToast('已提交至 Outbox 幂等发信队列');
    if (view === 'outbox') void loadOutbox();
  };

  const handleMove = async (accountId: string, detail: MessageDetail, targetFolder: string) => {
    try {
      await rpcCall(activeProfile, 'move_message', {
        account: accountId,
        from: detail.summary.folder,
        uid: detail.summary.uid,
        to: targetFolder,
      });
      setSelectedDetail(null);
      showToast('邮件已移动');
      void loadMessages(activeAccount, activeFolder, offset, activeQuery, searchRemote, accounts);
    } catch (err) {
      handleApiError(err);
    }
  };

  const accountState = (id: string) =>
    status?.accounts.find((a) => a.account === id)?.state ?? 'disconnected';

  return (
    <div className="flex h-full flex-col bg-slate-950 text-slate-100">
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

      <div className="flex min-h-0 flex-1">
        {/* 左栏：多邮箱账号与目录树 */}
        <aside className="flex w-56 shrink-0 flex-col border-r border-slate-800/90 bg-slate-900/40">
          <div className="p-3 pb-2">
            <button
              type="button"
              disabled={accounts.length === 0}
              onClick={() => {
                setReplyTarget(null);
                setEditDraftTarget(null);
                setComposeAccountId(isUnified ? accounts[0]?.id ?? '' : activeAccount);
                setComposeOpen(true);
              }}
              className="flex w-full items-center justify-center gap-2 rounded-xl bg-sky-500 px-3 py-2 text-xs font-semibold text-slate-950 transition hover:bg-sky-400 disabled:opacity-40"
            >
              <PenSquare className="h-3.5 w-3.5" /> 写邮件 / 草稿
            </button>
          </div>

          <nav className="flex-1 space-y-0.5 overflow-y-auto px-2 pb-3">
            <div className="mb-2 space-y-0.5">
              <div className="flex items-center justify-between px-2.5 pb-1 pt-1">
                <span className="text-[10px] font-semibold uppercase tracking-wider text-slate-500">
                  邮箱账号
                </span>
                <button
                  type="button"
                  onClick={() => setShowAccountsModal(true)}
                  className="inline-flex items-center gap-0.5 rounded px-1.5 py-0.5 text-[10px] font-medium text-sky-400 hover:bg-slate-800"
                >
                  <Plus className="h-3 w-3" /> 配置邮箱
                </button>
              </div>
              {accounts.length > 0 && (
                <>
                {accounts.length > 1 && (
                  <button
                    type="button"
                    onClick={() => {
                      setView('mail');
                      setActiveAccount(ALL_ACCOUNTS);
                      setActiveFolder('INBOX');
                      setSelectedDetail(null);
                      setOffset(0);
                    }}
                    className={`flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs transition ${
                      view === 'mail' && isUnified
                        ? 'bg-sky-500/15 font-medium text-sky-300'
                        : 'text-slate-300 hover:bg-slate-800/70'
                    }`}
                  >
                    <Layers className="h-3.5 w-3.5 shrink-0" />
                    <span className="truncate">全部收件箱</span>
                  </button>
                )}
                {accounts.map((acc) => {
                  const active = view === 'mail' && activeAccount === acc.id;
                  return (
                    <button
                      key={acc.id}
                      type="button"
                      onClick={() => {
                        setView('mail');
                        setActiveAccount(acc.id);
                        setActiveFolder('INBOX');
                        setSelectedDetail(null);
                        setOffset(0);
                      }}
                      className={`flex w-full items-center justify-between gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs transition ${
                        active
                          ? 'bg-sky-500/15 font-medium text-sky-300'
                          : 'text-slate-300 hover:bg-slate-800/70'
                      }`}
                    >
                      <span className="flex min-w-0 items-center gap-2">
                        <span
                          className={`h-1.5 w-1.5 shrink-0 rounded-full ${stateDot(accountState(acc.id))}`}
                        />
                        <span className="truncate">{acc.id}</span>
                      </span>
                      <span className="truncate text-[10px] text-slate-500">
                        {acc.email.address.split('@')[0]}
                      </span>
                    </button>
                  );
                })}
                </>
              )}
            </div>

            <div className="my-2 border-t border-slate-800/80" />
            <button
              type="button"
              onClick={() => {
                setView('drafts');
                setMessages([]);
                setSelectedDetail(null);
                setActiveQuery('');
                setSearchInput('');
              }}
              className={`flex w-full items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-xs transition ${
                view === 'drafts'
                  ? 'bg-amber-500/15 font-medium text-amber-300'
                  : 'text-slate-300 hover:bg-slate-800/70'
              }`}
            >
              <FileEdit className="h-4 w-4 shrink-0" />
              <span>草稿箱</span>
            </button>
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

            {!isUnified && activeFolders.length > 0 && (
              <>
                <div className="my-2 border-t border-slate-800/80" />
                <div className="px-2.5 pb-1 text-[10px] font-semibold uppercase tracking-wider text-slate-500">
                  文件夹
                </div>
                {activeFolders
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
              </>
            )}
          </nav>
        </aside>

        {/* 中栏：搜索与邮件列表 / 草稿列表 */}
        {(view === 'mail' || view === 'drafts') && (
          <section className="flex w-80 shrink-0 flex-col border-r border-slate-800/90 bg-slate-950/60 lg:w-96">
            {view === 'drafts' ? (
              <div className="flex items-center justify-between border-b border-slate-800/90 px-3.5 py-3">
                <div className="flex items-center gap-2 text-xs font-semibold text-amber-300">
                  <FileEdit className="h-3.5 w-3.5" />
                  <span>草稿箱（{messages.length}）</span>
                </div>
                <button
                  type="button"
                  onClick={() => void loadDrafts()}
                  className="rounded p-1 text-slate-400 hover:bg-slate-800 hover:text-slate-100"
                  title="刷新草稿"
                >
                  <RefreshCw className={`h-3.5 w-3.5 ${loadingList ? 'animate-spin' : ''}`} />
                </button>
              </div>
            ) : (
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
                        accounts,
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
            )}

            <div className="flex-1 divide-y divide-slate-800/60 overflow-y-auto">
              {loadingList && messages.length === 0 ? (
                <div className="p-6 text-center text-xs text-slate-500">加载中...</div>
              ) : messages.length === 0 ? (
                <div className="p-6 text-center text-xs text-slate-500">
                  {view === 'drafts' ? '当前没有草稿' : '没有匹配的邮件'}
                </div>
              ) : (
                messages.map((m) => {
                  const seen = isSeen(m.flags);
                  const active =
                    selectedAccountId === m.accountId &&
                    selectedDetail?.summary.uid === m.uid &&
                    selectedDetail?.summary.folder === m.folder;
                  return (
                    <button
                      key={`${m.accountId}-${m.folder}-${m.uid}`}
                      type="button"
                      onClick={() => void openMessage(m)}
                      className={`flex w-full flex-col gap-1 px-3.5 py-3 text-left transition ${
                        active ? 'bg-sky-500/10' : 'hover:bg-slate-900/70'
                      }`}
                    >
                      <div className="flex items-center justify-between gap-2">
                        <div className="flex min-w-0 items-center gap-2">
                          {view === 'drafts' ? (
                            <span className="shrink-0 rounded bg-amber-500/15 px-1.5 py-0.5 text-[10px] font-medium text-amber-300 ring-1 ring-amber-500/30">
                              草稿
                            </span>
                          ) : (
                            !seen && <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-sky-400" />
                          )}
                          <span
                            className={`truncate text-xs ${
                              seen && view !== 'drafts'
                                ? 'text-slate-300'
                                : 'font-semibold text-slate-100'
                            }`}
                          >
                            {view === 'drafts'
                              ? `收件人: ${m.to[0] ? formatShortAddress(m.to[0]) : '（未填）'}`
                              : formatShortAddress(m.from[0])}
                          </span>
                          {isUnified && (
                            <span className="shrink-0 rounded bg-slate-800 px-1.5 py-0.5 font-mono text-[9px] text-sky-300">
                              {m.accountId}
                            </span>
                          )}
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
              accountId={selectedAccountId}
              detail={selectedDetail}
              loading={loadingDetail}
              folders={selectedFolders}
              isDraft={
                view === 'drafts' ||
                Boolean(selectedDetail?.summary.flags.includes('draft')) ||
                Boolean(
                  selectedFolders.find((f) => f.path === selectedDetail?.summary.folder)
                    ?.special_use === 'drafts',
                )
              }
              onReply={(accId, detail) => {
                setComposeAccountId(accId);
                setEditDraftTarget(null);
                setReplyTarget(detail);
                setComposeOpen(true);
              }}
              onEditDraft={(accId, detail) => {
                setComposeAccountId(accId);
                setReplyTarget(null);
                setEditDraftTarget(detail);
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

      {showAccountsModal && (
        <AccountsModal
          accounts={accounts}
          statuses={status?.accounts ?? []}
          onUpsert={handleUpsertAccount}
          onDelete={handleDeleteAccount}
          onClose={() => setShowAccountsModal(false)}
        />
      )}

      {composeOpen && (
        <ComposeModal
          accounts={accounts}
          defaultAccountId={composeAccountId || accounts[0]?.id || ''}
          replyTo={replyTarget}
          editDraft={editDraftTarget}
          onSaveDraft={handleSaveDraft}
          onSend={handleSend}
          onClose={() => setComposeOpen(false)}
        />
      )}
    </div>
  );
}
