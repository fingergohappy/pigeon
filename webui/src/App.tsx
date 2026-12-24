import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
} from 'react';
import {
  AlertTriangle,
  ChevronDown,
  ChevronRight,
  Clock,
  FileEdit,
  Inbox,
  Layers,
  Mail,
  Mails,
  Menu,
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
  bootstrapProfileFromHash,
  deleteUploadedAttachment,
  downloadAttachmentBlob,
  loadActiveProfileId,
  loadProfiles,
  PigeonApiError,
  rpcCall,
  saveActiveProfileId,
  saveProfiles,
  subscribeEvents,
  uploadAttachment,
  type SseState,
  type SseSubscription,
} from './api';
import {
  playNotificationChime,
  setFaviconBadge,
  showDesktopNotification,
} from './notifications';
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
  isFlagged,
  isSeen,
  type AccountSummary,
  type AttachmentMeta,
  type DaemonStatus,
  type EventEnvelope,
  type Folder,
  type MessageDetail,
  type MessageFlag,
  type MessageSummary,
  type OutboxItem,
  type ServerProfile,
  type UploadedAttachment,
} from './types';
import {
  applyTheme,
  getAccountLabel,
  getAccountTone,
  getAvatarTone,
  getInitials,
  loadPrefs,
  loadTheme,
  savePrefs,
  saveTheme,
  type AccountColorKey,
  type ThemeMode,
  type UserPreferences,
} from './ui';

const PAGE_SIZE = 35;
const ALL_ACCOUNTS = '__all__';

function PigeonLogo({ className }: { className?: string }) {
  return (
    <svg
      viewBox="0 0 64 64"
      fill="none"
      className={className}
      aria-hidden="true"
    >
      <g transform="translate(1 0.5)">
        <path d="M50 14L12 28.5L26.8 34.8L50 14Z" fill="#ffffff" />
        <path d="M50 14L26.8 34.8L27.6 46L34.4 40.4L50 14Z" fill="#93c5fd" />
        <path d="M27.6 46L34.4 40.4L30.2 37.4L27.6 46Z" fill="#bfdbfe" />
        <path d="M50 14L30.2 37.4L37.5 50.5L50 14Z" fill="#eff6ff" />
      </g>
    </svg>
  );
}

type MailboxView = 'all' | 'inbox' | 'flagged' | 'sent' | 'drafts' | 'folder' | 'outbox';
type SpecialFolderKind = 'all' | 'inbox' | 'flagged' | 'sent' | 'drafts';
type ListFilter = 'all' | 'unread' | 'attachments';

interface AccountMessage extends MessageSummary {
  accountId: string;
}

const SYSTEM_SPECIAL_USES = new Set(['inbox', 'all', 'flagged', 'sent', 'drafts']);

function applyFlagPatch(
  flags: MessageFlag[],
  seen?: boolean,
  flagged?: boolean,
): MessageFlag[] {
  let next = flags;
  if (seen !== undefined) {
    next = next.filter((f) => f !== 'seen');
    if (seen) next = [...next, 'seen'];
  }
  if (flagged !== undefined) {
    next = next.filter((f) => f !== 'flagged');
    if (flagged) next = [...next, 'flagged'];
  }
  return next;
}

function partitionAccountFolders(list: Folder[]): {
  labels: Folder[];
  utilities: Folder[];
} {
  const labels: Folder[] = [];
  const utilities: Folder[] = [];
  for (const f of list) {
    if (!f.selectable) continue;
    if (f.special_use && SYSTEM_SPECIAL_USES.has(f.special_use)) continue;
    if (f.path.toUpperCase() === 'INBOX') continue;
    if (f.special_use === 'junk' || f.special_use === 'trash') {
      utilities.push(f);
    } else {
      labels.push(f);
    }
  }
  return { labels, utilities };
}

function accountStateLabel(state: string): string {
  switch (state) {
    case 'idle':
      return '已连接';
    case 'connecting':
      return '连接中';
    case 'syncing':
      return '同步中';
    case 'error':
      return '异常';
    default:
      return '未连接';
  }
}

