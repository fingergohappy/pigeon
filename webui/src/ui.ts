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
