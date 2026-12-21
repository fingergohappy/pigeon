export type ThemeMode = 'light' | 'dark' | 'system';

const THEME_STORAGE_KEY = 'pigeon.theme.v1';
const PREFS_STORAGE_KEY = 'pigeon.prefs.v1';

export interface UserPreferences {
  autoLoadImages: boolean;
  trustedSenders: string[];
}

export function loadPrefs(): UserPreferences {
  try {
    const raw = localStorage.getItem(PREFS_STORAGE_KEY);
    if (!raw) return { autoLoadImages: false, trustedSenders: [] };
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
    return {
      autoLoadImages: Boolean(parsed.autoLoadImages),
      trustedSenders: normalized,
    };
  } catch {
    return { autoLoadImages: false, trustedSenders: [] };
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
  dot: string;
  bg: string;
  fg: string;
  border: string;
}

const ACCOUNT_TONES: AccountTone[] = [
  {
    dot: 'light-dark(#2563eb, #60a5fa)',
    bg: 'light-dark(rgba(37,99,235,0.09), rgba(59,130,246,0.18))',
    fg: 'light-dark(#1d4ed8, #93c5fd)',
    border: 'light-dark(rgba(37,99,235,0.22), rgba(96,165,250,0.32))',
  },
  {
    dot: 'light-dark(#059669, #34d399)',
    bg: 'light-dark(rgba(5,150,105,0.09), rgba(16,185,129,0.18))',
    fg: 'light-dark(#047857, #6ee7b7)',
    border: 'light-dark(rgba(5,150,105,0.22), rgba(52,211,153,0.32))',
  },
  {
    dot: 'light-dark(#7c3aed, #a78bfa)',
    bg: 'light-dark(rgba(124,58,237,0.09), rgba(139,92,246,0.2))',
    fg: 'light-dark(#6d28d9, #c4b5fd)',
    border: 'light-dark(rgba(124,58,237,0.22), rgba(167,139,250,0.32))',
  },
  {
    dot: 'light-dark(#d97706, #fbbf24)',
    bg: 'light-dark(rgba(217,119,6,0.10), rgba(245,158,11,0.18))',
    fg: 'light-dark(#b45309, #fcd34d)',
    border: 'light-dark(rgba(217,119,6,0.25), rgba(251,191,36,0.32))',
  },
  {
    dot: 'light-dark(#e11d48, #fb7185)',
    bg: 'light-dark(rgba(225,29,72,0.09), rgba(244,63,94,0.18))',
    fg: 'light-dark(#be123c, #fda4af)',
    border: 'light-dark(rgba(225,29,72,0.22), rgba(251,113,133,0.32))',
  },
  {
    dot: 'light-dark(#0891b2, #22d3ee)',
    bg: 'light-dark(rgba(8,145,178,0.09), rgba(6,182,212,0.18))',
    fg: 'light-dark(#0e7490, #67e8f9)',
    border: 'light-dark(rgba(8,145,178,0.22), rgba(34,211,238,0.32))',
  },
];

/**
 * 为每个邮箱账号分配固定可区分的专属色标（兼容浅色/深色模式）。
 */
export function getAccountTone(accountId: string): AccountTone {
  let hash = 0;
  for (let i = 0; i < accountId.length; i += 1) {
    hash = (hash * 31 + accountId.charCodeAt(i)) | 0;
  }
  return ACCOUNT_TONES[Math.abs(hash) % ACCOUNT_TONES.length];
}
