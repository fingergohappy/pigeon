export type ThemeMode = 'light' | 'dark' | 'system';

const THEME_STORAGE_KEY = 'pigeon.theme.v1';
const PREFS_STORAGE_KEY = 'pigeon.prefs.v1';

export type AccountColorKey =
  | 'blue'
  | 'emerald'
  | 'violet'
  | 'amber'
  | 'rose'
  | 'cyan'
  | 'orange'
  | 'slate';

export interface UserPreferences {
  autoLoadImages: boolean;
  trustedSenders: string[];
  accountColors: Record<string, AccountColorKey>;
  accountLabels: Record<string, string>;
  tintCardsByAccount: boolean;
  desktopNotifications: boolean;
  notificationSound: boolean;
  notifyOnlyWhenHidden: boolean;
}

const VALID_ACCOUNT_COLORS = new Set<AccountColorKey>([
  'blue',
  'emerald',
  'violet',
  'amber',
  'rose',
  'cyan',
  'orange',
  'slate',
]);

export function loadPrefs(): UserPreferences {
  try {
    const raw = localStorage.getItem(PREFS_STORAGE_KEY);
    if (!raw) {
      return {
        autoLoadImages: false,
        trustedSenders: [],
        accountColors: {},
        accountLabels: {},
        tintCardsByAccount: true,
        desktopNotifications: true,
        notificationSound: true,
        notifyOnlyWhenHidden: false,
      };
    }
    const parsed = JSON.parse(raw) as Partial<UserPreferences>;
    const normalized = Array.isArray(parsed.trustedSenders)
      ? Array.from(
          new Set(
            parsed.trustedSenders
              .filter((s): s is string => typeof s === 'string')
              .map((s) => s.trim().toLowerCase())
              .filter(Boolean),
          ),
        )
      : [];
    const accountColors: Record<string, AccountColorKey> = {};
    if (parsed.accountColors && typeof parsed.accountColors === 'object') {
      for (const [k, v] of Object.entries(parsed.accountColors)) {
        if (typeof v === 'string' && VALID_ACCOUNT_COLORS.has(v as AccountColorKey)) {
          accountColors[k] = v as AccountColorKey;
        }
      }
    }
    const accountLabels: Record<string, string> = {};
    if (parsed.accountLabels && typeof parsed.accountLabels === 'object') {
      for (const [k, v] of Object.entries(parsed.accountLabels)) {
        if (typeof v === 'string') {
          const trimmed = v.trim();
          if (trimmed) accountLabels[k] = trimmed;
        }
      }
    }
    return {
      autoLoadImages: Boolean(parsed.autoLoadImages),
      trustedSenders: normalized,
      accountColors,
      accountLabels,
      tintCardsByAccount:
        typeof parsed.tintCardsByAccount === 'boolean' ? parsed.tintCardsByAccount : true,
      desktopNotifications:
        typeof parsed.desktopNotifications === 'boolean' ? parsed.desktopNotifications : true,
      notificationSound:
        typeof parsed.notificationSound === 'boolean' ? parsed.notificationSound : true,
      notifyOnlyWhenHidden:
        typeof parsed.notifyOnlyWhenHidden === 'boolean' ? parsed.notifyOnlyWhenHidden : false,
    };
  } catch {
    return {
      autoLoadImages: false,
      trustedSenders: [],
      accountColors: {},
      accountLabels: {},
      tintCardsByAccount: true,
      desktopNotifications: true,
      notificationSound: true,
      notifyOnlyWhenHidden: false,
    };
  }
}

export function savePrefs(prefs: UserPreferences): void {
  try {
    localStorage.setItem(PREFS_STORAGE_KEY, JSON.stringify(prefs));
  } catch {
    // ignore storage errors
  }
}

export function loadTheme(): ThemeMode {
  try {
    const val = localStorage.getItem(THEME_STORAGE_KEY);
    if (val === 'light' || val === 'dark' || val === 'system') return val;
  } catch {
    // ignore storage errors
  }
  return 'light';
}

export function saveTheme(mode: ThemeMode): void {
  try {
    localStorage.setItem(THEME_STORAGE_KEY, mode);
  } catch {
    // ignore storage errors
  }
}

export function applyTheme(mode: ThemeMode): void {
  document.documentElement.dataset.theme = mode;
}

/**
 * 提取发件人姓名或邮箱的首字符作为头像字形（支持中英文）。
 */