function labelDotColor(seed: string): string {
  const palette = [
    '#2563eb',
    '#059669',
    '#d97706',
    '#7c3aed',
    '#e11d48',
    '#0891b2',
    '#ea580c',
    '#4f46e5',
  ];
  let hash = 0;
  for (let i = 0; i < seed.length; i += 1) {
    hash = (hash * 31 + seed.charCodeAt(i)) | 0;
  }
  return palette[Math.abs(hash) % palette.length];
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

function mergeUniqueMessages(prev: AccountMessage[], incoming: AccountMessage[]): AccountMessage[] {
  const map = new Map<string, AccountMessage>();
  for (const m of prev) {
    map.set(`${m.accountId}:${m.folder}:${m.uid}`, m);
  }
  for (const m of incoming) {
    map.set(`${m.accountId}:${m.folder}:${m.uid}`, m);
  }
  return sortByDateDesc(Array.from(map.values()));
}

function ListSkeleton() {
  return (
    <div className="space-y-2 p-2.5" aria-busy="true" aria-hidden="true">
      {Array.from({ length: 8 }).map((_, i) => (
        <div
          key={i}
          className="flex items-start gap-3 rounded-[14px] border border-[var(--card-border)] bg-[var(--card-bg)] p-3.5 shadow-[var(--shadow-card)]"
        >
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
  const [profiles, setProfiles] = useState<ServerProfile[]>(() => {
    bootstrapProfileFromHash();
    return loadProfiles();
  });
  const [activeProfileId, setActiveProfileId] = useState<string>(() =>
    loadActiveProfileId(loadProfiles()),
  );
  const activeProfile = useMemo(
    () => profiles.find((p) => p.id === activeProfileId) ?? profiles[0],
    [profiles, activeProfileId],
  );

  const [showConnModal, setShowConnModal] = useState(false);
  const [showAccountsModal, setShowAccountsModal] = useState(false);
  const [configAccountId, setConfigAccountId] = useState<string | null>(null);
  const [accountPreset, setAccountPreset] = useState<string>('gmail');
  const [showSettingsModal, setShowSettingsModal] = useState(false);

  const openAccountConfig = (accountId?: string | null, preset = 'gmail') => {
    setShowSettingsModal(false);
    setMobileMenuOpen(false);
    setConfigAccountId(accountId ?? null);
    setAccountPreset(preset);
    setShowAccountsModal(true);
  };
  const [mobileMenuOpen, setMobileMenuOpen] = useState(false);

  const [status, setStatus] = useState<DaemonStatus | null>(null);
  const [sseState, setSseState] = useState<SseState>('closed');
  const [authError, setAuthError] = useState<string | null>(null);

  const [accounts, setAccounts] = useState<AccountSummary[]>([]);
  const [activeAccount, setActiveAccount] = useState<string>('');
  const [foldersByAccount, setFoldersByAccount] = useState<Record<string, Folder[]>>({});
  const [view, setView] = useState<MailboxView>('all');
  const [activeFolder, setActiveFolder] = useState<string>('INBOX');

  const [messages, setMessages] = useState<AccountMessage[]>([]);
  const [loadingList, setLoadingList] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [hasMore, setHasMore] = useState(false);
  const [listFilter, setListFilter] = useState<ListFilter>('all');

  const [searchInput, setSearchInput] = useState('');
  const [searchRemote, setSearchRemote] = useState(true);
  const [activeQuery, setActiveQuery] = useState('');

  const [selectedAccountId, setSelectedAccountId] = useState<string>('');
  const [selectedSummary, setSelectedSummary] = useState<AccountMessage | null>(null);
  const [selectedDetail, setSelectedDetail] = useState<MessageDetail | null>(null);
  const [loadingDetail, setLoadingDetail] = useState(false);

  const [outbox, setOutbox] = useState<OutboxItem[]>([]);
  const [outboxPendingOnly, setOutboxPendingOnly] = useState(false);
  const [loadingOutbox, setLoadingOutbox] = useState(false);

  const [composeOpen, setComposeOpen] = useState(false);
  const [expandedTrees, setExpandedTrees] = useState<Record<string, boolean>>({});
  const [composeAccountId, setComposeAccountId] = useState<string>('');
  const [replyTarget, setReplyTarget] = useState<MessageDetail | null>(null);
  const [forwardTarget, setForwardTarget] = useState<MessageDetail | null>(null);
  const [editDraftTarget, setEditDraftTarget] = useState<MessageDetail | null>(null);
  const [toast, setToast] = useState<string | null>(null);

  const toastTimer = useRef<number | null>(null);
  const searchInputRef = useRef<HTMLInputElement>(null);
  const sseSubRef = useRef<SseSubscription | null>(null);
  const notifiedMailKeysRef = useRef<Set<string>>(new Set());
  const [bgNewMailCount, setBgNewMailCount] = useState(0);
  const [isDocHidden, setIsDocHidden] = useState(
    () => typeof document !== 'undefined' && document.hidden,
  );
  const foldersRef = useRef<Record<string, Folder[]>>({});
  foldersRef.current = foldersByAccount;
  const foldersInFlightRef = useRef<Map<string, Promise<Folder[]>>>(new Map());
  const listCacheRef = useRef<Map<string, AccountMessage[]>>(new Map());
  const detailCacheRef = useRef<Map<string, MessageDetail>>(new Map());
  const nextOffsetRef = useRef(0);
  const listReqSeqRef = useRef(0);
  const detailReqSeqRef = useRef(0);

  const isUnified = activeAccount === ALL_ACCOUNTS;
  const activeFolders = isUnified ? [] : foldersByAccount[activeAccount] ?? [];
  const selectedFolders = selectedAccountId ? foldersByAccount[selectedAccountId] ?? [] : [];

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
        setAuthError('请先输入访问密钥以连接邮件服务');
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
    async (account: string): Promise<Folder[]> => {
      if (!account || account === ALL_ACCOUNTS) return [];
      const inflight = foldersInFlightRef.current.get(account);
      if (inflight) return inflight;
      const promise = (async () => {
        try {
          const list = await rpcCall<Folder[]>(activeProfile, 'list_folders', { account });
          foldersRef.current = { ...foldersRef.current, [account]: list };
          setFoldersByAccount((prev) => ({ ...prev, [account]: list }));
          return list;
        } catch (err) {
          handleApiError(err);
          return [];
        } finally {
          foldersInFlightRef.current.delete(account);
        }
      })();
      foldersInFlightRef.current.set(account, promise);
      return promise;
    },
    [activeProfile, handleApiError],
  );

  const resolveSpecialFolder = useCallback(
    async (accId: string, kind: SpecialFolderKind): Promise<string | null> => {
      let list = foldersRef.current[accId];
      if (!list || list.length === 0) {
        list = await loadFolders(accId);
      }
      const selectable = list.filter((f) => f.selectable);
      switch (kind) {
        case 'inbox':
          return (
            selectable.find((f) => f.special_use === 'inbox')?.path ??
            selectable.find((f) => f.path.toUpperCase() === 'INBOX')?.path ??
            'INBOX'
          );
        case 'all':
          return (
            selectable.find((f) => f.special_use === 'all')?.path ??
            selectable.find((f) => f.special_use === 'archive')?.path ??
            selectable.find((f) => /all mail|所有邮件/i.test(f.name) || /all mail/i.test(f.path))
              ?.path ??
            selectable.find((f) => f.special_use === 'inbox')?.path ??
            'INBOX'
          );
        case 'flagged':
          return (
            selectable.find((f) => f.special_use === 'flagged')?.path ??
            selectable.find((f) => /star|flagged|星标/i.test(f.name) || /star|flagged/i.test(f.path))
              ?.path ??
            null
          );
        case 'sent':
          return (
            selectable.find((f) => f.special_use === 'sent')?.path ??
            selectable.find((f) => /sent|已发/i.test(f.name) || /sent/i.test(f.path))?.path ??
            null
          );
        case 'drafts':
          return (
            selectable.find((f) => f.special_use === 'drafts')?.path ??
            selectable.find((f) => /draft|草稿/i.test(f.name) || /draft/i.test(f.path))?.path ??
            'Drafts'
          );
      }
    },
    [loadFolders],
  );

  const loadList = useCallback(
    async ({ append }: { append: boolean }) => {
      if (view === 'outbox') return;
      const targets = isUnified
        ? accounts.map((a) => a.id)
        : activeAccount
          ? [activeAccount]
          : [];
      if (targets.length === 0) return;

      const seq = ++listReqSeqRef.current;
      const reqOffset = append ? nextOffsetRef.current : 0;
      const cacheKey = !activeQuery.trim() ? `${activeAccount}:${view}:${activeFolder}` : null;

      if (append) {
        setLoadingMore(true);
      } else {
        setLoadingList(true);
        nextOffsetRef.current = 0;
        if (cacheKey) {
          const cached = listCacheRef.current.get(cacheKey);
          if (cached && cached.length > 0) {
            setMessages(cached);
          }
        }
      }

      try {
        let fetchedAnyFullPage = false;
        const progressiveMerge = !append && targets.length > 1;
        let receivedAny = false;
        const accAccum: AccountMessage[] = [];

        const settled = await Promise.allSettled(
          targets.map(async (accId) => {
            let mapped: AccountMessage[];
            if (activeQuery.trim()) {
              const rows = await rpcCall<MessageSummary[]>(activeProfile, 'search_messages', {
                account: accId,
                query: activeQuery.trim(),
                limit: PAGE_SIZE,
                remote: searchRemote,
              });
              mapped = rows.map((r): AccountMessage => ({ ...r, accountId: accId }));
            } else {
              const targetFolder =
                view === 'folder' ? activeFolder : await resolveSpecialFolder(accId, view);
              if (!targetFolder) return [] as AccountMessage[];

              const rows = await rpcCall<MessageSummary[]>(activeProfile, 'list_messages', {
                account: accId,
                folder: targetFolder,
                limit: PAGE_SIZE,
                offset: reqOffset,
              });
              if (rows.length >= PAGE_SIZE) {
                fetchedAnyFullPage = true;
              }
              mapped = rows.map((r): AccountMessage => ({ ...r, accountId: accId }));
            }

            if (progressiveMerge && seq === listReqSeqRef.current && mapped.length > 0) {
              receivedAny = true;
              accAccum.push(...mapped);
              const partial = mergeUniqueMessages([], accAccum);
              setMessages(partial);
            }
            return mapped;
          }),
        );

        if (seq !== listReqSeqRef.current) return;

        const batch: AccountMessage[] = [];
        for (const res of settled) {
          if (res.status === 'fulfilled') batch.push(...res.value);
        }

        if (append) {
          setMessages((prev) => {
            const merged = mergeUniqueMessages(prev, batch);
            if (cacheKey) listCacheRef.current.set(cacheKey, merged);
            return merged;
          });
          nextOffsetRef.current = reqOffset + PAGE_SIZE;
        } else {
          const sorted = sortByDateDesc(batch);
          if (!receivedAny || sorted.length > 0) {
            setMessages(sorted);
          }
          if (cacheKey) listCacheRef.current.set(cacheKey, sorted);
          nextOffsetRef.current = PAGE_SIZE;
        }
        setHasMore(!activeQuery.trim() && fetchedAnyFullPage);
      } catch (err) {
        if (seq === listReqSeqRef.current) handleApiError(err);
      } finally {
        if (seq === listReqSeqRef.current) {
          setLoadingList(false);
          setLoadingMore(false);
        }
      }
    },
    [
      view,
      isUnified,
      accounts,
      activeAccount,
      activeQuery,
      searchRemote,
      activeFolder,
      activeProfile,
      resolveSpecialFolder,
      handleApiError,
    ],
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

  const patchMessageFlags = useCallback(
    (accountId: string, folder: string, uid: number, seen?: boolean, flagged?: boolean) => {
      const matches = (m: { folder: string; uid: number }, acc: string) =>
        acc === accountId && m.folder === folder && m.uid === uid;

      setMessages((prev) =>
        prev.map((m) =>
          matches(m, m.accountId)
            ? { ...m, flags: applyFlagPatch(m.flags, seen, flagged) }
            : m,
        ),
      );
      setSelectedDetail((prev) =>
        prev && matches(prev.summary, selectedAccountId)
          ? {
              ...prev,
              summary: {
                ...prev.summary,
                flags: applyFlagPatch(prev.summary.flags, seen, flagged),
              },
            }
          : prev,
      );
      const dKey = `${accountId}:${folder}:${uid}`;
      const cachedDetail = detailCacheRef.current.get(dKey);
      if (cachedDetail) {
        detailCacheRef.current.set(dKey, {
          ...cachedDetail,
          summary: {
            ...cachedDetail.summary,
            flags: applyFlagPatch(cachedDetail.summary.flags, seen, flagged),
          },
        });
      }
      for (const [k, rows] of listCacheRef.current.entries()) {
        let changed = false;
        const nextRows = rows.map((m) => {
          if (!matches(m, m.accountId)) return m;
          changed = true;
          return { ...m, flags: applyFlagPatch(m.flags, seen, flagged) };
        });
        if (changed) listCacheRef.current.set(k, nextRows);
      }
    },
    [selectedAccountId],
  );

  const handleToggleSeen = useCallback(
    (accountId: string, detail: MessageDetail, nextSeen: boolean) => {
      const { folder, uid } = detail.summary;
      patchMessageFlags(accountId, folder, uid, nextSeen, undefined);
      void rpcCall(activeProfile, 'set_flags', {
        account: accountId,
        folder,
        uid,
        seen: nextSeen,
      }).catch((err) => {
        patchMessageFlags(accountId, folder, uid, !nextSeen, undefined);
        handleApiError(err);
      });
    },
    [activeProfile, patchMessageFlags, handleApiError],
  );

  const handleToggleFlagged = useCallback(
    (accountId: string, detail: MessageDetail, nextFlagged: boolean) => {
      const { folder, uid } = detail.summary;
      patchMessageFlags(accountId, folder, uid, undefined, nextFlagged);
      void rpcCall(activeProfile, 'set_flags', {
        account: accountId,
        folder,
        uid,
        flagged: nextFlagged,
      }).catch((err) => {
        patchMessageFlags(accountId, folder, uid, undefined, !nextFlagged);
        handleApiError(err);
      });
    },
    [activeProfile, patchMessageFlags, handleApiError],
  );

  const openMessage = useCallback(
    async (summary: AccountMessage) => {
      const reqSeq = ++detailReqSeqRef.current;
      setSelectedAccountId(summary.accountId);
      setSelectedSummary(summary);
      if (!foldersRef.current[summary.accountId]) {
        void loadFolders(summary.accountId);
      }

      const shouldAutoSeen = !isSeen(summary.flags) && view !== 'drafts';
      if (shouldAutoSeen) {
        patchMessageFlags(summary.accountId, summary.folder, summary.uid, true, undefined);
      }

      const fireAutoSeen = () => {
        if (!shouldAutoSeen) return;
        void rpcCall(activeProfile, 'set_flags', {
          account: summary.accountId,
          folder: summary.folder,
          uid: summary.uid,
          seen: true,
        }).catch((err) => {
          patchMessageFlags(summary.accountId, summary.folder, summary.uid, false, undefined);
          handleApiError(err);
        });
      };

      const key = `${summary.accountId}:${summary.folder}:${summary.uid}`;
      const cached = detailCacheRef.current.get(key);
      if (cached) {
        const nextDetail = shouldAutoSeen
          ? {
              ...cached,
              summary: {
                ...cached.summary,
                flags: applyFlagPatch(cached.summary.flags, true, undefined),
              },
            }
          : cached;
        detailCacheRef.current.set(key, nextDetail);
        setSelectedDetail(nextDetail);
        setLoadingDetail(false);
        fireAutoSeen();
        return;
      }

      setLoadingDetail(true);
      try {
        // 必须先拉取正文再发 set_flags，避免单线程 AccountActor 上 set_flags 阻塞 read_message。
        const fetched = await rpcCall<MessageDetail>(activeProfile, 'read_message', {
          account: summary.accountId,
          folder: summary.folder,
          uid: summary.uid,
        });
        const detail = shouldAutoSeen
          ? {
              ...fetched,
              summary: {
                ...fetched.summary,
                flags: applyFlagPatch(fetched.summary.flags, true, undefined),
              },
            }
          : fetched;
        if (detailCacheRef.current.size >= 100) {
          const oldest = detailCacheRef.current.keys().next().value;
          if (oldest) detailCacheRef.current.delete(oldest);
        }
        detailCacheRef.current.set(key, detail);
        if (reqSeq === detailReqSeqRef.current) {
          setSelectedDetail(detail);
          setLoadingDetail(false);
        }
        fireAutoSeen();
      } catch (err) {
        if (reqSeq === detailReqSeqRef.current) {
          setLoadingDetail(false);
          handleApiError(err);
        }
      }
    },
    [view, loadFolders, activeProfile, patchMessageFlags, handleApiError],
  );

  useEffect(() => {
    void loadBootstrap();
  }, [loadBootstrap]);

  // 支持在已打开的标签页地址栏直接粘贴 `#token=...` 链接时立即生效。
  useEffect(() => {
    const onHashChange = () => {
      if (!bootstrapProfileFromHash()) return;
      const nextProfiles = loadProfiles();
      const nextActiveId = loadActiveProfileId(nextProfiles);
      setProfiles(nextProfiles);
      setActiveProfileId(nextActiveId);
      setAuthError(null);
      setShowConnModal(false);
    };
    window.addEventListener('hashchange', onHashChange);
    return () => window.removeEventListener('hashchange', onHashChange);
  }, []);

  useEffect(() => {
    if (activeAccount && activeAccount !== ALL_ACCOUNTS) {
      if (!foldersRef.current[activeAccount]) void loadFolders(activeAccount);
    } else if (activeAccount === ALL_ACCOUNTS) {
      accounts.forEach((acc) => {
        if (!foldersRef.current[acc.id]) void loadFolders(acc.id);
      });
    }
  }, [activeAccount, accounts, loadFolders]);

  useEffect(() => {
    if (view === 'outbox') {
      void loadOutbox();
    } else if (activeAccount) {
      void loadList({ append: false });
    }
  }, [view, activeAccount, activeFolder, activeQuery, searchRemote, loadList, loadOutbox]);

  const eventHandlerRef = useRef<(ev: EventEnvelope) => void>(() => {});
  const reconnectHandlerRef = useRef<() => void>(() => {});

  const silentRefreshAfterReconnect = useCallback(async () => {
    try {
      const [st, accs] = await Promise.all([
        rpcCall<DaemonStatus>(activeProfile, 'status'),
        rpcCall<AccountSummary[]>(activeProfile, 'list_accounts'),
      ]);
      setStatus(st);
      setAccounts(accs);
      if (view === 'outbox') {
        void loadOutbox();
      } else if (activeAccount && !activeQuery) {
        void loadList({ append: false });
      }
    } catch {
      // 静默补拉失败不弹出错误提示，等下次心跳或重连继续恢复。
    }
  }, [activeProfile, view, activeAccount, activeQuery, loadList, loadOutbox]);

  eventHandlerRef.current = (ev: EventEnvelope) => {
    const e = ev.event;
    if (e.event === 'new_mail') {
      const mailKey = `${e.account}:${e.summary.folder}:${e.summary.uid}`;
      const seenKeys = notifiedMailKeysRef.current;
      const isDuplicate = seenKeys.has(mailKey);
      if (!isDuplicate) {
        seenKeys.add(mailKey);
        if (seenKeys.size > 500) {
          const oldest = seenKeys.values().next().value;
          if (oldest) seenKeys.delete(oldest);
        }

        const accLabel = getAccountLabel(
          accountMap.get(e.account),
          prefs.accountLabels,
          e.account,
        );
        const sender = formatShortAddress(e.summary.from[0]);
        const subject = e.summary.subject || '（无主题）';
        showToast(`[${accLabel}] ${sender}：${subject}`);

        const hidden = typeof document !== 'undefined' && document.hidden;
        if (hidden) {
          setBgNewMailCount((c) => c + 1);
        }
        const shouldAlert = !prefs.notifyOnlyWhenHidden || hidden;
        if (shouldAlert && prefs.notificationSound) {
          playNotificationChime();
        }
        if (shouldAlert && prefs.desktopNotifications) {
          showDesktopNotification({
            title: `${sender} · ${accLabel}`,
            body: subject,
            tag: mailKey,
            onClick: () => {
              void openMessage({ ...e.summary, accountId: e.account });
            },
          });
        }
      }

      if (
        (isUnified || e.account === activeAccount) &&
        !activeQuery &&
        (view === 'inbox' || view === 'all')
      ) {
        void loadList({ append: false });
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
  };

  reconnectHandlerRef.current = () => {
    void silentRefreshAfterReconnect();
  };

  // SSE 订阅仅绑定 activeProfile，切换文件夹/邮箱/视图不再反复断开重连。
  useEffect(() => {
    if (!activeProfile) return;
    const sub = subscribeEvents(activeProfile, {
      onEvent: (ev) => eventHandlerRef.current(ev),
      onStateChange: setSseState,
      onReconnect: () => reconnectHandlerRef.current(),
    });
    sseSubRef.current = sub;
    return () => {
      sub.close();
      if (sseSubRef.current === sub) sseSubRef.current = null;
    };
  }, [activeProfile]);

  const unreadCount = useMemo(
    () => messages.filter((m) => !isSeen(m.flags)).length,
    [messages],
  );

  // 回到前台时清零后台新邮件角标并恢复默认图标。
  useEffect(() => {
    const syncVisibility = () => {
      const hidden = document.hidden;
      setIsDocHidden(hidden);
      if (!hidden) setBgNewMailCount(0);
    };
    const onFocus = () => {
      setIsDocHidden(false);
      setBgNewMailCount(0);
    };
    document.addEventListener('visibilitychange', syncVisibility);
    window.addEventListener('focus', onFocus);
    return () => {
      document.removeEventListener('visibilitychange', syncVisibility);
      window.removeEventListener('focus', onFocus);
    };
  }, []);

  useEffect(() => {
    if (isDocHidden && bgNewMailCount > 0) {
      document.title = `(${bgNewMailCount}) 新邮件 · Pigeon`;
      setFaviconBadge(true);
    } else if (unreadCount > 0) {
      document.title = `(${unreadCount}) Pigeon`;
      setFaviconBadge(false);
    } else {
      document.title = 'Pigeon';
      setFaviconBadge(false);
    }
  }, [isDocHidden, bgNewMailCount, unreadCount]);

  const visibleMessages = useMemo(() => {
    if (listFilter === 'unread') return messages.filter((m) => !isSeen(m.flags));
    if (listFilter === 'attachments') return messages.filter((m) => m.has_attachments);
    return messages;
  }, [messages, listFilter]);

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
        setForwardTarget(null);
        setEditDraftTarget(null);
        setComposeAccountId(isUnified ? accounts[0]?.id ?? '' : activeAccount);
        setComposeOpen(true);
      } else if (e.key === '/') {
        if (view !== 'outbox' && searchInputRef.current) {
          e.preventDefault();
          searchInputRef.current.focus();
        }
      } else if (e.key === 'r' || e.key === 'R') {
        if (selectedDetail && selectedAccountId) {
          e.preventDefault();
          setComposeAccountId(selectedAccountId);
          setEditDraftTarget(null);
          setForwardTarget(null);
          setReplyTarget(selectedDetail);
          setComposeOpen(true);
        }
      } else if ((e.key === 'j' || e.key === 'k') && view !== 'outbox') {
        if (visibleMessages.length === 0) return;
        e.preventDefault();
        const curIdx = visibleMessages.findIndex(
          (m) =>
            m.accountId === selectedAccountId &&
            m.uid === selectedDetail?.summary.uid &&
            m.folder === selectedDetail?.summary.folder,
        );
        const nextIdx =
          e.key === 'j'
            ? Math.min(visibleMessages.length - 1, curIdx + 1)
            : Math.max(0, curIdx <= 0 ? 0 : curIdx - 1);
        void openMessage(visibleMessages[nextIdx]);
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
    visibleMessages,
    openMessage,
  ]);

  const switchView = (next: MailboxView, folderPath?: string) => {
    const nextFolder = folderPath ?? activeFolder;
    setView(next);
    if (folderPath !== undefined) setActiveFolder(folderPath);
    detailReqSeqRef.current++;
    setSelectedSummary(null);
    setSelectedDetail(null);
    setLoadingDetail(false);
    setListFilter('all');
    if (next !== 'outbox') {
      const cached = listCacheRef.current.get(`${activeAccount}:${next}:${nextFolder}`);
      setMessages(cached ?? []);
      setHasMore(false);
    }
    setActiveQuery('');
    setSearchInput('');
    setMobileMenuOpen(false);
  };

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

  const handleChangeAccountColor = (accountId: string, color: AccountColorKey) => {
    setPrefs((prev) => ({
      ...prev,
      accountColors: { ...prev.accountColors, [accountId]: color },
    }));
  };

  const handleChangeAccountLabel = (accountId: string, label: string) => {
    const trimmed = label.trim();
    setPrefs((prev) => {
      const nextLabels = { ...prev.accountLabels };
      if (trimmed) {
        nextLabels[accountId] = trimmed;
      } else {
        delete nextLabels[accountId];
      }
      return { ...prev, accountLabels: nextLabels };
    });
  };

  const handleSaveProfiles = (next: ServerProfile[], nextActiveId: string) => {
    setProfiles(next);
    setActiveProfileId(nextActiveId);
    saveProfiles(next);
    saveActiveProfileId(nextActiveId);
  };

  const handleSearchSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    setActiveQuery(searchInput.trim());
  };

  const clearSearch = () => {
    setSearchInput('');
    setActiveQuery('');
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
    attachments: payload.attachments.map((att) => ({
      path: '',
      upload_id: att.upload_id,
      filename: att.filename,
      content_type: att.content_type,
    })),
    save_to: null,
  });

  const handleDownloadAttachment = async (
    accountId: string,
    folder: string,
    uid: number,
    att: AttachmentMeta,
    mode: 'download' | 'preview',
  ): Promise<void> => {
    try {
      const { blob, filename } = await downloadAttachmentBlob(activeProfile, {
        account: accountId,
        folder,
        uid,
        partId: att.part_id,
        fallbackFilename: att.filename,
        inline: mode === 'preview',
      });
      const blobUrl = URL.createObjectURL(blob);
      if (mode === 'preview') {
        const win = window.open(blobUrl, '_blank', 'noopener,noreferrer');
        if (!win) {
          showToast('预览窗口被浏览器拦截，已改为直接下载');
          const a = document.createElement('a');
          a.href = blobUrl;
          a.download = filename;
          document.body.appendChild(a);
          a.click();
          a.remove();
          window.setTimeout(() => URL.revokeObjectURL(blobUrl), 10_000);
        } else {
          window.setTimeout(() => URL.revokeObjectURL(blobUrl), 60_000);
        }
      } else {
        const a = document.createElement('a');
        a.href = blobUrl;
        a.download = filename;
        document.body.appendChild(a);
        a.click();
        a.remove();
        window.setTimeout(() => URL.revokeObjectURL(blobUrl), 10_000);
      }
    } catch (err) {
      showToast(`附件${mode === 'preview' ? '预览' : '下载'}失败：${(err as Error).message}`);
    }
  };

  const handleUploadAttachment = async (file: File): Promise<UploadedAttachment> => {
    return uploadAttachment(activeProfile, file);
  };

  const handleDeleteUploadedAttachment = async (uploadId: string): Promise<void> => {
    await deleteUploadedAttachment(activeProfile, uploadId);
  };

  const handleStageDraftAttachment = async (
    accountId: string,
    folder: string,
    uid: number,
    att: AttachmentMeta,
  ): Promise<UploadedAttachment> => {
    const { blob, filename, contentType } = await downloadAttachmentBlob(activeProfile, {
      account: accountId,
      folder,
      uid,
      partId: att.part_id,
      fallbackFilename: att.filename,
    });
    const file = new File([blob], filename || att.filename, {
      type: contentType || att.content_type || 'application/octet-stream',
    });
    return uploadAttachment(activeProfile, file);
  };

  const handleSaveDraft = async (
    accountId: string,
    payload: DraftPayload,
    options?: { folder?: string | null; replaceUid?: number | null; silent?: boolean },
  ): Promise<{ folder: string; uid: number }> => {
    const res = await rpcCall<{ folder: string; uid: number }>(activeProfile, 'save_draft', {
      account: accountId,
      folder: options?.folder ?? null,
      replace_uid: options?.replaceUid ?? null,
      message: buildOutgoing(payload),
    });
    if (options?.replaceUid) {
      const oldFolder = options.folder ?? res.folder;
      detailCacheRef.current.delete(`${accountId}:${oldFolder}:${options.replaceUid}`);
    }
    if (!options?.silent) {
      showToast(`草稿已保存到 ${res.folder}`);
    }
    if (view === 'drafts') void loadList({ append: false });
    return res;
  };

  const handleDeleteDraft = async (
    accountId: string,
    folder: string,
    uid: number,
    silent?: boolean,
  ): Promise<void> => {
    await rpcCall(activeProfile, 'delete_message', {
      account: accountId,
      folder,
      uid,
    });
    detailCacheRef.current.delete(`${accountId}:${folder}:${uid}`);
    setMessages((prev) =>
      prev.filter((m) => !(m.accountId === accountId && m.folder === folder && m.uid === uid)),
    );
    if (
      selectedAccountId === accountId &&
      (selectedDetail?.summary.folder === folder && selectedDetail?.summary.uid === uid ||
        selectedSummary?.folder === folder && selectedSummary?.uid === uid)
    ) {
      detailReqSeqRef.current++;
      setSelectedSummary(null);
      setSelectedDetail(null);
      setLoadingDetail(false);
    }
    if (!silent) {
      showToast('草稿已丢弃');
    }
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
        from: detail.summary.folder,
        uid: detail.summary.uid,
        to: targetFolder,
      });
      showToast('已移动邮件');
      detailReqSeqRef.current++;
      setSelectedSummary(null);
      setSelectedDetail(null);
      setLoadingDetail(false);
      setMessages((prev) =>
        prev.filter(
          (m) =>
            !(
              m.accountId === accountId &&
              m.folder === detail.summary.folder &&
              m.uid === detail.summary.uid
            ),
        ),
      );
    } catch (err) {
      handleApiError(err);
    }
  };

  const handleUpsertAccount = async (params: Record<string, unknown>) => {
    await rpcCall(activeProfile, 'upsert_account', params);
    const id = params.id ? String(params.id) : '';
    if (id && prefs.accountLabels[id]) {
      setPrefs((prev) => {
        const nextLabels = { ...prev.accountLabels };
        delete nextLabels[id];
        return { ...prev, accountLabels: nextLabels };
      });
    }
    showToast(`${String(params.display_name || params.id)} 已保存并连接`);
    await loadBootstrap();
    if (id) {
      void loadFolders(id);
    }
  };

  const handleRenameAccount = async (accountId: string, displayName: string) => {
    const trimmed = displayName.trim();
    if (!trimmed) return;
    try {
      const saved = await rpcCall<AccountSummary>(activeProfile, 'rename_account', {
        account: accountId,
        display_name: trimmed,
      });
      setAccounts((prev) => prev.map((a) => (a.id === accountId ? saved : a)));
      setPrefs((prev) => {
        if (!prev.accountLabels[accountId]) return prev;
        const nextLabels = { ...prev.accountLabels };
        delete nextLabels[accountId];
        return { ...prev, accountLabels: nextLabels };
      });
      showToast(`已重命名为「${saved.display_name}」`);
    } catch {
      // 兼容旧版 Daemon：若不支持 rename_account，则回退到当前浏览器本地显示名
      handleChangeAccountLabel(accountId, trimmed);
    }
  };

  const handleDeleteAccount = async (accountId: string) => {
    await rpcCall(activeProfile, 'delete_account', { account: accountId });
    showToast(`已移除邮箱 ${accountId}`);
    if (activeAccount === accountId) {
      setActiveAccount('');
      detailReqSeqRef.current++;
      setSelectedSummary(null);
      setSelectedDetail(null);
      setLoadingDetail(false);
    }
    setFoldersByAccount((prev) => {
      const next = { ...prev };
      delete next[accountId];
      return next;
    });
    delete foldersRef.current[accountId];
    await loadBootstrap();
  };

  const accountState = (id: string) =>
    status?.accounts.find((a) => a.account === id)?.state ?? 'disconnected';

  const accountEmailMap = useMemo(() => {
    const map = new Map<string, string>();
    for (const a of accounts) map.set(a.id, a.email.address.toLowerCase());
    return map;
  }, [accounts]);

  const accountMap = useMemo(() => {
    const map = new Map<string, AccountSummary>();
    for (const a of accounts) map.set(a.id, a);
    return map;
  }, [accounts]);

  // 侧边栏去重：过滤掉已放在顶部「邮件视图」的 5 个系统文件夹
  const { labels: customLabels, utilities: utilityFolders } = useMemo(
    () => partitionAccountFolders(activeFolders),
    [activeFolders],
  );

  const isTreeExpanded = (accId: string) =>
    expandedTrees[accId] ?? accounts.length <= 3;

  const toggleTreeExpanded = (accId: string) => {
    setExpandedTrees((prev) => ({
      ...prev,
      [accId]: !(prev[accId] ?? accounts.length <= 3),
    }));
  };

  const currentListTitle = activeQuery
    ? `搜索 · ${activeQuery}`
    : view === 'all'
      ? '所有邮件'
      : view === 'inbox'
        ? '收件箱'
        : view === 'flagged'
          ? '已加星标'
          : view === 'sent'
            ? '已发邮件'
            : view === 'drafts'
              ? '草稿箱'
              : view === 'outbox'
                ? '发件队列'
                : folderDisplayName(activeFolder, activeFolders);

  const sseLabel =
    sseState === 'open' ? '实时推送' : sseState === 'connecting' ? '正在重连' : '推送离线';
  const telemetryTooltip = status
    ? `pid=${status.pid} · 运行 ${formatUptime(status.uptime_secs)} · ${sseLabel}\n点击管理连接节点`
    : `${sseLabel} · 点击管理连接节点`;

  const primaryNavItems: Array<{
    key: MailboxView;
    label: string;
    icon: typeof Inbox;
    amber?: boolean;
  }> = [
    { key: 'all', label: '所有邮件', icon: Mails },
    { key: 'inbox', label: '收件箱', icon: Inbox },
    { key: 'flagged', label: '已加星标', icon: Star },
    { key: 'sent', label: '已发邮件', icon: Send },
    { key: 'drafts', label: '草稿箱', icon: FileEdit, amber: true },
    { key: 'outbox', label: '发件队列', icon: Clock },
  ];

  const showMobileDetail = Boolean(selectedDetail || loadingDetail) && view !== 'outbox';

  const sidebarContent = (
    <>
      {/* 品牌栏 */}
      <div className="flex items-center justify-between px-4 pb-3 pt-4">
        <div className="flex items-center gap-2.5">
          <div className="flex h-7 w-7 items-center justify-center rounded-lg bg-gradient-to-br from-[#3b82f6] via-[#2563eb] to-[#1d4ed8] shadow-xs ring-1 ring-inset ring-white/15">
            <PigeonLogo className="h-6 w-6" />
          </div>
          <span className="text-[15px] font-semibold tracking-[-0.02em] text-[var(--text-primary)]">
            Pigeon
          </span>
        </div>
        <button
          type="button"
          onClick={() => setMobileMenuOpen(false)}
          aria-label="关闭侧边栏"
          className="rounded-lg p-1 text-[var(--text-muted)] hover:bg-[var(--bg-hover)] md:hidden"
        >
          <X className="h-4 w-4" />
        </button>
      </div>

      {/* 写邮件主按钮 */}
      <div className="px-3 pb-3">
        <button
          type="button"
          disabled={accounts.length === 0}
          onClick={() => {
            setReplyTarget(null);
            setForwardTarget(null);
            setEditDraftTarget(null);
            setComposeAccountId(isUnified ? accounts[0]?.id ?? '' : activeAccount);
            setComposeOpen(true);
            setMobileMenuOpen(false);
          }}
          className="flex w-full items-center justify-between rounded-xl bg-[var(--accent)] px-3.5 py-2.5 text-[13px] font-medium text-white shadow-xs transition hover:bg-[var(--accent-hover)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--accent)] focus-visible:ring-offset-2 focus-visible:ring-offset-[var(--bg-rail)] disabled:opacity-40"
        >
          <span className="inline-flex items-center gap-2">
            <PenSquare className="h-4 w-4 stroke-[2]" /> 写邮件
          </span>
          <kbd className="kbd kbd-on-accent hidden md:inline-flex">C</kbd>
        </button>
      </div>

      {/* 导航区（3 分区，零重复） */}
      <nav className="flex-1 space-y-5 overflow-y-auto px-2.5 pb-4" aria-label="邮件与文件夹">
        {/* 分区 1：邮件视图 */}
        <div className="space-y-0.5">
          <div className="px-2 pb-1 text-[11px] font-medium text-[var(--text-muted)]">邮件</div>
          {primaryNavItems.map((item) => {
            const Icon = item.icon;
            const active = view === item.key && !activeQuery;
            const cls = active
              ? item.amber
                ? 'bg-[var(--draft-soft)] font-medium text-[var(--draft-text)]'
                : 'bg-[var(--bg-active)] font-medium text-[var(--accent-text)]'
              : 'text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]';
            return (
              <button
                key={item.key}
                type="button"
                onClick={() => switchView(item.key)}
                className={`flex w-full items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-[13px] transition ${cls}`}
              >
                <Icon className="h-4 w-4 shrink-0 stroke-[1.75]" />
                <span>{item.label}</span>
              </button>
            );
          })}
        </div>

        {/* 分区 2：邮箱账号 */}
        <div className="space-y-0.5">
          <div className="flex items-center justify-between px-2 pb-1">
            <span className="text-[11px] font-medium text-[var(--text-muted)]">邮箱账号</span>
            <button
              type="button"
              onClick={() => openAccountConfig(null)}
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
                setActiveAccount(ALL_ACCOUNTS);
                if (view === 'folder') setView('all');
                detailReqSeqRef.current++;
                setSelectedSummary(null);
                setSelectedDetail(null);
                setLoadingDetail(false);
                setMobileMenuOpen(false);
              }}
              className={`flex w-full items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-[13px] transition ${
                isUnified
                  ? 'bg-[var(--bg-hover)] font-medium text-[var(--text-primary)]'
                  : 'text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
              }`}
            >
              <Layers className="h-4 w-4 shrink-0 stroke-[1.75]" />
              <span className="truncate">全部邮箱</span>
            </button>
          )}

          {accounts.map((acc) => {
            const active = activeAccount === acc.id;
            const st = accountState(acc.id);
            const accTone = getAccountTone(acc.id, prefs.accountColors);
            const accLabel = getAccountLabel(acc, prefs.accountLabels);
            return (
              <div
                key={acc.id}
                className={`group flex items-center gap-1 rounded-lg transition ${
                  active ? 'bg-[var(--bg-hover)]' : 'hover:bg-[var(--bg-hover)]'
                }`}
              >
                <button
                  type="button"
                  title={`${accLabel} (${acc.email.address}) · ${accountStateLabel(st)}`}
                  onClick={() => {
                    setActiveAccount(acc.id);
                    if (view === 'outbox') setView('all');
                    detailReqSeqRef.current++;
                    setSelectedSummary(null);
                    setSelectedDetail(null);
                    setLoadingDetail(false);
                    setMobileMenuOpen(false);
                  }}
                  className={`flex min-w-0 flex-1 items-center justify-between gap-2 rounded-lg py-1.5 pl-2.5 pr-1 text-left text-[13px] transition ${
                    active
                      ? 'font-medium text-[var(--text-primary)]'
                      : 'text-[var(--text-secondary)] group-hover:text-[var(--text-primary)]'
                  }`}
                >
                  <span className="flex min-w-0 items-center gap-2">
                    <span
                      className={`h-2.5 w-2.5 shrink-0 rounded-full ${
                        st === 'syncing' || st === 'connecting'
                          ? 'animate-pulse ring-2 ring-blue-500/35'
                          : st === 'error'
                            ? 'ring-2 ring-rose-500/50'
                            : ''
                      }`}
                      style={{ backgroundColor: accTone.dot }}
                      aria-hidden="true"
                    />
                    <span className="truncate">{accLabel}</span>
                  </span>
                  <span className="truncate text-[11px] text-[var(--text-muted)] group-hover:hidden">
                    {acc.email.address.split('@')[0]}
                  </span>
                </button>
                <button
                  type="button"
                  onClick={() => openAccountConfig(acc.id)}
                  title="配置此邮箱 / 更新授权码"
                  aria-label={`配置 ${accLabel}`}
                  className="mr-1 inline-flex h-6 w-6 shrink-0 cursor-pointer items-center justify-center rounded-md text-[var(--text-muted)] opacity-0 transition hover:bg-[var(--bg-canvas)]/70 hover:text-[var(--text-primary)] focus-visible:opacity-100 group-hover:opacity-100"
                >
                  <Settings className="h-3.5 w-3.5" />
                </button>
              </div>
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

        {/* 分区 3：自定义标签 & 垃圾/回收站（全部邮箱模式下按账号折叠） */}
        {isUnified && accounts.length > 1 ? (
          <div className="space-y-1">
            <div className="px-2 pb-1 text-[11px] font-medium text-[var(--text-muted)]">
              各账号目录
            </div>
            {accounts.map((acc) => {
              const accFolders = foldersByAccount[acc.id] ?? [];
              const { labels, utilities } = partitionAccountFolders(accFolders);
              if (labels.length === 0 && utilities.length === 0) return null;
              const expanded = isTreeExpanded(acc.id);
              const accTone = getAccountTone(acc.id, prefs.accountColors);
              const accLabel = getAccountLabel(acc, prefs.accountLabels);

              return (
                <div key={acc.id} className="space-y-0.5">
                  <button
                    type="button"
                    aria-expanded={expanded}
                    onClick={() => toggleTreeExpanded(acc.id)}
                    className="flex w-full items-center gap-1.5 rounded-lg px-2 py-1 text-left text-xs font-medium text-[var(--text-secondary)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                  >
                    {expanded ? (
                      <ChevronDown className="h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]" />
                    ) : (
                      <ChevronRight className="h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]" />
                    )}
                    <span
                      className="h-2 w-2 shrink-0 rounded-full"
                      style={{ backgroundColor: accTone.dot }}
                      aria-hidden="true"
                    />
                    <span className="truncate">{accLabel}</span>
                  </button>

                  {expanded && (
                    <div className="ml-3 space-y-0.5 border-l border-[var(--border)] pl-2">
                      {labels.map((f) => (
                        <button
                          key={f.path}
                          type="button"
                          onClick={() => {
                            setActiveAccount(acc.id);
                            switchView('folder', f.path);
                          }}
                          className="flex w-full items-center gap-2 rounded-lg px-2 py-1 text-left text-[12.5px] text-[var(--text-secondary)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                        >
                          <span
                            className="h-1.5 w-1.5 shrink-0 rounded-full"
                            style={{ backgroundColor: labelDotColor(f.name) }}
                            aria-hidden="true"
                          />
                          <span className="truncate">{f.name}</span>
                        </button>
                      ))}
                      {utilities.map((f) => (
                        <button
                          key={f.path}
                          type="button"
                          onClick={() => {
                            setActiveAccount(acc.id);
                            switchView('folder', f.path);
                          }}
                          className="flex w-full items-center gap-2 rounded-lg px-2 py-1 text-left text-[12.5px] text-[var(--text-muted)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                        >
                          {f.special_use === 'junk' ? (
                            <AlertTriangle className="h-3.5 w-3.5 shrink-0 stroke-[1.75]" />
                          ) : (
                            <Trash2 className="h-3.5 w-3.5 shrink-0 stroke-[1.75]" />
                          )}
                          <span className="truncate">{f.name}</span>
                        </button>
                      ))}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        ) : (
          !isUnified &&
          (customLabels.length > 0 || utilityFolders.length > 0) && (
            <div className="space-y-0.5">
              {customLabels.length > 0 && (
                <>
                  <div className="px-2 pb-1 text-[11px] font-medium text-[var(--text-muted)]">
                    标签与目录
                  </div>
                  {customLabels.map((f) => {
                    const active = view === 'folder' && !activeQuery && activeFolder === f.path;
                    return (
                      <button
                        key={f.path}
                        type="button"
                        onClick={() => switchView('folder', f.path)}
                        className={`flex w-full items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-[13px] transition ${
                          active
                            ? 'bg-[var(--bg-active)] font-medium text-[var(--accent-text)]'
                            : 'text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
                        }`}
                      >
                        <span
                          className="h-2 w-2 shrink-0 rounded-full"
                          style={{ backgroundColor: labelDotColor(f.name) }}
                          aria-hidden="true"
                        />
                        <span className="truncate">{f.name}</span>
                      </button>
                    );
                  })}
                </>
              )}

              {utilityFolders.length > 0 && (
                <div
                  className={
                    customLabels.length > 0 ? 'mt-2 border-t border-[var(--border)] pt-2' : ''
                  }
                >
                  {utilityFolders.map((f) => {
                    const active = view === 'folder' && !activeQuery && activeFolder === f.path;
                    return (
                      <button
                        key={f.path}
                        type="button"
                        onClick={() => switchView('folder', f.path)}
                        className={`flex w-full items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-[13px] transition ${
                          active
                            ? 'bg-[var(--bg-active)] font-medium text-[var(--accent-text)]'
                            : 'text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
                        }`}
                      >
                        {f.special_use === 'junk' ? (
                          <AlertTriangle className="h-4 w-4 shrink-0 stroke-[1.75]" />
                        ) : (
                          <Trash2 className="h-4 w-4 shrink-0 stroke-[1.75]" />
                        )}
                        <span className="truncate">{f.name}</span>
                      </button>
                    );
                  })}
                </div>
              )}
            </div>
          )
        )}
      </nav>

      {/* 底部节点状态 & 设置 / 主题 */}
      <div className="flex items-center justify-between gap-1.5 border-t border-[var(--border)] px-3 py-2.5">
        <div className="flex min-w-0 flex-1 items-center gap-1">
          <button
            type="button"
            onClick={() => {
              setShowConnModal(true);
              setMobileMenuOpen(false);
            }}
            title={telemetryTooltip}
            className="flex min-w-0 flex-1 cursor-pointer items-center gap-2 rounded-lg px-2 py-1.5 text-left text-xs text-[var(--text-secondary)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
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
          {sseState === 'connecting' && (
            <span className="shrink-0 text-[10px] text-[var(--text-muted)]">重连中</span>
          )}
          {sseState === 'closed' && (
            <button
              type="button"
              onClick={() => sseSubRef.current?.reconnectNow()}
              className="shrink-0 cursor-pointer rounded-md bg-[var(--danger-soft)] px-1.5 py-0.5 text-[10px] font-medium text-[var(--danger)] transition hover:brightness-95"
            >
              重连
            </button>
          )}
        </div>
        <div className="flex shrink-0 items-center gap-0.5">
          <button
            type="button"
            onClick={() => {
              setShowSettingsModal(true);
              setMobileMenuOpen(false);
            }}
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
    </>
  );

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
            输入密钥
          </button>
        </div>
      )}

      <div className="relative flex min-h-0 flex-1">
        {/* 桌面端固定左栏 */}
        <aside className="hidden w-60 shrink-0 flex-col border-r border-[var(--border)] bg-[var(--bg-rail)] md:flex">
          {sidebarContent}
        </aside>

        {/* 移动端抽屉左栏 */}
        {mobileMenuOpen && (
          <div className="fixed inset-0 z-40 flex md:hidden">
            <div
              className="fixed inset-0 bg-black/40 backdrop-blur-[1px]"
              onClick={() => setMobileMenuOpen(false)}
              aria-hidden="true"
            />
            <aside className="relative z-10 flex h-full w-64 max-w-[82vw] flex-col border-r border-[var(--border)] bg-[var(--bg-rail)] shadow-2xl">
              {sidebarContent}
            </aside>
          </div>
        )}

        {/* 中栏：邮件列表 */}
        {view !== 'outbox' && (
          <section
            className={`${
              showMobileDetail ? 'hidden md:flex' : 'flex'
            } w-full shrink-0 flex-col border-r border-[var(--border)] bg-[var(--bg-canvas)] md:w-[356px] lg:w-[388px]`}
          >
            <div className="shrink-0 border-b border-[var(--border)] px-4 pb-2.5 pt-3.5 md:pt-4">
              <div className="flex items-center justify-between gap-2">
                <div className="flex min-w-0 items-center gap-2">
                  <button
                    type="button"
                    onClick={() => setMobileMenuOpen(true)}
                    aria-label="打开菜单"
                    className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-lg text-[var(--text-secondary)] hover:bg-[var(--bg-subtle)] md:hidden"
                  >
                    <Menu className="h-4.5 w-4.5" />
                  </button>
                  <h1 className="truncate text-[15px] font-semibold tracking-[-0.015em] text-[var(--text-primary)]">
                    {currentListTitle}
                  </h1>
                  <span className="tabular-nums text-xs font-normal text-[var(--text-muted)]">
                    {visibleMessages.length}
                  </span>
                </div>
                <button
                  type="button"
                  aria-label="刷新列表"
                  title="刷新"
                  onClick={() => void loadList({ append: false })}
                  className="inline-flex h-7 w-7 items-center justify-center rounded-lg text-[var(--text-secondary)] transition hover:bg-[var(--bg-subtle)] hover:text-[var(--text-primary)]"
                >
                  <RefreshCw className={`h-3.5 w-3.5 ${loadingList ? 'animate-spin' : ''}`} />
                </button>
              </div>

              {view !== 'drafts' && (
                <>
                  <form onSubmit={handleSearchSubmit} className="mt-2.5">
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
                        title={
                          searchRemote
                            ? '搜索邮箱全部历史邮件，点击切换为仅搜索本地缓存'
                            : '搜索本地已缓存邮件（秒出结果），点击切换为全邮箱搜索'
                        }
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

                  {/* 分段过滤条 */}
                  <div className="mt-2 inline-flex items-center rounded-lg bg-[var(--bg-subtle)] p-0.5">
                    {(
                      [
                        { id: 'all', label: '全部' },
                        {
                          id: 'unread',
                          label: unreadCount > 0 ? `未读 ${unreadCount}` : '未读',
                        },
                        { id: 'attachments', label: '含附件' },
                      ] as const
                    ).map((chip) => {
                      const active = listFilter === chip.id;
                      return (
                        <button
                          key={chip.id}
                          type="button"
                          onClick={() => setListFilter(chip.id)}
                          className={`rounded-md px-2.5 py-1 text-[11px] font-medium transition ${
                            active
                              ? 'bg-[var(--bg-canvas)] text-[var(--text-primary)] shadow-[0_1px_2px_rgba(0,0,0,0.06)]'
                              : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                          }`}
                        >
                          {chip.label}
                        </button>
                      );
                    })}
                  </div>
                </>
              )}
            </div>

            {/* 刷新已有列表时的细进度条 */}
            {loadingList && messages.length > 0 && <div className="progress-indeterminate shrink-0" />}

            <p className="sr-only" role="status">
              {loadingList ? '正在加载邮件列表' : ''}
            </p>

            <div className="flex-1 overflow-y-auto bg-[var(--bg-list)]">
              {loadingList && messages.length === 0 ? (
                <ListSkeleton />
              ) : visibleMessages.length === 0 ? (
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
                      {view === 'drafts'
                        ? '草稿箱是空的'
                        : listFilter !== 'all'
                          ? '当前筛选下没有邮件'
                          : '没有匹配的邮件'}
                    </p>
                    <p className="text-xs text-[var(--text-muted)]">
                      {view === 'drafts'
                        ? '保存的邮件草稿会同步显示在这里'
                        : listFilter !== 'all'
                          ? '可以切换回「全部」查看已加载邮件'
                          : activeQuery
                            ? '换个关键词试试，或切换搜索范围'
                            : '当前视图暂无邮件'}
                    </p>
                  </div>
                  {view === 'drafts' && accounts.length > 0 && (
                    <button
                      type="button"
                      onClick={() => {
                        setReplyTarget(null);
                        setForwardTarget(null);
                        setEditDraftTarget(null);
                        setComposeAccountId(isUnified ? accounts[0]?.id ?? '' : activeAccount);
                        setComposeOpen(true);
                      }}
                      className="mt-1 inline-flex items-center gap-1.5 rounded-lg bg-[var(--accent)] px-3.5 py-2 text-xs font-medium text-white shadow-xs transition hover:bg-[var(--accent-hover)]"
                    >
                      <PenSquare className="h-3.5 w-3.5" /> 写一封新邮件
                    </button>
                  )}
                  {listFilter !== 'all' && (
                    <button
                      type="button"
                      onClick={() => setListFilter('all')}
                      className="mt-1 rounded-lg border border-[var(--border)] px-3 py-1.5 text-xs font-medium text-[var(--text-primary)] transition hover:bg-[var(--bg-subtle)]"
                    >
                      显示全部
                    </button>
                  )}
                  {listFilter === 'all' && activeQuery && (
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
                <div className="space-y-2 p-2.5">
                  {visibleMessages.map((m) => {
                    const seen = isSeen(m.flags);
                    const flagged = isFlagged(m.flags);
                    const activeSummary = selectedSummary ?? selectedDetail?.summary ?? null;
                    const active =
                      selectedAccountId === m.accountId &&
                      activeSummary?.uid === m.uid &&
                      activeSummary?.folder === m.folder;
                    const primaryAddr =
                      view === 'drafts' || view === 'sent' ? m.to[0] : m.from[0];
                    const senderName =
                      view === 'drafts'
                        ? m.to[0]
                          ? `收件人: ${formatShortAddress(m.to[0])}`
                          : '未填写收件人'
                        : view === 'sent'
                          ? `发给: ${formatShortAddress(m.to[0])}`
                          : formatShortAddress(m.from[0]);
                    const avatarSeed = primaryAddr?.address || senderName;
                    const tone = getAvatarTone(avatarSeed);
                    const initials = getInitials(
                      view === 'drafts' || view === 'sent'
                        ? m.to[0]?.name || m.to[0]?.address || '邮'
                        : formatShortAddress(m.from[0]),
                    );

                    // 智能副标题：优先正文预览；否则若收件人是别别名地址（如 lucas@ibnk.xyz），显式标出 `→ ...`
                    const ownAddr = accountEmailMap.get(m.accountId);
                    const toAddr = m.to[0]?.address?.toLowerCase();
                    const subLine = m.preview?.trim()
                      ? m.preview.trim()
                      : view !== 'sent' && view !== 'drafts' && toAddr && ownAddr && toAddr !== ownAddr
                        ? `→ ${m.to[0].address}`
                        : m.from[0]?.name
                          ? m.from[0].address
                          : '';

                    const accTone = getAccountTone(m.accountId, prefs.accountColors);
                    const accInfo = accountMap.get(m.accountId);
                    const accLabel = getAccountLabel(accInfo, prefs.accountLabels, m.accountId);
                    const accEmail = accInfo?.email.address ?? '';
                    const cardStyle: CSSProperties = prefs.tintCardsByAccount
                      ? active
                        ? ({
                            '--item-bg': accTone.cardActiveBg,
                            '--item-border': accTone.cardActiveBorder,
                            '--item-border-hover': accTone.cardActiveBorder,
                          } as CSSProperties)
                        : ({
                            '--item-bg': accTone.cardBg,
                            '--item-border': accTone.cardBorder,
                            '--item-border-hover': accTone.cardBorderHover,
                          } as CSSProperties)
                      : active
                        ? ({
                            '--item-bg': 'var(--bg-active)',
                            '--item-border': 'color-mix(in oklab, var(--accent) 35%, transparent)',
                            '--item-border-hover':
                              'color-mix(in oklab, var(--accent) 35%, transparent)',
                          } as CSSProperties)
                        : {};

                    return (
                      <button
                        key={`${m.accountId}-${m.folder}-${m.uid}`}
                        type="button"
                        onClick={() => void openMessage(m)}
                        style={cardStyle}
                        className={`msg-card flex w-full items-start gap-3 rounded-[14px] border p-3.5 text-left transition duration-150 ${
                          active ? '' : 'shadow-[var(--shadow-card)]'
                        }`}
                      >
                        <div
                          className="mt-0.5 flex h-8 w-8 shrink-0 items-center justify-center rounded-full text-xs font-semibold"
                          style={{ backgroundColor: tone.bg, color: tone.fg }}
                          aria-hidden="true"
                        >
                          {initials}
                        </div>

                        <div className="min-w-0 flex-1 space-y-1">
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
                                    className="h-1.5 w-1.5 shrink-0 rounded-full"
                                    style={{
                                      backgroundColor: prefs.tintCardsByAccount
                                        ? accTone.dot
                                        : 'var(--accent)',
                                    }}
                                  />
                                )
                              )}
                              <span
                                className={`min-w-0 truncate text-[13px] ${
                                  seen && view !== 'drafts'
                                    ? 'font-normal text-[var(--text-secondary)]'
                                    : 'font-semibold text-[var(--text-primary)]'
                                }`}
                              >
                                {senderName}
                              </span>
                              {isUnified && (
                                <span
                                  title={`收件邮箱：${accLabel}${accEmail ? ` <${accEmail}>` : ''}`}
                                  style={{
                                    backgroundColor: accTone.bg,
                                    color: accTone.fg,
                                    borderColor: accTone.border,
                                  }}
                                  className="inline-flex shrink-0 items-center gap-1 rounded-md border px-1.5 py-0.5 text-[10.5px] font-medium leading-none"
                                >
                                  <span
                                    className="h-1.5 w-1.5 shrink-0 rounded-full"
                                    style={{ backgroundColor: accTone.dot }}
                                    aria-hidden="true"
                                  />
                                  <span className="max-w-[104px] truncate">{accLabel}</span>
                                </span>
                              )}
                              {flagged && (
                                <Star
                                  aria-label="已加星标"
                                  className="h-3 w-3 shrink-0 fill-amber-400 text-amber-400"
                                />
                              )}
                            </div>
                            <span className="tabular-nums shrink-0 text-[11px] text-[var(--text-muted)]">
                              {formatDateShort(m.date)}
                            </span>
                          </div>

                          <div
                            className={`text-[13px] leading-[1.4] ${
                              m.preview?.trim() ? 'truncate' : 'line-clamp-2'
                            } ${
                              seen && view !== 'drafts'
                                ? 'font-normal text-[var(--text-primary)]/90'
                                : 'font-medium text-[var(--text-primary)]'
                            }`}
                          >
                            {m.subject || '（无主题）'}
                          </div>

                          {(subLine || m.has_attachments) && (
                            <div className="flex items-center justify-between gap-2 pt-0.5">
                              <span className="truncate text-[11.5px] text-[var(--text-muted)]">
                                {subLine}
                              </span>
                              {m.has_attachments && (
                                <Paperclip
                                  aria-label="含附件"
                                  className="h-3 w-3 shrink-0 text-[var(--text-muted)]"
                                />
                              )}
                            </div>
                          )}
                        </div>
                      </button>
                    );
                  })}

                  {/* 追加式「加载更多」按钮 */}
                  <div className="px-1 pb-3 pt-2">
                    {!activeQuery && hasMore ? (
                      <button
                        type="button"
                        disabled={loadingMore}
                        onClick={() => void loadList({ append: true })}
                        className="flex w-full items-center justify-center gap-2 rounded-[14px] border border-[var(--card-border)] bg-[var(--card-bg)] px-3 py-2 text-xs font-medium text-[var(--text-primary)] shadow-[var(--shadow-card)] transition hover:border-[var(--card-border-hover)] disabled:opacity-50"
                      >
                        {loadingMore ? (
                          <>
                            <RefreshCw className="h-3.5 w-3.5 animate-spin" />
                            <span>加载中…</span>
                          </>
                        ) : (
                          <span>加载更多邮件（已显示 {messages.length} 封）</span>
                        )}
                      </button>
                    ) : (
                      <p className="py-1 text-center text-[11px] text-[var(--text-muted)]">
                        已显示全部 {visibleMessages.length} 封
                      </p>
                    )}
                  </div>
                </div>
              )}
            </div>
          </section>
        )}

        {/* 右栏：阅读区 / 首次欢迎引导 / 发件队列 */}
        <main
          className={`${
            view === 'outbox' || showMobileDetail || authError || (status && accounts.length === 0)
              ? 'flex'
              : 'hidden md:flex'
          } min-w-0 flex-1 flex-col bg-[var(--bg-canvas)]`}
        >
          {authError ? (
            <div className="flex h-full flex-col items-center justify-center gap-5 bg-[var(--bg-canvas)] px-6 text-center">
              <div className="flex h-14 w-14 items-center justify-center rounded-2xl bg-gradient-to-br from-[#3b82f6] via-[#2563eb] to-[#1d4ed8] shadow-sm ring-1 ring-inset ring-white/15">
                <PigeonLogo className="h-12 w-12" />
              </div>
              <div className="max-w-sm space-y-1.5">
                <h2 className="text-lg font-semibold tracking-[-0.02em] text-[var(--text-primary)]">
                  欢迎使用 Pigeon
                </h2>
                <p className="text-xs leading-relaxed text-[var(--text-muted)]">
                  输入一次访问密钥即可连接你的邮件服务；如果你有{' '}
                  <code className="rounded bg-[var(--bg-subtle)] px-1 py-0.5 font-mono text-[var(--text-secondary)]">
                    #token=...
                  </code>{' '}
                  一键登录链接，直接打开即可自动配好。
                </p>
              </div>
              <button
                type="button"
                onClick={() => setShowConnModal(true)}
                className="inline-flex items-center gap-2 rounded-xl bg-[var(--accent)] px-5 py-2.5 text-sm font-medium text-white shadow-xs transition hover:bg-[var(--accent-hover)]"
              >
                输入访问密钥
              </button>
            </div>
          ) : status && accounts.length === 0 && view !== 'outbox' ? (
            <div className="flex h-full flex-col items-center justify-center gap-6 bg-[var(--bg-canvas)] px-6 text-center">
              <div className="flex h-14 w-14 items-center justify-center rounded-2xl border border-[var(--border)] bg-[var(--accent-soft)] text-[var(--accent-text)]">
                <Mail className="h-7 w-7 stroke-[1.75]" />
              </div>
              <div className="max-w-md space-y-1.5">
                <h2 className="text-lg font-semibold tracking-[-0.02em] text-[var(--text-primary)]">
                  添加你的第一个邮箱
                </h2>
                <p className="text-xs leading-relaxed text-[var(--text-muted)]">
                  选一个常用邮箱，输入地址和应用密码 / 授权码就能立即收发邮件，无需配置服务器。
                </p>
              </div>
              <div className="grid w-full max-w-md grid-cols-2 gap-2.5 sm:grid-cols-3">
                {[
                  { key: 'gmail', label: 'Gmail' },
                  { key: 'qq', label: 'QQ 邮箱' },
                  { key: '163', label: '网易 163' },
                  { key: 'outlook', label: 'Outlook' },
                  { key: 'fastmail', label: 'Fastmail' },
                  { key: 'custom', label: '其他邮箱' },
                ].map((p) => (
                  <button
                    key={p.key}
                    type="button"
                    onClick={() => {
                      setAccountPreset(p.key);
                      setShowAccountsModal(true);
                    }}
                    className="rounded-xl border border-[var(--border)] bg-[var(--bg-subtle)]/60 px-3 py-3 text-xs font-medium text-[var(--text-primary)] transition hover:border-[var(--accent)]/40 hover:bg-[var(--accent-soft)] hover:text-[var(--accent-text)]"
                  >
                    {p.label}
                  </button>
                ))}
              </div>
            </div>
          ) : view === 'outbox' ? (
            <div className="flex h-full flex-col">
              <div className="flex shrink-0 items-center border-b border-[var(--border)] px-3 py-2 md:hidden">
                <button
                  type="button"
                  onClick={() => setMobileMenuOpen(true)}
                  aria-label="打开菜单"
                  className="inline-flex h-8 w-8 items-center justify-center rounded-lg text-[var(--text-secondary)] hover:bg-[var(--bg-subtle)]"
                >
                  <Menu className="h-4.5 w-4.5" />
                </button>
                <span className="ml-2 text-sm font-semibold">发件队列</span>
              </div>
              <div className="min-h-0 flex-1">
                <OutboxView
                  items={outbox}
                  pendingOnly={outboxPendingOnly}
                  loading={loadingOutbox}
                  onTogglePending={setOutboxPendingOnly}
                  onRefresh={() => void loadOutbox()}
                />
              </div>
            </div>
          ) : (
            <MessagePane
              accountId={selectedAccountId}
              accountLabel={getAccountLabel(
                accountMap.get(selectedAccountId),
                prefs.accountLabels,
                selectedAccountId,
              )}
              accountColors={prefs.accountColors}
              detail={selectedDetail}
              pendingSummary={selectedSummary}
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
              onToggleSeen={handleToggleSeen}
              onToggleFlagged={handleToggleFlagged}
              onBack={() => {
                detailReqSeqRef.current++;
                setSelectedSummary(null);
                setSelectedDetail(null);
                setLoadingDetail(false);
              }}
              onReply={(accId, detail) => {
                setComposeAccountId(accId);
                setEditDraftTarget(null);
                setForwardTarget(null);
                setReplyTarget(detail);
                setComposeOpen(true);
              }}
              onForward={(accId, detail) => {
                setComposeAccountId(accId);
                setEditDraftTarget(null);
                setReplyTarget(null);
                setForwardTarget(detail);
                setComposeOpen(true);
              }}
              onEditDraft={(accId, detail) => {
                setComposeAccountId(accId);
                setReplyTarget(null);
                setForwardTarget(null);
                setEditDraftTarget(detail);
                setComposeOpen(true);
              }}
              onMove={handleMove}
              onDownloadAttachment={handleDownloadAttachment}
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
          accountColors={prefs.accountColors}
          accountLabels={prefs.accountLabels}
          initialPreset={accountPreset}
          initialAccountId={configAccountId}
          onChangeAccountColor={handleChangeAccountColor}
          onChangeAccountLabel={handleChangeAccountLabel}
          onUpsert={handleUpsertAccount}
          onDelete={handleDeleteAccount}
          onClose={() => {
            setShowAccountsModal(false);
            setConfigAccountId(null);
            setAccountPreset('gmail');
          }}
        />
      )}

      {showSettingsModal && (
        <SettingsModal
          theme={theme}
          prefs={prefs}
          accounts={accounts}
          onChangeTheme={setTheme}
          onChangePrefs={setPrefs}
          onConfigureAccount={(id) => openAccountConfig(id)}
          onAddAccount={() => openAccountConfig(null)}
          onRenameAccount={handleRenameAccount}
          onClose={() => setShowSettingsModal(false)}
        />
      )}

      {composeOpen && (
        <ComposeModal
          accounts={accounts}
          accountLabels={prefs.accountLabels}
          defaultAccountId={composeAccountId || accounts[0]?.id || ''}
          replyTo={replyTarget}
          forwardOf={forwardTarget}
          editDraft={editDraftTarget}
          onSaveDraft={handleSaveDraft}
          onDeleteDraft={handleDeleteDraft}
          onSend={handleSend}
          onUploadAttachment={handleUploadAttachment}
          onDeleteUploadedAttachment={handleDeleteUploadedAttachment}
          onStageDraftAttachment={handleStageDraftAttachment}
          onClose={() => setComposeOpen(false)}
        />
      )}
    </div>
  );
}
