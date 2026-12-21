import type { EventEnvelope, ResponseEnvelope, RpcError, ServerProfile } from './types';

const PROFILES_KEY = 'pigeon_webui_profiles_v1';
const ACTIVE_KEY = 'pigeon_webui_active_profile_v1';

export class PigeonApiError extends Error {
  readonly code: string;
  readonly retryable: boolean;

  constructor(err: RpcError) {
    super(err.message);
    this.code = err.code;
    this.retryable = err.retryable;
  }
}

export function defaultBaseUrl(): string {
  if (typeof window !== 'undefined' && window.location.protocol.startsWith('http')) {
    return window.location.origin;
  }
  return 'http://127.0.0.1:7878';
}

export function loadProfiles(): ServerProfile[] {
  try {
    const raw = localStorage.getItem(PROFILES_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as ServerProfile[];
      if (Array.isArray(parsed) && parsed.length > 0) return parsed;
    }
  } catch {
    // 忽略损坏的本地缓存
  }
  return [
    {
      id: 'local-default',
      name: '本机 Daemon',
      url: defaultBaseUrl(),
      token: '',
    },
  ];
}

export function saveProfiles(profiles: ServerProfile[]): void {
  localStorage.setItem(PROFILES_KEY, JSON.stringify(profiles));
}

export function loadActiveProfileId(profiles: ServerProfile[]): string {
  const saved = localStorage.getItem(ACTIVE_KEY);
  if (saved && profiles.some((p) => p.id === saved)) return saved;
  return profiles[0]?.id ?? 'local-default';
}

export function saveActiveProfileId(id: string): void {
  localStorage.setItem(ACTIVE_KEY, id);
}

/**
 * 支持通过 `#token=...&url=...&name=...` URL Fragment 一键自动配置节点并立即清除地址栏敏感参数。
 */
export function bootstrapProfileFromHash(): void {
  if (typeof window === 'undefined' || !window.location.hash) return;
  try {
    const rawHash = window.location.hash.replace(/^#/, '');
    const params = new URLSearchParams(rawHash);
    const token = params.get('token')?.trim();
    if (!token) return;

    const url = (params.get('url')?.trim() || defaultBaseUrl()).replace(/\/+$/, '');
    const providedName = params.get('name')?.trim();
    const profiles = loadProfiles();

    const norm = (s: string) => s.trim().replace(/\/+$/, '');
    let target =
      profiles.find((p) => norm(p.url) === url) ??
      profiles.find((p) => p.id === 'local-default' && !p.token.trim());

    if (target) {
      target.token = token;
      target.url = url;
      if (providedName) {
        target.name = providedName;
      } else if (target.name === '本机 Daemon') {
        target.name = 'Mac mini';
      }
    } else {
      target = {
        id: `node-${Date.now()}`,
        name: providedName || 'Mac mini',
        url,
        token,
      };
      profiles.push(target);
    }

    saveProfiles(profiles);
    saveActiveProfileId(target.id);
    window.history.replaceState(null, '', window.location.pathname + window.location.search);
  } catch {
    // 忽略异常 hash
  }
}

export async function checkHealth(url: string): Promise<{ status: string; pid: number }> {
  const clean = url.trim().replace(/\/+$/, '');
  const resp = await fetch(`${clean}/healthz`);
  if (!resp.ok) {
    throw new Error(`HTTP ${resp.status}`);
  }
  return (await resp.json()) as { status: string; pid: number };
}

export async function rpcCall<T>(
  profile: ServerProfile,
  method: string,
  params?: Record<string, unknown>,
): Promise<T> {
  const baseUrl = profile.url.trim().replace(/\/+$/, '');
  const headers: Record<string, string> = {
    'Content-Type': 'application/json',
  };
  if (profile.token.trim()) {
    headers.Authorization = `Bearer ${profile.token.trim()}`;
  }

  const body = params
    ? { id: 1, protocol_version: 1, request: { method, params } }
    : { id: 1, protocol_version: 1, request: { method } };

  const resp = await fetch(`${baseUrl}/rpc`, {
    method: 'POST',
    headers,
    body: JSON.stringify(body),
  });

  const env = (await resp.json()) as ResponseEnvelope<T>;
  if (env.result.status === 'err') {
    throw new PigeonApiError(env.result.error);
  }
  return env.result.data.payload as T;
}

export type SseState = 'connecting' | 'open' | 'closed';

export function subscribeEvents(
  profile: ServerProfile,
  onEvent: (ev: EventEnvelope) => void,
  onStateChange: (state: SseState) => void,
): () => void {
  const baseUrl = profile.url.trim().replace(/\/+$/, '');
  const token = profile.token.trim();
  const qs = token ? `?token=${encodeURIComponent(token)}` : '';
  const es = new EventSource(`${baseUrl}/events${qs}`);
  onStateChange('connecting');

  es.onopen = () => onStateChange('open');
  es.onmessage = (msg) => {
    try {
      const parsed = JSON.parse(msg.data) as EventEnvelope;
      onEvent(parsed);
    } catch {
      // 忽略异常帧
    }
  };
  es.onerror = () => onStateChange('closed');

  return () => {
    es.close();
    onStateChange('closed');
  };
}
