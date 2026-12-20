import { useId, useState } from 'react';
import { CheckCircle2, Plus, Server, Trash2, X } from 'lucide-react';
import { checkHealth } from '../api';
import type { ServerProfile } from '../types';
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

export function ConnectionModal({ profiles, activeId, onSelect, onSave, onClose }: Props) {
  const titleId = useId();
  const nameId = useId();
  const urlId = useId();
  const tokenId = useId();

  const [list, setList] = useState<ServerProfile[]>(profiles);
  const [editingId, setEditingId] = useState<string>(activeId);
  const [testMsg, setTestMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [testing, setTesting] = useState(false);

  const current = list.find((p) => p.id === editingId) ?? list[0];

  const updateCurrent = (patch: Partial<ServerProfile>) => {
    setList((prev) => prev.map((p) => (p.id === current.id ? { ...p, ...patch } : p)));
    setTestMsg(null);
  };

  const addNode = () => {
    const id = `node-${Date.now()}`;
    const next: ServerProfile = {
      id,
      name: '新节点',
      url: 'http://127.0.0.1:7878',
      token: '',
    };
    setList((prev) => [...prev, next]);
    setEditingId(id);
    setTestMsg(null);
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
    try {
      const h = await checkHealth(current.url);
      setTestMsg({ ok: true, text: `连通正常 · pid=${h.pid}` });
    } catch (err) {
      setTestMsg({ ok: false, text: `无法连接：${(err as Error).message}` });
    } finally {
      setTesting(false);
    }
  };

  const handleApply = () => {
    onSave(list, current.id);
    onSelect(current.id);
    onClose();
  };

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
                连接节点
              </h2>
              <p className="text-[11px] text-[var(--text-muted)]">管理远端或本机 Pigeon Daemon</p>
            </div>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label="关闭节点管理窗口"
            className="rounded-lg p-1.5 text-[var(--text-muted)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="grid grid-cols-1 md:grid-cols-3">
          <div className="border-b border-[var(--border)] bg-[var(--bg-rail)] p-4 md:border-b-0 md:border-r">
            <div className="mb-2.5 flex items-center justify-between px-1">
              <span className="text-[11px] font-medium text-[var(--text-muted)]">节点列表</span>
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
                      }}
                      className="min-w-0 flex-1 text-left"
                    >
                      <div className="truncate font-medium">{p.name}</div>
                      <div className="truncate text-[11px] text-[var(--text-muted)]">{p.url}</div>
                    </button>
                    {list.length > 1 && (
                      <button
                        type="button"
                        aria-label={`删除节点 ${p.name}`}
                        onClick={() => removeNode(p.id)}
                        className="rounded p-1 text-[var(--text-muted)] transition hover:bg-[var(--danger-soft)] hover:text-[var(--danger)] focus-visible:opacity-100"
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
                节点名称
              </label>
              <input
                id={nameId}
                value={current.name}
                onChange={(e) => updateCurrent({ name: e.target.value })}
                placeholder="例如：家里 Linux / Tailscale"
                className={INPUT_CLS}
              />
            </div>

            <div>
              <label
                htmlFor={urlId}
                className="mb-1.5 block text-xs font-medium text-[var(--text-secondary)]"
              >
                Daemon HTTP 地址
              </label>
              <input
                id={urlId}
                value={current.url}
                onChange={(e) => updateCurrent({ url: e.target.value })}
                placeholder="http://127.0.0.1:7878"
                className={`${INPUT_CLS} font-mono`}
              />
            </div>

            <div>
              <label
                htmlFor={tokenId}
                className="mb-1.5 block text-xs font-medium text-[var(--text-secondary)]"
              >
                Bearer API Token（仅存浏览器 localStorage）
              </label>
              <input
                id={tokenId}
                type="password"
                value={current.token}
                onChange={(e) => updateCurrent({ token: e.target.value })}
                placeholder="执行 pbcopy < ~/.pigeon/api.token 后粘贴"
                className={`${INPUT_CLS} font-mono`}
              />
              <p className="mt-1.5 text-[11px] text-[var(--text-muted)]">
                本机获取命令：
                <code className="rounded bg-[var(--bg-subtle)] px-1.5 py-0.5 text-[var(--text-primary)]">
                  pbcopy &lt; ~/.pigeon/api.token
                </code>
              </p>
            </div>

            {testMsg && (
              <div
                role="status"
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
                {testing ? '检测中...' : '测试连通性'}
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
