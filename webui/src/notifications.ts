export type NotificationSupport = 'supported' | 'insecure_context' | 'unsupported';

/**
 * 检查当前浏览器与访问协议是否支持系统桌面通知（HTTP 非安全上下文会被浏览器拦截）。
 */
export function getNotificationSupport(): NotificationSupport {
  if (typeof window === 'undefined' || !('Notification' in window)) {
    return 'unsupported';
  }
  if (!window.isSecureContext) {
    return 'insecure_context';
  }
  return 'supported';
}

export function getNotificationPermission(): NotificationPermission | 'unsupported' {
  if (getNotificationSupport() !== 'supported') return 'unsupported';
  return Notification.permission;
}

export async function requestNotificationPermission(): Promise<
  NotificationPermission | 'unsupported'
> {
  if (getNotificationSupport() !== 'supported') return 'unsupported';
  try {
    return await Notification.requestPermission();
  } catch {
    return Notification.permission;
  }
}

let sharedAudioCtx: AudioContext | null = null;

function getAudioContext(): AudioContext | null {
  if (typeof window === 'undefined') return null;
  if (sharedAudioCtx) return sharedAudioCtx;
  const Ctor =
    window.AudioContext ||
    (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
  if (!Ctor) return null;
  try {
    sharedAudioCtx = new Ctor();
    return sharedAudioCtx;
  } catch {
    return null;
  }
}

/**
 * 播放轻柔清脆的双音提示音（无需加载音频文件，HTTP/HTTPS 均可工作）。
 */
export function playNotificationChime(): void {
  const ctx = getAudioContext();
  if (!ctx) return;
  try {
    if (ctx.state === 'suspended') {
      void ctx.resume().catch(() => {});
    }
    const now = ctx.currentTime;
    const notes: Array<{ freq: number; start: number; dur: number }> = [
      { freq: 880, start: now, dur: 0.14 },
      { freq: 1174.66, start: now + 0.095, dur: 0.18 },
    ];
    for (const n of notes) {
      const osc = ctx.createOscillator();
      const gain = ctx.createGain();
      osc.type = 'sine';
      osc.frequency.setValueAtTime(n.freq, n.start);
      gain.gain.setValueAtTime(0.0001, n.start);
      gain.gain.exponentialRampToValueAtTime(0.07, n.start + 0.015);
      gain.gain.exponentialRampToValueAtTime(0.0001, n.start + n.dur);
      osc.connect(gain);
      gain.connect(ctx.destination);
      osc.start(n.start);
      osc.stop(n.start + n.dur + 0.02);
    }
  } catch {
    // 浏览器未授权自动播放时静默忽略
  }
}

export function showDesktopNotification(opts: {
  title: string;
  body: string;
  tag?: string;
  onClick?: () => void;
}): boolean {
  if (getNotificationSupport() !== 'supported' || Notification.permission !== 'granted') {
    return false;
  }
  try {
    const n = new Notification(opts.title, {
      body: opts.body,
      icon: './apple-touch-icon.png',
      tag: opts.tag,
    });
    n.onclick = () => {
      window.focus();
      opts.onClick?.();
      n.close();
    };
    return true;
  } catch {
    return false;
  }
}

const BADGE_FAVICON_SVG = `<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 64 64" fill="none"><defs><linearGradient id="pigeon-bg" x1="8" y1="6" x2="56" y2="58" gradientUnits="userSpaceOnUse"><stop offset="0%" stop-color="#3b82f6"/><stop offset="55%" stop-color="#2563eb"/><stop offset="100%" stop-color="#1d4ed8"/></linearGradient></defs><rect width="64" height="64" rx="15" fill="url(#pigeon-bg)"/><g transform="translate(1 0.5)"><path d="M50 14L12 28.5L26.8 34.8L50 14Z" fill="#fff"/><path d="M50 14L26.8 34.8L27.6 46L34.4 40.4L50 14Z" fill="#93c5fd"/><path d="M27.6 46L34.4 40.4L30.2 37.4L27.6 46Z" fill="#bfdbfe"/><path d="M50 14L30.2 37.4L37.5 50.5L50 14Z" fill="#eff6ff"/></g><circle cx="51" cy="13" r="10.5" fill="#ef4444" stroke="#ffffff" stroke-width="3.5"/></svg>`;
const BADGE_FAVICON_DATA_URL = `data:image/svg+xml,${encodeURIComponent(BADGE_FAVICON_SVG)}`;

let currentFaviconAlert = false;

/**
 * 后台收到新邮件时在浏览器标签页 favicon 右上角显示红点，切回时恢复原图标。
 */
export function setFaviconBadge(hasAlert: boolean): void {
  if (typeof document === 'undefined' || currentFaviconAlert === hasAlert) return;
  currentFaviconAlert = hasAlert;
  const link = document.querySelector<HTMLLinkElement>('link[rel="icon"][type="image/svg+xml"]');
  if (link) {
    link.href = hasAlert ? BADGE_FAVICON_DATA_URL : './favicon.svg';
  }
}
