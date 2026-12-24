import { useId, useState } from 'react';
import { Check, CheckCircle2, Eye, EyeOff, Link2, Plus, Server, Trash2, X } from 'lucide-react';
import { checkHealth, normalizeBaseUrl, normalizeToken, PigeonApiError, rpcCall } from '../api';
import type { DaemonStatus, ServerProfile } from '../types';
import { ModalDialog } from './ModalDialog';

interface Props {
  profiles: ServerProfile[];
  activeId: string;
  onSelect: (id: string) => void;
  onSave: (profiles: ServerProfile[], activeId: string) => void;
  onClose: () => void;
}

const INPUT_CLS =
  'w-full rounded-lg border border-[var(--border)] bg-[var(--bg-canvas)] px-3 py-2 text-xs text-[var(--text-primary)] outline-none transition placeholder:text-[var(--text-muted)] focus:border-[var(--accent)] focus:ring-2 focus:ring-[var(--accent)]/15';

function parseMagicLink(raw: string): Partial<ServerProfile> | null {
  const trimmed = raw.trim();
  const hashIdx = trimmed.indexOf('#');
  if (hashIdx < 0) return null;
  try {
    const params = new URLSearchParams(trimmed.slice(hashIdx + 1));
    const token = params.get('token')?.trim();
    if (!token) return null;
    const patch: Partial<ServerProfile> = { token };
    const beforeHash = trimmed.slice(0, hashIdx);
    const uiIdx = beforeHash.indexOf('/ui');
    if (beforeHash.startsWith('http')) {
      const origin = (uiIdx >= 0 ? beforeHash.slice(0, uiIdx) : beforeHash).replace(/\/+$/, '');
      if (origin) patch.url = origin;
    }
    const urlOverride = params.get('url')?.trim();
    if (urlOverride) patch.url = urlOverride.replace(/\/+$/, '');
    const name = params.get('name')?.trim();
    if (name) patch.name = name;
    return patch;
  } catch {
    return null;
  }
}

