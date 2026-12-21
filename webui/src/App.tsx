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
  Moon,
  Paperclip,
  PenSquare,
  Plus,
  RefreshCw,
  Search,
  Send,
  Settings,
  Star,
  Sun,
  Trash2,
  X,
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
import { SettingsModal } from './components/SettingsModal';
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
import {
  applyTheme,
  getAvatarTone,
  getInitials,
  loadPrefs,
  loadTheme,
  savePrefs,
  saveTheme,
  type ThemeMode,
  type UserPreferences,
} from './ui';

const PAGE_SIZE = 25;
const ALL_ACCOUNTS = '__all__';

interface AccountMessage extends MessageSummary {
  accountId: string;
}

function folderIcon(specialUse: SpecialUse | null) {
  switch (specialUse) {
    case 'inbox':
      return <Inbox className="h-4 w-4 shrink-0 stroke-[1.75]" />;
    case 'drafts':
      return <FileEdit className="h-4 w-4 shrink-0 stroke-[1.75]" />;
    case 'sent':
      return <Send className="h-4 w-4 shrink-0 stroke-[1.75]" />;
    case 'trash':
      return <Trash2 className="h-4 w-4 shrink-0 stroke-[1.75]" />;
    case 'flagged':
      return <Star className="h-4 w-4 shrink-0 stroke-[1.75]" />;
    case 'archive':
    case 'all':
      return <Archive className="h-4 w-4 shrink-0 stroke-[1.75]" />;
    case 'junk':
      return <AlertTriangle className="h-4 w-4 shrink-0 stroke-[1.75]" />;
    default:
      return <FolderIcon className="h-4 w-4 shrink-0 stroke-[1.75]" />;
  }
}

function stateDotColor(state: string): string {
  switch (state) {
    case 'idle':
      return 'bg-emerald-500';
    case 'connecting':
    case 'syncing':
      return 'bg-blue-500 animate-pulse';
    case 'error':
      return 'bg-rose-500';
    default:
      return 'bg-stone-400';
  }
}

function folderDisplayName(folderPath: string, folders: Folder[]): string {
  if (folderPath.toUpperCase() === 'INBOX') return '收件箱';
  const match = folders.find((f) => f.path === folderPath);
  return match?.name || folderPath;
}

function sortByDateDesc(list: AccountMessage[]): AccountMessage[] {
  return [...list].sort((a, b) => {
    const ta = a.date ? Date.parse(a.date) : 0;
    const tb = b.date ? Date.parse(b.date) : 0;
    if (ta !== tb) return tb - ta;
    return b.uid - a.uid;
  });
}

function ListSkeleton() {
  return (
    <div className="space-y-1 p-2" aria-busy="true" aria-hidden="true">
      {Array.from({ length: 7 }).map((_, i) => (
        <div key={i} className="flex items-start gap-3 rounded-xl px-3 py-2.5">
          <div className="skeleton-bar mt-0.5 h-8 w-8 shrink-0 rounded-full" />
          <div className="min-w-0 flex-1 space-y-2">
            <div className="flex items-center justify-between gap-3">
              <div className="skeleton-bar h-3.5 w-28" />
              <div className="skeleton-bar h-2.5 w-10" />
            </div>
            <div className="skeleton-bar h-3.5 w-4/5" />
            <div className="skeleton-bar h-2.5 w-3/5" />
          </div>
        </div>
      ))}
    </div>
  );
}

