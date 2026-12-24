import type {
  EventEnvelope,
  ResponseEnvelope,
  RpcError,
  ServerProfile,
  UploadedAttachment,
} from './types';

export const MAX_ATTACHMENT_BYTES = 25 * 1024 * 1024;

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

export function normalizeBaseUrl(raw: string): string {
  const cleaned = raw.trim().replace(/^[`'"]+|[`'"]+$/g, '').trim();
  const withoutHash = cleaned.split('#')[0] ?? cleaned;
  const withoutQuery = withoutHash.split('?')[0] ?? withoutHash;
  return withoutQuery
    .replace(/\/+$/, '')
    .replace(/\/ui$/, '')
    .replace(/\/+$/, '');
}

export function normalizeToken(raw: string): string {
  return raw
    .trim()
    .replace(/^[`'"]+|[`'"]+$/g, '')
    .trim()
    .replace(/^Bearer\s+/i, '')
    .trim();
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
export function bootstrapProfileFromHash(): boolean {
  if (typeof window === 'undefined' || !window.location.hash) return false;
  try {
    const rawHash = window.location.hash.replace(/^#/, '');
    const params = new URLSearchParams(rawHash);
    const token = normalizeToken(params.get('token') ?? '');
    if (!token) return false;

    const url = normalizeBaseUrl(params.get('url') || defaultBaseUrl());
    const providedName = params.get('name')?.trim();
    const profiles = loadProfiles();

    let target =
      profiles.find((p) => normalizeBaseUrl(p.url) === url) ??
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
    return true;
  } catch {
    return false;
  }
}

export async function checkHealth(url: string): Promise<{ status: string; pid: number }> {
  const clean = normalizeBaseUrl(url);
  const resp = await fetch(`${clean}/healthz`, { cache: 'no-store' });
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
  const baseUrl = normalizeBaseUrl(profile.url);
  const token = normalizeToken(profile.token);
  const headers: Record<string, string> = {
    'Content-Type': 'application/json',
  };
  if (token) {
    headers.Authorization = `Bearer ${token}`;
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

function parseFilenameFromDisposition(header: string | null): string | null {
  if (!header) return null;
  const starMatch = header.match(/filename\*=UTF-8''([^;]+)/i);
  if (starMatch?.[1]) {
    try {
      return decodeURIComponent(starMatch[1].trim().replace(/^"|"$/g, ''));
    } catch {
      // 忽略异常编码，继续回退 filename=
    }
  }
  const plainMatch = header.match(/filename="([^"]+)"|filename=([^;\s]+)/i);
  return (plainMatch?.[1] || plainMatch?.[2] || null)?.trim() || null;
}

async function parseHttpError(resp: Response, fallbackPrefix: string): Promise<Error> {
  try {
    const env = (await resp.json()) as ResponseEnvelope;
    if (env.result?.status === 'err') {
      return new PigeonApiError(env.result.error);
    }
  } catch {
    // 非 JSON 错误体
  }
  return new Error(`${fallbackPrefix} (HTTP ${resp.status})`);
}

/**
 * 按需懒加载邮件附件（携带 Bearer Token，不在 URL 中暴露密钥）。
 */
export async function downloadAttachmentBlob(
  profile: ServerProfile,
  params: {
    account: string;
    folder: string;
    uid: number;
    partId: string;
    fallbackFilename?: string;
    inline?: boolean;
  },
): Promise<{ blob: Blob; filename: string; contentType: string }> {
  const baseUrl = normalizeBaseUrl(profile.url);
  const token = normalizeToken(profile.token);
  const qs = new URLSearchParams({
    account: params.account,
    folder: params.folder,
    uid: String(params.uid),
    part_id: params.partId,
  });
  if (params.inline) qs.set('inline', '1');

  const headers: Record<string, string> = {};
  if (token) headers.Authorization = `Bearer ${token}`;

  const resp = await fetch(`${baseUrl}/api/attachments?${qs.toString()}`, {
    method: 'GET',
    headers,
  });
  if (!resp.ok) {
    throw await parseHttpError(resp, '附件拉取失败');
  }
  const blob = await resp.blob();
  const filename =
    parseFilenameFromDisposition(resp.headers.get('Content-Disposition')) ||
    params.fallbackFilename ||
    'attachment';
  const contentType =
    resp.headers.get('Content-Type')?.split(';')[0]?.trim() ||
    blob.type ||
    'application/octet-stream';
  return { blob, filename, contentType };
}

/**
 * 流式上传附件到 Daemon 临时存储（发信完成后由 Daemon 自动删除）。
 */
export async function uploadAttachment(
  profile: ServerProfile,
  file: File,
): Promise<UploadedAttachment> {
  if (file.size === 0) {
    throw new Error(`附件「${file.name}」是空文件`);
  }
  if (file.size > MAX_ATTACHMENT_BYTES) {
    throw new Error(`附件「${file.name}」超过 25 MB 上限`);
  }
  const baseUrl = normalizeBaseUrl(profile.url);
  const token = normalizeToken(profile.token);
  const qs = new URLSearchParams({ filename: file.name || 'attachment' });
  const headers: Record<string, string> = {
    'Content-Type': file.type || 'application/octet-stream',
  };
  if (token) headers.Authorization = `Bearer ${token}`;

  const resp = await fetch(`${baseUrl}/api/attachments/upload?${qs.toString()}`, {
    method: 'POST',
    headers,
    body: file,
  });
  if (!resp.ok) {
    throw await parseHttpError(resp, '附件上传失败');
  }
  return (await resp.json()) as UploadedAttachment;
}

/**
 * 主动删除未发送的临时上传附件（释放 Daemon 磁盘空间）。
 */
export async function deleteUploadedAttachment(
  profile: ServerProfile,
  uploadId: string,
): Promise<void> {
  const baseUrl = normalizeBaseUrl(profile.url);
  const token = normalizeToken(profile.token);
  const qs = new URLSearchParams({ upload_id: uploadId });
  const headers: Record<string, string> = {};
  if (token) headers.Authorization = `Bearer ${token}`;

  const resp = await fetch(`${baseUrl}/api/attachments/upload?${qs.toString()}`, {
    method: 'DELETE',
    headers,
  });
  if (!resp.ok) {
    throw await parseHttpError(resp, '删除临时附件失败');
  }
}

export type SseState = 'connecting' | 'open' | 'closed';

export interface SseOptions {
  onEvent: (ev: EventEnvelope) => void;
  onStateChange: (state: SseState) => void;
  onReconnect?: () => void;
}

export interface SseSubscription {
  close: () => void;
  reconnectNow: () => void;
}

async function probeHealthWithTimeout(url: string, timeoutMs = 5000): Promise<boolean> {
  const controller = new AbortController();
  const timer = window.setTimeout(() => controller.abort(), timeoutMs);
  try {
    const resp = await fetch(`${url}/healthz`, {
      signal: controller.signal,
      cache: 'no-store',
    });
    return resp.ok;
  } catch {
    return false;
  } finally {
    window.clearTimeout(timer);
  }
}

/**
 * 具备断线指数退避重连、息屏/切回标签页唤醒重建、以及假死连接心跳探测的 SSE 订阅。
 */
export function subscribeEvents(
  profile: ServerProfile,
  opts: SseOptions,
): SseSubscription {
  const baseUrl = normalizeBaseUrl(profile.url);
  const token = normalizeToken(profile.token);
  const qs = token ? `?token=${encodeURIComponent(token)}` : '';
  const streamUrl = `${baseUrl}/events${qs}`;

  let disposed = false;
  let es: EventSource | null = null;
  let retryTimer: number | null = null;
  let attempt = 0;
  let hasOpenedOnce = false;
  let hiddenAt: number | null = null;
  let currentState: SseState = 'closed';
  let probing = false;

  const setState = (next: SseState) => {
    if (currentState === next) return;
    currentState = next;
    opts.onStateChange(next);
  };

  const clearRetry = () => {
    if (retryTimer !== null) {
      window.clearTimeout(retryTimer);
      retryTimer = null;
    }
  };

  const closeSocket = () => {
    if (es) {
      es.onopen = null;
      es.onmessage = null;
      es.onerror = null;
      es.close();
      es = null;
    }
  };

  const scheduleRetry = () => {
    if (disposed || retryTimer !== null) return;
    if (typeof navigator !== 'undefined' && navigator.onLine === false) {
      setState('closed');
      return;
    }
    attempt += 1;
    // 前 2 次短暂抖动显示 connecting，连续失败才转 closed 提示用户。
    setState(attempt <= 2 ? 'connecting' : 'closed');
    const baseDelay = Math.min(30_000, 1000 * 2 ** (attempt - 1));
    const jitter = Math.floor(Math.random() * 400);
    retryTimer = window.setTimeout(() => {
      retryTimer = null;
      openSocket();
    }, baseDelay + jitter);
  };

  const openSocket = () => {
    if (disposed) return;
    clearRetry();
    closeSocket();
    setState('connecting');

    const socket = new EventSource(streamUrl);
    es = socket;

    socket.onopen = () => {
      if (disposed || es !== socket) return;
      const wasReconnect = hasOpenedOnce;
      hasOpenedOnce = true;
      attempt = 0;
      setState('open');
      if (wasReconnect) {
        opts.onReconnect?.();
      }
    };

    socket.onmessage = (msg) => {
      if (disposed || es !== socket) return;
      try {
        const parsed = JSON.parse(msg.data) as EventEnvelope;
        opts.onEvent(parsed);
      } catch {
        // 忽略异常帧
      }
    };

    socket.onerror = () => {
      if (disposed || es !== socket) return;
      // 显式关闭，统一由本模块控制退避与唤醒重连（避免不同浏览器行为不一致）。
      closeSocket();
      scheduleRetry();
    };
  };

  const reconnectNow = () => {
    if (disposed) return;
    attempt = 0;
    clearRetry();
    openSocket();
  };

  const onOnline = () => {
    if (disposed) return;
    reconnectNow();
  };

  const onOffline = () => {
    if (disposed) return;
    clearRetry();
    closeSocket();
    setState('closed');
  };

  const onPageShow = (ev: PageTransitionEvent) => {
    if (disposed) return;
    if (ev.persisted || currentState !== 'open') {
      reconnectNow();
    }
  };

  const onVisibilityChange = () => {
    if (disposed) return;
    if (document.visibilityState === 'hidden') {
      hiddenAt = Date.now();
      return;
    }
    const awayMs = hiddenAt !== null ? Date.now() - hiddenAt : 0;
    hiddenAt = null;
    if (currentState !== 'open') {
      reconnectNow();
    } else if (awayMs >= 45_000) {
      // 长时间后台/息屏后 TCP 可能被 NAT/Tailscale 半关闭，主动重建连接更稳。
      reconnectNow();
    } else if (awayMs >= 15_000) {
      opts.onReconnect?.();
    }
  };

  // 定期探活，防止半关闭的「假连接」一直显示绿点却收不到事件。
  const watchdogTimer = window.setInterval(() => {
    if (disposed || probing) return;
    if (document.visibilityState !== 'visible') return;
    if (typeof navigator !== 'undefined' && navigator.onLine === false) return;
    if (currentState !== 'open') {
      if (retryTimer === null) openSocket();
      return;
    }
    probing = true;
    void probeHealthWithTimeout(baseUrl, 5000).then((ok) => {
      probing = false;
      if (!ok && !disposed && currentState === 'open') {
        closeSocket();
        scheduleRetry();
      }
    });
  }, 45_000);

  window.addEventListener('online', onOnline);
  window.addEventListener('offline', onOffline);
  window.addEventListener('pageshow', onPageShow);
  document.addEventListener('visibilitychange', onVisibilityChange);

  openSocket();

  return {
    close: () => {
      if (disposed) return;
      disposed = true;
      clearRetry();
      window.clearInterval(watchdogTimer);
      window.removeEventListener('online', onOnline);
      window.removeEventListener('offline', onOffline);
      window.removeEventListener('pageshow', onPageShow);
      document.removeEventListener('visibilitychange', onVisibilityChange);
      closeSocket();
      setState('closed');
    },
    reconnectNow,
  };
}
