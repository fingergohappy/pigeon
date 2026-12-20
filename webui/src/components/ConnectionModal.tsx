import { useState } from 'react';
import { CheckCircle2, Plus, Server, Trash2, X } from 'lucide-react';
import { checkHealth } from '../api';
import type { ServerProfile } from '../types';

interface Props {
  profiles: ServerProfile[];
  activeId: string;
  onSelect: (id: string) => void;
  onSave: (profiles: ServerProfile[], activeId: string) => void;
  onClose: () => void;
}

export function ConnectionModal({ profiles, activeId, onSelect, onSave, onClose }: Props) {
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
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-4 backdrop-blur-sm">
      <div className="w-full max-w-2xl overflow-hidden rounded-2xl border border-slate-800 bg-slate-900 shadow-2xl">
        <div className="flex items-center justify-between border-b border-slate-800 px-5 py-3.5">
          <div className="flex items-center gap-2 font-medium text-slate-100">
            <Server className="h-4 w-4 text-sky-400" />
            <span>连接节点管理（Mihomo 式外置 UI）</span>
          </div>
          <button
            type="button"
            onClick={onClose}
            className="rounded-lg p-1 text-slate-400 hover:bg-slate-800 hover:text-slate-100"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="grid grid-cols-1 md:grid-cols-3">
          <div className="border-b border-slate-800 bg-slate-950/40 p-3 md:border-r md:border-b-0">
            <div className="mb-2 flex items-center justify-between px-1">
              <span className="text-xs font-medium uppercase tracking-wider text-slate-400">
                节点列表
              </span>
              <button
                type="button"
                onClick={addNode}
                className="flex items-center gap-1 rounded-md bg-slate-800 px-2 py-1 text-xs text-slate-200 hover:bg-slate-700"
              >
                <Plus className="h-3 w-3" /> 添加
              </button>
            </div>
            <div className="space-y-1">
              {list.map((p) => (
                <div
                  key={p.id}
                  onClick={() => {
                    setEditingId(p.id);
                    setTestMsg(null);
                  }}
                  className={`group flex cursor-pointer items-center justify-between rounded-lg px-2.5 py-2 text-sm transition ${
                    p.id === current.id
                      ? 'bg-sky-500/15 text-sky-300 ring-1 ring-sky-500/40'
                      : 'text-slate-300 hover:bg-slate-800/70'
                  }`}
                >
                  <div className="min-w-0">
                    <div className="truncate font-medium">{p.name}</div>
                    <div className="truncate text-xs text-slate-500">{p.url}</div>
                  </div>
                  {list.length > 1 && (
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        removeNode(p.id);
                      }}
                      className="hidden rounded p-1 text-slate-500 hover:bg-slate-800 hover:text-rose-400 group-hover:block"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </button>
                  )}
                </div>
              ))}
            </div>
          </div>

          <div className="space-y-4 p-5 md:col-span-2">
            <div>
              <label className="mb-1.5 block text-xs font-medium text-slate-400">节点名称</label>
              <input
                value={current.name}
                onChange={(e) => updateCurrent({ name: e.target.value })}
                placeholder="例如：家里 Linux / Tailscale"
                className="w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-2 text-sm text-slate-100 outline-none focus:border-sky-500"
              />
            </div>

            <div>
              <label className="mb-1.5 block text-xs font-medium text-slate-400">
                Daemon HTTP 地址
              </label>
              <input
                value={current.url}
                onChange={(e) => updateCurrent({ url: e.target.value })}
                placeholder="http://127.0.0.1:7878"
                className="w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-2 font-mono text-sm text-slate-100 outline-none focus:border-sky-500"
              />
            </div>

            <div>
              <label className="mb-1.5 block text-xs font-medium text-slate-400">
                Bearer API Token（仅存浏览器 localStorage）
              </label>
              <input
                type="password"
                value={current.token}
                onChange={(e) => updateCurrent({ token: e.target.value })}
                placeholder="执行 pbcopy < ~/.pigeon/api.token 后粘贴"
                className="w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-2 font-mono text-sm text-slate-100 outline-none focus:border-sky-500"
              />
              <p className="mt-1.5 text-xs text-slate-500">
                本机获取命令：<code className="text-slate-300">pbcopy &lt; ~/.pigeon/api.token</code>
              </p>
            </div>

            {testMsg && (
              <div
                className={`flex items-center gap-2 rounded-lg px-3 py-2 text-xs ${
                  testMsg.ok
                    ? 'bg-emerald-500/10 text-emerald-300 ring-1 ring-emerald-500/30'
                    : 'bg-rose-500/10 text-rose-300 ring-1 ring-rose-500/30'
                }`}
              >
                {testMsg.ok && <CheckCircle2 className="h-3.5 w-3.5" />}
                <span>{testMsg.text}</span>
              </div>
            )}

            <div className="flex items-center justify-between pt-2">
              <button
                type="button"
                onClick={handleTest}
                disabled={testing}
                className="rounded-lg border border-slate-700 px-3.5 py-2 text-xs font-medium text-slate-200 hover:bg-slate-800 disabled:opacity-50"
              >
                {testing ? '检测中...' : '测试连通性'}
              </button>
              <div className="flex gap-2">
                <button
                  type="button"
                  onClick={onClose}
                  className="rounded-lg px-3.5 py-2 text-xs font-medium text-slate-400 hover:bg-slate-800 hover:text-slate-100"
                >
                  取消
                </button>
                <button
                  type="button"
                  onClick={handleApply}
                  className="rounded-lg bg-sky-500 px-4 py-2 text-xs font-semibold text-slate-950 hover:bg-sky-400"
                >
                  保存并连接
                </button>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