export default function App() {
  const [theme, setTheme] = useState<ThemeMode>(() => loadTheme());
  const [prefs, setPrefs] = useState<UserPreferences>(() => loadPrefs());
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
  const [showSettingsModal, setShowSettingsModal] = useState(false);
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
  const searchInputRef = useRef<HTMLInputElement>(null);
  const foldersRef = useRef<Record<string, Folder[]>>({});
  foldersRef.current = foldersByAccount;

  const isUnified = activeAccount === ALL_ACCOUNTS;
  const activeFolders = isUnified ? [] : foldersByAccount[activeAccount] ?? [];
  const selectedFolders = selectedAccountId ? foldersByAccount[selectedAccountId] ?? [] : [];
  const anySyncing = Boolean(
    status?.accounts.some((a) => a.state === 'syncing' || a.state === 'connecting'),
  );

  const isDarkEffective =
    theme === 'dark' ||
    (theme === 'system' &&
      typeof window !== 'undefined' &&
      window.matchMedia?.('(prefers-color-scheme: dark)').matches);

  useEffect(() => {
    applyTheme(theme);
    saveTheme(theme);
  }, [theme]);

  useEffect(() => {
    savePrefs(prefs);
  }, [prefs]);

  const toggleTheme = () => {
    setTheme((prev) => {
      if (prev === 'dark') return 'light';
      if (prev === 'light') return 'dark';
      return isDarkEffective ? 'light' : 'dark';
    });
  };

  const showToast = useCallback((text: string) => {
    setToast(text);
    if (toastTimer.current) window.clearTimeout(toastTimer.current);
    toastTimer.current = window.setTimeout(() => setToast(null), 3500);
  }, []);

  const handleApiError = useCallback(
    (err: unknown) => {
      if (err instanceof PigeonApiError && err.code === 'UNAUTHORIZED') {
        setAuthError('需要有效的 Bearer API Token，点击左下角节点按钮配置');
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
      let list = foldersRef.current[accId];
      if (!list) {
        try {
          list = await rpcCall<Folder[]>(activeProfile, 'list_folders', { account: accId });
          foldersRef.current = { ...foldersRef.current, [accId]: list };
          setFoldersByAccount((prev) => ({ ...prev, [accId]: list! }));
        } catch {
          return 'Drafts';
        }
      }
      const match =
        list.find((f) => f.selectable && f.special_use === 'drafts') ??
        list.find(
          (f) => f.selectable && (/draft/i.test(f.path) || /draft|草稿/i.test(f.name)),
        );
      return match?.path ?? 'Drafts';
    },
    [activeProfile],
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

  const openMessage = useCallback(
    async (summary: AccountMessage) => {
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
    },
    [view, foldersByAccount, loadFolders, activeProfile, handleApiError],
  );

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
  }, [
    view,
    activeAccount,
    activeFolder,
    offset,
    activeQuery,
    searchRemote,
    accounts,
    loadMessages,
    loadDrafts,
  ]);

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
          if ((isUnified || e.account === activeAccount) && !activeQuery && view === 'mail') {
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

  // 键盘快捷键：C 写邮件，/ 搜索，J/K 上下切换邮件，R 回复
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.metaKey || e.ctrlKey || e.altKey) return;
      if (composeOpen || showAccountsModal || showConnModal || showSettingsModal) return;
      const target = e.target as HTMLElement | null;
      const tag = target?.tagName.toLowerCase();
      if (tag === 'input' || tag === 'textarea' || tag === 'select' || target?.isContentEditable) {
        return;
      }

      if (e.key === 'c' || e.key === 'C') {
        if (accounts.length === 0) return;
        e.preventDefault();
        setReplyTarget(null);
        setEditDraftTarget(null);
        setComposeAccountId(isUnified ? accounts[0]?.id ?? '' : activeAccount);
        setComposeOpen(true);
      } else if (e.key === '/') {
        if (view === 'mail' && searchInputRef.current) {
          e.preventDefault();
          searchInputRef.current.focus();
        }
      } else if (e.key === 'r' || e.key === 'R') {
        if (selectedDetail && selectedAccountId) {
          e.preventDefault();
          setComposeAccountId(selectedAccountId);
          setEditDraftTarget(null);
          setReplyTarget(selectedDetail);
          setComposeOpen(true);
        }
      } else if ((e.key === 'j' || e.key === 'k') && (view === 'mail' || view === 'drafts')) {
        if (messages.length === 0) return;
        e.preventDefault();
        const curIdx = messages.findIndex(
          (m) =>
            m.accountId === selectedAccountId &&
            m.uid === selectedDetail?.summary.uid &&
            m.folder === selectedDetail?.summary.folder,
        );
        const nextIdx =
          e.key === 'j'
            ? Math.min(messages.length - 1, curIdx + 1)
            : Math.max(0, curIdx <= 0 ? 0 : curIdx - 1);
        void openMessage(messages[nextIdx]);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [
    composeOpen,
    showAccountsModal,
    showConnModal,
    showSettingsModal,
    accounts,
    isUnified,
    activeAccount,
    view,
    selectedDetail,
    selectedAccountId,
    messages,
    openMessage,
  ]);

  const handleTrustSender = (address: string) => {
    const addr = address.trim().toLowerCase();
    if (!addr) return;
    setPrefs((prev) =>
      prev.trustedSenders.includes(addr)
        ? prev
        : { ...prev, trustedSenders: [...prev.trustedSenders, addr] },
    );
    showToast(`已信任 ${addr}，以后自动加载图片`);
  };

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
    showToast(`草稿已保存到 ${res.folder}`);
    if (view === 'drafts') void loadDrafts();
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
    showToast('已加入发件队列，等待投递');
    if (view === 'outbox') void loadOutbox();
  };

  const handleMove = async (accountId: string, detail: MessageDetail, targetFolder: string) => {
    try {
      await rpcCall(activeProfile, 'move_message', {
        account: accountId,
        folder: detail.summary.folder,
        uid: detail.summary.uid,
        target_folder: targetFolder,
      });
      showToast(`已移动到 ${targetFolder}`);
      setSelectedDetail(null);
      if (view === 'drafts') {
        void loadDrafts();
      } else {
        void loadMessages(activeAccount, activeFolder, offset, activeQuery, searchRemote, accounts);
      }
    } catch (err) {
      handleApiError(err);
    }
  };

  const handleUpsertAccount = async (params: Record<string, unknown>) => {
    await rpcCall(activeProfile, 'upsert_account', params);
    showToast(`邮箱 ${String(params.id)} 已保存并热加载`);
    await loadBootstrap();
    if (params.id) {
      void loadFolders(String(params.id));
    }
  };

  const handleDeleteAccount = async (accountId: string) => {
    await rpcCall(activeProfile, 'delete_account', { id: accountId });
    showToast(`已移除邮箱 ${accountId}`);
    if (activeAccount === accountId) {
      setActiveAccount('');
      setSelectedDetail(null);
    }
    setFoldersByAccount((prev) => {
      const next = { ...prev };
      delete next[accountId];
      return next;
    });
    await loadBootstrap();
  };

  const accountState = (id: string) =>
    status?.accounts.find((a) => a.account === id)?.state ?? 'disconnected';

  const currentListTitle =
    view === 'drafts'
      ? '草稿箱'
      : activeQuery
        ? `搜索 · ${activeQuery}`
        : isUnified
          ? '全部收件箱'
          : folderDisplayName(activeFolder, activeFolders);

  const sseLabel =
    sseState === 'open' ? '实时推送' : sseState === 'connecting' ? '正在重连' : '推送离线';
  const telemetryTooltip = status
    ? `pid=${status.pid} · 运行 ${formatUptime(status.uptime_secs)} · ${sseLabel}\n点击管理连接节点`
    : `${sseLabel} · 点击管理连接节点`;

  return (
    <div className="flex h-screen flex-col overflow-hidden bg-[var(--bg-canvas)] text-[var(--text-primary)]">
      {authError && (
        <div className="flex shrink-0 items-center justify-between border-b border-[var(--draft-border)] bg-[var(--draft-soft)] px-4 py-2 text-xs text-[var(--draft-text)]">
          <span>{authError}</span>
          <button
            type="button"
            onClick={() => setShowConnModal(true)}
            className="rounded-md bg-black/5 px-2.5 py-1 font-medium transition hover:bg-black/10"
          >
            配置 Token
          </button>
        </div>
      )}

      <div className="flex min-h-0 flex-1">
        {/* 左栏：导航轨道 */}
        <aside className="flex w-60 shrink-0 flex-col border-r border-[var(--border)] bg-[var(--bg-rail)]">
          {/* 品牌栏 */}
          <div className="flex items-center justify-between px-4 pb-3 pt-4">
            <div className="flex items-center gap-2.5">
              <div className="flex h-7 w-7 items-center justify-center rounded-lg bg-[var(--accent)] text-white shadow-xs">
                <Mail className="h-4 w-4 stroke-[2]" />
              </div>
              <span className="text-[15px] font-semibold tracking-[-0.02em] text-[var(--text-primary)]">
                Pigeon
              </span>
            </div>
            {anySyncing && (
              <span
                title="正在同步邮件"
                className="flex h-5 w-5 items-center justify-center rounded-full text-[var(--accent)]"
              >
                <RefreshCw className="h-3.5 w-3.5 animate-spin" />
              </span>
            )}
          </div>

          {/* 写邮件主按钮 */}
          <div className="px-3 pb-3">
            <button
              type="button"
              disabled={accounts.length === 0}
              onClick={() => {
                setReplyTarget(null);
                setEditDraftTarget(null);
                setComposeAccountId(isUnified ? accounts[0]?.id ?? '' : activeAccount);
                setComposeOpen(true);
              }}
              className="flex w-full items-center justify-between rounded-xl bg-[var(--accent)] px-3.5 py-2.5 text-[13px] font-medium text-white shadow-xs transition hover:bg-[var(--accent-hover)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--accent)] focus-visible:ring-offset-2 focus-visible:ring-offset-[var(--bg-rail)] disabled:opacity-40"
            >
              <span className="inline-flex items-center gap-2">
                <PenSquare className="h-4 w-4 stroke-[2]" /> 写邮件
              </span>
              <kbd className="kbd kbd-on-accent">C</kbd>
            </button>
          </div>

          {/* 导航区 */}
          <nav className="flex-1 space-y-4 overflow-y-auto px-2.5 pb-4" aria-label="邮箱与文件夹">
            {/* 邮箱账号 */}
            <div className="space-y-0.5">
              <div className="flex items-center justify-between px-2 pb-1">
                <span className="text-[11px] font-medium text-[var(--text-muted)]">邮箱账号</span>
                <button
                  type="button"
                  onClick={() => setShowAccountsModal(true)}
                  aria-label="配置邮箱"
                  title="配置邮箱"
                  className="inline-flex h-6 w-6 items-center justify-center rounded-md text-[var(--text-secondary)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                >
                  <Plus className="h-3.5 w-3.5" />
                </button>
              </div>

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
                  className={`flex w-full items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-[13px] transition ${
                    view === 'mail' && isUnified
                      ? 'bg-[var(--bg-active)] font-medium text-[var(--accent-text)]'
                      : 'text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
                  }`}
                >
                  <Layers className="h-4 w-4 shrink-0 stroke-[1.75]" />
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
                    className={`flex w-full items-center justify-between gap-2 rounded-lg px-2.5 py-1.5 text-left text-[13px] transition ${
                      active
                        ? 'bg-[var(--bg-active)] font-medium text-[var(--accent-text)]'
                        : 'text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
                    }`}
                  >
                    <span className="flex min-w-0 items-center gap-2.5">
                      <span
                        className={`h-2 w-2 shrink-0 rounded-full ${stateDotColor(accountState(acc.id))}`}
                      />
                      <span className="truncate">{acc.id}</span>
                    </span>
                    <span className="truncate text-[11px] text-[var(--text-muted)]">
                      {acc.email.address.split('@')[0]}
                    </span>
                  </button>
                );
              })}

              {accounts.length === 0 && (
                <button
                  type="button"
                  onClick={() => setShowAccountsModal(true)}
                  className="flex w-full items-center justify-center gap-1.5 rounded-lg border border-dashed border-[var(--border-strong)] px-2.5 py-2 text-xs text-[var(--text-secondary)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                >
                  <Plus className="h-3.5 w-3.5" /> 添加第一个邮箱
                </button>
              )}
            </div>

            {/* 快捷视图 */}
            <div className="space-y-0.5">
              <div className="px-2 pb-1 text-[11px] font-medium text-[var(--text-muted)]">视图</div>
              <button
                type="button"
                onClick={() => {
                  setView('drafts');
                  setMessages([]);
                  setSelectedDetail(null);
                  setActiveQuery('');
                  setSearchInput('');
                }}
                className={`flex w-full items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-[13px] transition ${
                  view === 'drafts'
                    ? 'bg-[var(--draft-soft)] font-medium text-[var(--draft-text)]'
                    : 'text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
                }`}
              >
                <FileEdit className="h-4 w-4 shrink-0 stroke-[1.75]" />
                <span>草稿箱</span>
              </button>

              <button
                type="button"
                onClick={() => setView('outbox')}
                className={`flex w-full items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-[13px] transition ${
                  view === 'outbox'
                    ? 'bg-[var(--bg-active)] font-medium text-[var(--accent-text)]'
                    : 'text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
                }`}
              >
                <Send className="h-4 w-4 shrink-0 stroke-[1.75]" />
                <span>发件队列</span>
              </button>
            </div>

            {/* 文件夹 */}
            {!isUnified && activeFolders.length > 0 && (
              <div className="space-y-0.5">
                <div className="px-2 pb-1 text-[11px] font-medium text-[var(--text-muted)]">
                  文件夹
                </div>
                {activeFolders
                  .filter((f) => f.selectable)
                  .map((f) => {
                    const active = view === 'mail' && !activeQuery && activeFolder === f.path;
                    const label = f.path.toUpperCase() === 'INBOX' ? '收件箱' : f.name;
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
                        className={`flex w-full items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-[13px] transition ${
                          active
                            ? 'bg-[var(--bg-active)] font-medium text-[var(--accent-text)]'
                            : 'text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
                        }`}
                      >
                        {folderIcon(f.special_use)}
                        <span className="truncate">{label}</span>
                      </button>
                    );
                  })}
              </div>
            )}
          </nav>

          {/* 底部节点状态 & 主题切换 */}
          <div className="flex items-center justify-between gap-2 border-t border-[var(--border)] px-3 py-2.5">
            <button
              type="button"
              onClick={() => setShowConnModal(true)}
              title={telemetryTooltip}
              className="flex min-w-0 flex-1 items-center gap-2 rounded-lg px-2 py-1.5 text-left text-xs text-[var(--text-secondary)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
            >
              <span
                className={`h-2 w-2 shrink-0 rounded-full ${
                  sseState === 'open'
                    ? 'bg-emerald-500'
                    : sseState === 'connecting'
                      ? 'bg-amber-500 animate-pulse'
                      : 'bg-rose-500'
                }`}
              />
              <span className="truncate font-medium">{activeProfile.name}</span>
            </button>
            <div className="flex shrink-0 items-center gap-0.5">
              <button
                type="button"
                onClick={() => setShowSettingsModal(true)}
                aria-label="偏好设置"
                title="偏好设置"
                className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-lg text-[var(--text-secondary)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
              >
                <Settings className="h-4 w-4" />
              </button>
              <button
                type="button"
                onClick={toggleTheme}
                aria-label="切换浅色/深色主题"
                title={isDarkEffective ? '切换为浅色模式' : '切换为深色模式'}
                className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-lg text-[var(--text-secondary)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
              >
                {isDarkEffective ? <Sun className="h-4 w-4" /> : <Moon className="h-4 w-4" />}
              </button>
            </div>
          </div>
        </aside>

        {/* 中栏：邮件列表 / 草稿列表 */}
        {(view === 'mail' || view === 'drafts') && (
          <section className="flex w-[340px] shrink-0 flex-col border-r border-[var(--border)] bg-[var(--bg-canvas)] lg:w-[372px]">
            <div className="shrink-0 border-b border-[var(--border)] px-4 pb-3 pt-4">
              <div className="flex items-center justify-between gap-2">
                <div className="flex min-w-0 items-center gap-2">
                  <h1 className="truncate text-[15px] font-semibold tracking-[-0.015em] text-[var(--text-primary)]">
                    {currentListTitle}
                  </h1>
                  <span className="tabular-nums rounded-full bg-[var(--bg-subtle)] px-2 py-0.5 text-[11px] font-medium text-[var(--text-secondary)]">
                    {messages.length}
                  </span>
                </div>
                <button
                  type="button"
                  aria-label="刷新列表"
                  title="刷新"
                  onClick={() =>
                    view === 'drafts'
                      ? void loadDrafts()
                      : void loadMessages(
                          activeAccount,
                          activeFolder,
                          offset,
                          activeQuery,
                          searchRemote,
                          accounts,
                        )
                  }
                  className="inline-flex h-7 w-7 items-center justify-center rounded-lg text-[var(--text-secondary)] transition hover:bg-[var(--bg-subtle)] hover:text-[var(--text-primary)]"
                >
                  <RefreshCw className={`h-3.5 w-3.5 ${loadingList ? 'animate-spin' : ''}`} />
                </button>
              </div>

              {view === 'mail' && (
                <form onSubmit={handleSearchSubmit} className="mt-3">
                  <div className="flex items-center gap-1.5 rounded-xl border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1.5 transition focus-within:border-[var(--accent)] focus-within:bg-[var(--bg-canvas)] focus-within:ring-2 focus-within:ring-[var(--accent)]/15">
                    <Search className="h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]" />
                    <input
                      ref={searchInputRef}
                      aria-label="搜索邮件"
                      value={searchInput}
                      onChange={(e) => setSearchInput(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter' && (e.nativeEvent.isComposing || e.keyCode === 229)) {
                          e.preventDefault();
                        }
                      }}
                      placeholder={searchRemote ? '搜索全邮箱…' : '搜索本地缓存…'}
                      className="min-w-0 flex-1 bg-transparent text-[13px] text-[var(--text-primary)] outline-none placeholder:text-[var(--text-muted)]"
                    />
                    {(searchInput || activeQuery) && (
                      <button
                        type="button"
                        aria-label="清除搜索"
                        onClick={clearSearch}
                        className="rounded p-0.5 text-[var(--text-muted)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                      >
                        <X className="h-3 w-3" />
                      </button>
                    )}
                    <button
                      type="button"
                      onClick={() => setSearchRemote((r) => !r)}
                      title={searchRemote ? '当前为全邮箱远程搜索，点击切换本地缓存' : '当前为本地 FTS5 搜索，点击切换远程全邮箱'}
                      className={`shrink-0 rounded-md px-1.5 py-0.5 text-[10px] font-medium transition ${
                        searchRemote
                          ? 'bg-[var(--accent-soft)] text-[var(--accent-text)]'
                          : 'bg-[var(--bg-canvas)] text-[var(--text-secondary)] ring-1 ring-[var(--border)]'
                      }`}
                    >
                      {searchRemote ? '全邮箱' : '本地'}
                    </button>
                  </div>
                </form>
              )}
            </div>

            <p className="sr-only" role="status">
              {loadingList ? '正在加载邮件列表' : ''}
            </p>

            <div className="flex-1 overflow-y-auto">
              {loadingList && messages.length === 0 ? (
                <ListSkeleton />
              ) : messages.length === 0 ? (
                <div className="flex h-full flex-col items-center justify-center gap-3 px-6 text-center">
                  <div className="flex h-12 w-12 items-center justify-center rounded-2xl border border-[var(--border)] bg-[var(--bg-subtle)] text-[var(--text-muted)]">
                    {view === 'drafts' ? (
                      <FileEdit className="h-5 w-5 stroke-[1.5]" />
                    ) : (
                      <Inbox className="h-5 w-5 stroke-[1.5]" />
                    )}
                  </div>
                  <div className="space-y-1">
                    <p className="text-sm font-medium text-[var(--text-primary)]">
                      {view === 'drafts' ? '草稿箱是空的' : '没有匹配的邮件'}
                    </p>
                    <p className="text-xs text-[var(--text-muted)]">
                      {view === 'drafts'
                        ? '保存的邮件草稿会同步显示在这里'
                        : activeQuery
                          ? '换个关键词试试，或切换搜索范围'
                          : '当前文件夹暂无邮件'}
                    </p>
                  </div>
                  {view === 'drafts' && accounts.length > 0 && (
                    <button
                      type="button"
                      onClick={() => {
                        setReplyTarget(null);
                        setEditDraftTarget(null);
                        setComposeAccountId(isUnified ? accounts[0]?.id ?? '' : activeAccount);
                        setComposeOpen(true);
                      }}
                      className="mt-1 inline-flex items-center gap-1.5 rounded-lg bg-[var(--accent)] px-3.5 py-2 text-xs font-medium text-white shadow-xs transition hover:bg-[var(--accent-hover)]"
                    >
                      <PenSquare className="h-3.5 w-3.5" /> 写一封新邮件
                    </button>
                  )}
                  {view === 'mail' && activeQuery && (
                    <button
                      type="button"
                      onClick={clearSearch}
                      className="mt-1 rounded-lg border border-[var(--border)] px-3 py-1.5 text-xs font-medium text-[var(--text-primary)] transition hover:bg-[var(--bg-subtle)]"
                    >
                      清除搜索
                    </button>
                  )}
                </div>
              ) : (
                <div className="space-y-0.5 p-2">
                  {messages.map((m) => {
                    const seen = isSeen(m.flags);
                    const active =
                      selectedAccountId === m.accountId &&
                      selectedDetail?.summary.uid === m.uid &&
                      selectedDetail?.summary.folder === m.folder;
                    const primaryAddr = view === 'drafts' ? m.to[0] : m.from[0];
                    const senderName =
                      view === 'drafts'
                        ? m.to[0]
                          ? `收件人: ${formatShortAddress(m.to[0])}`
                          : '未填写收件人'
                        : formatShortAddress(m.from[0]);
                    const avatarSeed = primaryAddr?.address || senderName;
                    const tone = getAvatarTone(avatarSeed);
                    const initials = getInitials(
                      view === 'drafts'
                        ? m.to[0]?.name || m.to[0]?.address || '草'
                        : formatShortAddress(m.from[0]),
                    );
                    const previewText =
                      m.preview?.trim() ||
                      (view === 'drafts' ? '（无正文预览）' : m.from[0]?.address || '（无正文预览）');

                    return (
                      <button
                        key={`${m.accountId}-${m.folder}-${m.uid}`}
                        type="button"
                        onClick={() => void openMessage(m)}
                        className={`flex w-full items-start gap-3 rounded-xl px-3 py-2.5 text-left transition ${
                          active
                            ? 'bg-[var(--bg-active)] ring-1 ring-[var(--accent)]/20'
                            : 'hover:bg-[var(--bg-subtle)]'
                        }`}
                      >
                        <div
                          className="mt-0.5 flex h-8 w-8 shrink-0 items-center justify-center rounded-full text-xs font-semibold"
                          style={{ backgroundColor: tone.bg, color: tone.fg }}
                          aria-hidden="true"
                        >
                          {initials}
                        </div>

                        <div className="min-w-0 flex-1 space-y-0.5">
                          <div className="flex items-center justify-between gap-2">
                            <div className="flex min-w-0 items-center gap-1.5">
                              {view === 'drafts' ? (
                                <span
                                  className="shrink-0 rounded px-1.5 py-0.5 text-[10px] font-medium"
                                  style={{
                                    backgroundColor: 'var(--draft-soft)',
                                    color: 'var(--draft-text)',
                                  }}
                                >
                                  草稿
                                </span>
                              ) : (
                                !seen && (
                                  <span
                                    aria-label="未读"
                                    className="h-1.5 w-1.5 shrink-0 rounded-full bg-[var(--accent)]"
                                  />
                                )
                              )}
                              <span
                                className={`truncate text-[13px] ${
                                  seen && view !== 'drafts'
                                    ? 'font-medium text-[var(--text-secondary)]'
                                    : 'font-semibold text-[var(--text-primary)]'
                                }`}
                              >
                                {senderName}
                              </span>
                              {isUnified && (
                                <span className="shrink-0 rounded bg-[var(--bg-subtle)] px-1 py-0.5 font-mono text-[9px] text-[var(--text-secondary)]">
                                  {m.accountId}
                                </span>
                              )}
                            </div>
                            <span className="tabular-nums shrink-0 text-[11px] text-[var(--text-muted)]">
                              {formatDateShort(m.date)}
                            </span>
                          </div>

                          <div
                            className={`truncate text-[13px] ${
                              seen && view !== 'drafts'
                                ? 'font-normal text-[var(--text-primary)]'
                                : 'font-semibold text-[var(--text-primary)]'
                            }`}
                          >
                            {m.subject || '（无主题）'}
                          </div>

                          <div className="flex items-center justify-between gap-2">
                            <span className="truncate text-[12px] text-[var(--text-muted)]">
                              {previewText}
                            </span>
                            {m.has_attachments && (
                              <Paperclip
                                aria-label="含附件"
                                className="h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]"
                              />
                            )}
                          </div>
                        </div>
                      </button>
                    );
                  })}
                </div>
              )}
            </div>

            {!activeQuery && (offset > 0 || messages.length >= PAGE_SIZE) && (
              <div className="flex shrink-0 items-center justify-between border-t border-[var(--border)] px-4 py-2 text-[11px] text-[var(--text-muted)]">
                <span className="tabular-nums">
                  第 {offset + 1}–{offset + messages.length} 封
                </span>
                <div className="flex gap-1">
                  <button
                    type="button"
                    aria-label="上一页"
                    disabled={offset === 0}
                    onClick={() => setOffset((o) => Math.max(0, o - PAGE_SIZE))}
                    className="rounded-md p-1 transition hover:bg-[var(--bg-subtle)] hover:text-[var(--text-primary)] disabled:opacity-30"
                  >
                    <ChevronLeft className="h-4 w-4" />
                  </button>
                  <button
                    type="button"
                    aria-label="下一页"
                    disabled={messages.length < PAGE_SIZE}
                    onClick={() => setOffset((o) => o + PAGE_SIZE)}
                    className="rounded-md p-1 transition hover:bg-[var(--bg-subtle)] hover:text-[var(--text-primary)] disabled:opacity-30"
                  >
                    <ChevronRight className="h-4 w-4" />
                  </button>
                </div>
              </div>
            )}
          </section>
        )}

        {/* 右栏：阅读区 / 发件队列 */}
        <main className="min-w-0 flex-1 bg-[var(--bg-canvas)]">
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
              autoLoadImages={prefs.autoLoadImages}
              trustedSenders={prefs.trustedSenders}
              onTrustSender={handleTrustSender}
              onOpenSettings={() => setShowSettingsModal(true)}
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
        <div
          role="status"
          aria-live="polite"
          className="fixed bottom-5 right-5 z-50 rounded-xl border border-[var(--border)] bg-[var(--bg-elevated)] px-4 py-2.5 text-xs font-medium text-[var(--text-primary)] shadow-[var(--shadow-toast)]"
        >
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

      {showSettingsModal && (
        <SettingsModal
          theme={theme}
          prefs={prefs}
          onChangeTheme={setTheme}
          onChangePrefs={setPrefs}
          onClose={() => setShowSettingsModal(false)}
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