export function getInitials(label: string): string {
  const cleaned = label.trim().replace(/^["'<]+/, '');
  if (!cleaned) return '?';
  const match = cleaned.match(/[A-Za-z0-9\u4e00-\u9fff]/);
  return match ? match[0].toUpperCase() : cleaned[0].toUpperCase();
}

export interface AvatarTone {
  bg: string;
  fg: string;
}

const AVATAR_TONES: AvatarTone[] = [
  { bg: 'light-dark(#e0ecff, rgba(59,130,246,0.22))', fg: 'light-dark(#1d4ed8, #93c5fd)' },
  { bg: 'light-dark(#e6f4ea, rgba(34,197,94,0.20))', fg: 'light-dark(#15803d, #86efac)' },
  { bg: 'light-dark(#fef3c7, rgba(245,158,11,0.20))', fg: 'light-dark(#b45309, #fcd34d)' },
  { bg: 'light-dark(#f3e8ff, rgba(168,85,247,0.22))', fg: 'light-dark(#7e22ce, #d8b4fe)' },
  { bg: 'light-dark(#ffe4e6, rgba(244,63,94,0.20))', fg: 'light-dark(#be123c, #fda4af)' },
  { bg: 'light-dark(#e0f2fe, rgba(14,165,233,0.20))', fg: 'light-dark(#0369a1, #7dd3fc)' },
  { bg: 'light-dark(#f1f5f9, rgba(148,163,184,0.20))', fg: 'light-dark(#334155, #cbd5e1)' },
  { bg: 'light-dark(#ffedd5, rgba(249,115,22,0.20))', fg: 'light-dark(#c2410c, #fdba74)' },
];

export function getAvatarTone(seed: string): AvatarTone {
  let hash = 0;
  for (let i = 0; i < seed.length; i += 1) {
    hash = (hash * 31 + seed.charCodeAt(i)) | 0;
  }
  return AVATAR_TONES[Math.abs(hash) % AVATAR_TONES.length];
}

export interface AccountTone {
  key: AccountColorKey;
  label: string;
  dot: string;
  bg: string;
  fg: string;
  border: string;
  cardBg: string;
  cardBorder: string;
  cardBorderHover: string;
  cardActiveBg: string;
  cardActiveBorder: string;
}

export const ACCOUNT_COLOR_OPTIONS: AccountTone[] = [
  {
    key: 'blue',
    label: '蓝',
    dot: 'light-dark(#2563eb, #60a5fa)',
    bg: 'light-dark(rgba(37,99,235,0.09), rgba(59,130,246,0.18))',
    fg: 'light-dark(#1d4ed8, #93c5fd)',
    border: 'light-dark(rgba(37,99,235,0.22), rgba(96,165,250,0.32))',
    cardBg: 'light-dark(#f5f9ff, #181f2b)',
    cardBorder: 'light-dark(rgba(37,99,235,0.13), rgba(96,165,250,0.18))',
    cardBorderHover: 'light-dark(rgba(37,99,235,0.28), rgba(96,165,250,0.34))',
    cardActiveBg: 'light-dark(#eaf2ff, #1e2a3f)',
    cardActiveBorder: 'light-dark(rgba(37,99,235,0.42), rgba(96,165,250,0.52))',
  },
  {
    key: 'emerald',
    label: '绿',
    dot: 'light-dark(#059669, #34d399)',
    bg: 'light-dark(rgba(5,150,105,0.09), rgba(16,185,129,0.18))',
    fg: 'light-dark(#047857, #6ee7b7)',
    border: 'light-dark(rgba(5,150,105,0.22), rgba(52,211,153,0.32))',
    cardBg: 'light-dark(#f3fbf7, #16221e)',
    cardBorder: 'light-dark(rgba(5,150,105,0.14), rgba(52,211,153,0.18))',
    cardBorderHover: 'light-dark(rgba(5,150,105,0.28), rgba(52,211,153,0.34))',
    cardActiveBg: 'light-dark(#e5f7ee, #1a2f28)',
    cardActiveBorder: 'light-dark(rgba(5,150,105,0.42), rgba(52,211,153,0.50))',
  },
  {
    key: 'violet',
    label: '紫',
    dot: 'light-dark(#7c3aed, #a78bfa)',
    bg: 'light-dark(rgba(124,58,237,0.09), rgba(139,92,246,0.2))',
    fg: 'light-dark(#6d28d9, #c4b5fd)',
    border: 'light-dark(rgba(124,58,237,0.22), rgba(167,139,250,0.32))',
    cardBg: 'light-dark(#f8f6ff, #1e1b29)',
    cardBorder: 'light-dark(rgba(124,58,237,0.13), rgba(167,139,250,0.19))',
    cardBorderHover: 'light-dark(rgba(124,58,237,0.28), rgba(167,139,250,0.35))',
    cardActiveBg: 'light-dark(#efeaff, #27223a)',
    cardActiveBorder: 'light-dark(rgba(124,58,237,0.42), rgba(167,139,250,0.52))',
  },
  {
    key: 'amber',
    label: '琥珀',
    dot: 'light-dark(#d97706, #fbbf24)',
    bg: 'light-dark(rgba(217,119,6,0.10), rgba(245,158,11,0.18))',
    fg: 'light-dark(#b45309, #fcd34d)',
    border: 'light-dark(rgba(217,119,6,0.25), rgba(251,191,36,0.32))',
    cardBg: 'light-dark(#fffbf2, #231e15)',
    cardBorder: 'light-dark(rgba(217,119,6,0.15), rgba(251,191,36,0.19))',
    cardBorderHover: 'light-dark(rgba(217,119,6,0.30), rgba(251,191,36,0.35))',
    cardActiveBg: 'light-dark(#fef3d9, #31291a)',
    cardActiveBorder: 'light-dark(rgba(217,119,6,0.44), rgba(251,191,36,0.50))',
  },
  {
    key: 'rose',
    label: '玫红',
    dot: 'light-dark(#e11d48, #fb7185)',
    bg: 'light-dark(rgba(225,29,72,0.09), rgba(244,63,94,0.18))',
    fg: 'light-dark(#be123c, #fda4af)',
    border: 'light-dark(rgba(225,29,72,0.22), rgba(251,113,133,0.32))',
    cardBg: 'light-dark(#fff6f8, #24191d)',
    cardBorder: 'light-dark(rgba(225,29,72,0.13), rgba(251,113,133,0.19))',
    cardBorderHover: 'light-dark(rgba(225,29,72,0.28), rgba(251,113,133,0.35))',
    cardActiveBg: 'light-dark(#ffe9ee, #331e26)',
    cardActiveBorder: 'light-dark(rgba(225,29,72,0.42), rgba(251,113,133,0.50))',
  },
  {
    key: 'cyan',
    label: '青',
    dot: 'light-dark(#0891b2, #22d3ee)',
    bg: 'light-dark(rgba(8,145,178,0.09), rgba(6,182,212,0.18))',
    fg: 'light-dark(#0e7490, #67e8f9)',
    border: 'light-dark(rgba(8,145,178,0.22), rgba(34,211,238,0.32))',
    cardBg: 'light-dark(#f2fbfd, #162227)',
    cardBorder: 'light-dark(rgba(8,145,178,0.14), rgba(34,211,238,0.18))',
    cardBorderHover: 'light-dark(rgba(8,145,178,0.28), rgba(34,211,238,0.34))',
    cardActiveBg: 'light-dark(#e3f6fb, #1a2e35)',
    cardActiveBorder: 'light-dark(rgba(8,145,178,0.42), rgba(34,211,238,0.50))',
  },
  {
    key: 'orange',
    label: '橙',
    dot: 'light-dark(#ea580c, #fb923c)',
    bg: 'light-dark(rgba(234,88,12,0.09), rgba(249,115,22,0.18))',
    fg: 'light-dark(#c2410c, #fdba74)',
    border: 'light-dark(rgba(234,88,12,0.22), rgba(251,146,60,0.32))',
    cardBg: 'light-dark(#fff8f3, #241c16)',
    cardBorder: 'light-dark(rgba(234,88,12,0.14), rgba(251,146,60,0.19))',
    cardBorderHover: 'light-dark(rgba(234,88,12,0.28), rgba(251,146,60,0.35))',
    cardActiveBg: 'light-dark(#ffede0, #33251a)',
    cardActiveBorder: 'light-dark(rgba(234,88,12,0.42), rgba(251,146,60,0.50))',
  },
  {
    key: 'slate',
    label: '中性灰',
    dot: 'light-dark(#64748b, #94a3b8)',
    bg: 'light-dark(rgba(100,116,139,0.09), rgba(148,163,184,0.18))',
    fg: 'light-dark(#475569, #cbd5e1)',
    border: 'light-dark(rgba(100,116,139,0.22), rgba(148,163,184,0.32))',
    cardBg: 'light-dark(#ffffff, #1a1a1e)',
    cardBorder: 'light-dark(rgba(20,20,19,0.07), rgba(255,255,255,0.08))',
    cardBorderHover: 'light-dark(rgba(20,20,19,0.16), rgba(255,255,255,0.16))',
    cardActiveBg: 'light-dark(#f1f5f9, #25272d)',
    cardActiveBorder: 'light-dark(rgba(100,116,139,0.42), rgba(148,163,184,0.48))',
  },
];

const ACCOUNT_COLOR_MAP = new Map<AccountColorKey, AccountTone>(
  ACCOUNT_COLOR_OPTIONS.map((t) => [t.key, t]),
);

const DEFAULT_CHROMATIC_TONES = ACCOUNT_COLOR_OPTIONS.slice(0, 7);

/**
 * 为每个邮箱账号分配固定可区分的专属色标（兼容浅色/深色模式）。
 * 若用户已手动配置颜色，优先使用用户配置；否则按账号 ID 哈希分配（自动排除中性灰）。
 */
export function getAccountTone(
  accountId: string,
  accountColors?: Record<string, AccountColorKey>,
): AccountTone {
  const customKey = accountColors?.[accountId];
  if (customKey) {
    const custom = ACCOUNT_COLOR_MAP.get(customKey);
    if (custom) return custom;
  }
  let hash = 0;
  for (let i = 0; i < accountId.length; i += 1) {
    hash = (hash * 31 + accountId.charCodeAt(i)) | 0;
  }
  return DEFAULT_CHROMATIC_TONES[Math.abs(hash) % DEFAULT_CHROMATIC_TONES.length];
}

/**
 * 获取邮箱在界面上的显示名称：优先使用浏览器端自定义名称，其次是服务端 display_name，最后回退到账号 ID。
 */
export function getAccountLabel(
  account: { id: string; display_name?: string } | undefined,
  accountLabels?: Record<string, string>,
  fallbackId = '',
): string {
  const id = account?.id ?? fallbackId;
  const custom = id ? accountLabels?.[id]?.trim() : '';
  if (custom) return custom;
  const serverName = account?.display_name?.trim();
  if (serverName) return serverName;
  return id;
}

const ACCOUNT_SERVERS_STORAGE_KEY = 'pigeon.accountServers.v1';

/**
 * 浏览器本地缓存的非敏感服务器配置（不包含任何密码 / 授权码 / Token），
 * 仅用于在重新打开「邮箱配置」更新授权码时保留自定义主机、端口与加密参数。
 */
export interface AccountServerDraft {
  presetKey?: string;
  protocol: 'imap_smtp' | 'jmap';
  imapHost: string;
  imapPort: number;
  imapTls: boolean;
  smtpHost: string;
  smtpPort: number;
  smtpSecurity: 'implicit_tls' | 'start_tls' | 'plaintext';
  jmapUrl: string;
  syncOnStart: boolean;
  proxy?: string;
}

export function loadAccountServers(): Record<string, AccountServerDraft> {
  try {
    const raw = localStorage.getItem(ACCOUNT_SERVERS_STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== 'object') return {};
    const out: Record<string, AccountServerDraft> = {};
    for (const [k, v] of Object.entries(parsed as Record<string, unknown>)) {
      if (!v || typeof v !== 'object') continue;
      const item = v as Partial<AccountServerDraft>;
      if (item.protocol !== 'imap_smtp' && item.protocol !== 'jmap') continue;
      const sec =
        item.smtpSecurity === 'start_tls' || item.smtpSecurity === 'plaintext'
          ? item.smtpSecurity
          : 'implicit_tls';
      out[k] = {
        presetKey: typeof item.presetKey === 'string' ? item.presetKey : undefined,
        protocol: item.protocol,
        imapHost: typeof item.imapHost === 'string' ? item.imapHost : '',
        imapPort: Number.isFinite(item.imapPort) ? Number(item.imapPort) : 993,
        imapTls: typeof item.imapTls === 'boolean' ? item.imapTls : true,
        smtpHost: typeof item.smtpHost === 'string' ? item.smtpHost : '',
        smtpPort: Number.isFinite(item.smtpPort) ? Number(item.smtpPort) : 465,
        smtpSecurity: sec,
        jmapUrl: typeof item.jmapUrl === 'string' ? item.jmapUrl : '',
        syncOnStart: typeof item.syncOnStart === 'boolean' ? item.syncOnStart : true,
        proxy: typeof item.proxy === 'string' ? item.proxy : undefined,
      };
    }
    return out;
  } catch {
    return {};
  }
}

export function saveAccountServer(accountId: string, draft: AccountServerDraft): void {
  try {
    const current = loadAccountServers();
    current[accountId] = draft;
    localStorage.setItem(ACCOUNT_SERVERS_STORAGE_KEY, JSON.stringify(current));
  } catch {
    // ignore storage errors
  }
}

export function removeAccountServer(accountId: string): void {
  try {
    const current = loadAccountServers();
    if (!(accountId in current)) return;
    delete current[accountId];
    localStorage.setItem(ACCOUNT_SERVERS_STORAGE_KEY, JSON.stringify(current));
  } catch {
    // ignore storage errors
  }
}