export function ConnectionModal({ profiles, activeId, onSelect, onSave, onClose }: Props) {
  const titleId = useId();
  const nameId = useId();
  const urlId = useId();
  const tokenId = useId();

  const [list, setList] = useState<ServerProfile[]>(profiles);
  const [editingId, setEditingId] = useState<string>(activeId);
  const [showToken, setShowToken] = useState(false);
  const [copiedLink, setCopiedLink] = useState(false);
  const [testMsg, setTestMsg] = useState<{ ok: boolean; text: string; detail?: string } | null>(
    null,
  );
  const [testing, setTesting] = useState(false);

  const current = list.find((p) => p.id === editingId) ?? list[0];

  const updateCurrent = (patch: Partial<ServerProfile>) => {
    setList((prev) => prev.map((p) => (p.id === current.id ? { ...p, ...patch } : p)));
    setTestMsg(null);
    setCopiedLink(false);
  };

  const handleMagicInput = (val: string, field: 'url' | 'token') => {
    const parsed = parseMagicLink(val);
    if (parsed) {
      updateCurrent(parsed);
      setTestMsg({ ok: true, text: '已自动识别服务地址与访问密钥' });
      return;
    }
    updateCurrent(field === 'url' ? { url: val } : { token: val });
  };

  const addNode = () => {
    const id = `node-${Date.now()}`;
    const next: ServerProfile = {
      id,
      name: '新设备',
      url: 'http://127.0.0.1:7878',
      token: '',
    };
    setList((prev) => [...prev, next]);
    setEditingId(id);
    setTestMsg(null);
    setCopiedLink(false);
  };

  const removeNode = (id: string) => {
    if (list.length <= 1) return;
    const next = list.filter((p) => p.id !== id);
    setList(next);
    if (editingId === id) setEditingId(next[0].id);
  };

  const handleTest = async () => {
    if (!current) return;
    setTesting(true);
    setTestMsg(null);
    const cleanUrl = normalizeBaseUrl(current.url);
    const cleanToken = normalizeToken(current.token);
    try {
      const h = await checkHealth(cleanUrl);
      await rpcCall<DaemonStatus>(
        { ...current, url: cleanUrl, token: cleanToken },
        'status',
      );
      setTestMsg({
        ok: true,
        text: '连接与密钥校验成功，服务运行正常',
        detail: `PID ${h.pid}`,
      });
    } catch (err) {
      if (err instanceof PigeonApiError && err.code === 'UNAUTHORIZED') {
        setTestMsg({
          ok: false,
          text: '服务在线，但访问密钥校验失败（401），请检查是否复制完整或多了引号/空格',
        });
      } else {
        setTestMsg({ ok: false, text: `无法连接：${(err as Error).message}` });
      }
    } finally {
      setTesting(false);
    }
  };

  const handleCopyMagicLink = async () => {
    if (!current.url.trim() || !current.token.trim()) return;
    const cleanUrl = normalizeBaseUrl(current.url);
    const cleanToken = normalizeToken(current.token);
    const link = `${cleanUrl}/ui/#token=${encodeURIComponent(cleanToken)}&name=${encodeURIComponent(current.name.trim() || 'Pigeon')}`;
    try {
      await navigator.clipboard.writeText(link);
      setCopiedLink(true);
      window.setTimeout(() => setCopiedLink(false), 2200);
    } catch {
      setTestMsg({ ok: false, text: '浏览器不允许自动复制，请手动授权剪贴板权限' });
    }
  };

  const handleApply = () => {
    const clean = list.map((p) => ({
      ...p,
      url: normalizeBaseUrl(p.url),
      token: normalizeToken(p.token),
    }));
    onSave(clean, current.id);
    onSelect(current.id);
    onClose();
  };

  const canCopyLink = Boolean(current.url.trim() && current.token.trim());

  return (
    <ModalDialog open onClose={onClose} labelledBy={titleId} maxWidthClass="max-w-2xl">
      <div className="flex flex-col">
        <div className="flex items-center justify-between border-b border-[var(--border)] px-6 py-4">
          <div className="flex items-center gap-3">
            <div className="flex h-8 w-8 items-center justify-center rounded-lg bg-[var(--accent-soft)] text-[var(--accent-text)]">
              <Server className="h-4 w-4" />
            </div>
            <div>
              <h2 id={titleId} className="text-sm font-semibold text-[var(--text-primary)]">
                服务连接
              </h2>
              <p className="text-[11px] text-[var(--text-muted)]">连接你的 Pigeon 邮件服务</p>
            </div>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label="关闭窗口"
            className="rounded-lg p-1.5 text-[var(--text-muted)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="grid grid-cols-1 md:grid-cols-3">
          <div className="border-b border-[var(--border)] bg-[var(--bg-rail)] p-4 md:border-b-0 md:border-r">
            <div className="mb-2.5 flex items-center justify-between px-1">
              <span className="text-[11px] font-medium text-[var(--text-muted)]">已保存服务</span>
              <button
                type="button"
                onClick={addNode}
                className="inline-flex items-center gap-1 rounded-md border border-[var(--border)] bg-[var(--bg-canvas)] px-2 py-1 text-[11px] font-medium text-[var(--text-primary)] transition hover:bg-[var(--bg-hover)]"
              >
                <Plus className="h-3 w-3" /> 添加
              </button>
            </div>
            <div className="space-y-1">
              {list.map((p) => {
                const selected = p.id === current.id;
                return (
                  <div
                    key={p.id}
                    className={`flex items-center justify-between gap-1 rounded-lg px-2.5 py-2 text-xs transition ${
                      selected
                        ? 'bg-[var(--bg-active)] text-[var(--accent-text)] ring-1 ring-[var(--accent)]/25'
                        : 'text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
                    }`}
                  >
                    <button
                      type="button"
                      onClick={() => {
                        setEditingId(p.id);
                        setTestMsg(null);
                        setCopiedLink(false);
                      }}
                      className="min-w-0 flex-1 text-left"
                    >
                      <div className="truncate font-medium">{p.name}</div>
                      <div className="truncate text-[11px] text-[var(--text-muted)]">{p.url}</div>
                    </button>
                    {list.length > 1 && (
                      <button
                        type="button"
                        aria-label={`删除 ${p.name}`}
                        onClick={() => removeNode(p.id)}
                        className="rounded p-1 text-[var(--text-muted)] transition hover:bg-[var(--danger-soft)] hover:text-[var(--danger)]"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                      </button>
                    )}
                  </div>
                );
              })}
            </div>
          </div>

          <div className="space-y-4 p-6 md:col-span-2">
            <div>
              <label
                htmlFor={nameId}
                className="mb-1.5 block text-xs font-medium text-[var(--text-secondary)]"
              >
                名称
              </label>
              <input
                id={nameId}
                value={current.name}
                onChange={(e) => updateCurrent({ name: e.target.value })}
                placeholder="例如：树莓派 / 家里主机"
                className={INPUT_CLS}
              />
            </div>

            <div>
              <label
                htmlFor={urlId}
                className="mb-1.5 block text-xs font-medium text-[var(--text-secondary)]"
              >
                服务地址
              </label>
              <input
                id={urlId}
                value={current.url}
                onChange={(e) => handleMagicInput(e.target.value, 'url')}
                placeholder="http://127.0.0.1:7878"
                className={`${INPUT_CLS} font-mono`}
              />
            </div>

            <div>
              <label
                htmlFor={tokenId}
                className="mb-1.5 block text-xs font-medium text-[var(--text-secondary)]"
              >
                访问密钥
              </label>
              <div className="relative">
                <input
                  id={tokenId}
                  type={showToken ? 'text' : 'password'}
                  value={current.token}
                  onChange={(e) => handleMagicInput(e.target.value, 'token')}
                  placeholder="输入访问密钥，或直接粘贴一键登录链接"
                  className={`${INPUT_CLS} pr-9 font-mono`}
                />
                <button
                  type="button"
                  onClick={() => setShowToken((v) => !v)}
                  aria-label={showToken ? '隐藏密钥' : '显示密钥'}
                  className="absolute right-2 top-1/2 -translate-y-1/2 rounded p-1 text-[var(--text-muted)] transition hover:text-[var(--text-primary)]"
                >
                  {showToken ? <EyeOff className="h-3.5 w-3.5" /> : <Eye className="h-3.5 w-3.5" />}
                </button>
              </div>
              <p className="mt-1.5 text-[11px] leading-relaxed text-[var(--text-muted)]">
                密钥仅保存在当前浏览器中。支持直接粘贴带{' '}
                <code className="rounded bg-[var(--bg-subtle)] px-1 py-0.5 font-mono text-[var(--text-secondary)]">
                  #token=...
                </code>{' '}
                的登录链接，系统会自动识别地址和密钥。
              </p>
            </div>

            {canCopyLink && (
              <button
                type="button"
                onClick={() => void handleCopyMagicLink()}
                className="inline-flex w-full items-center justify-center gap-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)]/75 px-3 py-2 text-xs font-medium text-[var(--text-primary)] transition hover:bg-[var(--bg-hover)]"
              >
                {copiedLink ? (
                  <>
                    <Check className="h-3.5 w-3.5 text-emerald-500" />
                    <span>已复制跨设备一键登录链接</span>
                  </>
                ) : (
                  <>
                    <Link2 className="h-3.5 w-3.5 text-[var(--text-secondary)]" />
                    <span>复制跨设备一键登录链接（手机 / 新浏览器免填密钥）</span>
                  </>
                )}
              </button>
            )}

            {testMsg && (
              <div
                role="status"
                title={testMsg.detail}
                className={`flex items-center gap-2 rounded-lg border px-3 py-2 text-xs ${
                  testMsg.ok
                    ? 'border-[var(--success-border)] bg-[var(--success-soft)] text-[var(--success)]'
                    : 'border-[var(--danger-border)] bg-[var(--danger-soft)] text-[var(--danger)]'
                }`}
              >
                {testMsg.ok && <CheckCircle2 className="h-3.5 w-3.5 shrink-0" />}
                <span>{testMsg.text}</span>
              </div>
            )}

            <div className="flex items-center justify-between border-t border-[var(--border)] pt-4">
              <button
                type="button"
                onClick={handleTest}
                disabled={testing}
                className="rounded-lg border border-[var(--border)] bg-[var(--bg-canvas)] px-3.5 py-2 text-xs font-medium text-[var(--text-primary)] transition hover:bg-[var(--bg-subtle)] disabled:opacity-50"
              >
                {testing ? '检测中...' : '测试连接'}
              </button>
              <div className="flex gap-2">
                <button
                  type="button"
                  onClick={onClose}
                  className="rounded-lg px-3.5 py-2 text-xs font-medium text-[var(--text-secondary)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                >
                  取消
                </button>
                <button
                  type="button"
                  onClick={handleApply}
                  className="rounded-lg bg-[var(--accent)] px-4 py-2 text-xs font-medium text-white shadow-xs transition hover:bg-[var(--accent-hover)]"
                >
                  保存并连接
                </button>
              </div>
            </div>
          </div>
        </div>
      </div>
    </ModalDialog>
  );
}
