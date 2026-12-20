import { RefreshCw, Send } from 'lucide-react';
import { formatDateFull, type OutboxItem, type OutboxStatus } from '../types';

interface Props {
  items: OutboxItem[];
  pendingOnly: boolean;
  loading: boolean;
  onTogglePending: (val: boolean) => void;
  onRefresh: () => void;
}

function statusBadge(status: OutboxStatus): { label: string; cls: string } {
  switch (status.status) {
    case 'queued':
      return { label: '排队中', cls: 'bg-amber-500/15 text-amber-300 ring-amber-500/30' };
    case 'sending':
      return { label: '发送中', cls: 'bg-sky-500/15 text-sky-300 ring-sky-500/30' };
    case 'sent':
      return { label: '已发待归档', cls: 'bg-indigo-500/15 text-indigo-300 ring-indigo-500/30' };
    case 'archived_in_sent':
      return { label: '已完成', cls: 'bg-emerald-500/15 text-emerald-300 ring-emerald-500/30' };
    case 'failed':
      return {
        label: status.retryable ? '失败待重试' : '失败',
        cls: 'bg-rose-500/15 text-rose-300 ring-rose-500/30',
      };
  }
}

export function OutboxView({ items, pendingOnly, loading, onTogglePending, onRefresh }: Props) {
  return (
    <div className="flex h-full flex-col">
      <div className="flex items-center justify-between border-b border-slate-800 px-6 py-4">
        <div className="flex items-center gap-2">
          <Send className="h-4 w-4 text-sky-400" />
          <h2 className="text-sm font-semibold text-slate-100">Outbox 幂等发信队列</h2>
        </div>
        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => onTogglePending(!pendingOnly)}
            className={`rounded-lg px-3 py-1.5 text-xs font-medium ring-1 transition ${
              pendingOnly
                ? 'bg-sky-500/15 text-sky-300 ring-sky-500/40'
                : 'bg-slate-800 text-slate-300 ring-slate-700 hover:bg-slate-700'
            }`}
          >
            {pendingOnly ? '仅待处理' : '全部记录'}
          </button>
          <button
            type="button"
            onClick={onRefresh}
            className="flex items-center gap-1 rounded-lg border border-slate-700 px-2.5 py-1.5 text-xs text-slate-300 hover:bg-slate-800"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} />
            刷新
          </button>
        </div>
      </div>

      <div className="flex-1 overflow-y-auto p-6">
        {items.length === 0 ? (
          <div className="flex h-64 flex-col items-center justify-center rounded-xl border border-dashed border-slate-800 text-sm text-slate-500">
            当前没有 Outbox 发信记录
          </div>
        ) : (
          <div className="overflow-hidden rounded-xl border border-slate-800">
            <table className="w-full text-left text-xs">
              <thead className="bg-slate-900/90 text-slate-400">
                <tr>
                  <th className="px-4 py-2.5 font-medium">#</th>
                  <th className="px-4 py-2.5 font-medium">状态</th>
                  <th className="px-4 py-2.5 font-medium">主题</th>
                  <th className="px-4 py-2.5 font-medium">收件人</th>
                  <th className="px-4 py-2.5 font-medium">尝试</th>
                  <th className="px-4 py-2.5 font-medium">更新时间</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-slate-800/80 bg-slate-950/50">
                {items.map((item) => {
                  const badge = statusBadge(item.status);
                  return (
                    <tr key={item.id} className="hover:bg-slate-900/60">
                      <td className="px-4 py-3 font-mono text-slate-400">{item.id}</td>
                      <td className="px-4 py-3">
                        <span
                          className={`inline-flex rounded-full px-2 py-0.5 text-[11px] font-medium ring-1 ${badge.cls}`}
                        >
                          {badge.label}
                        </span>
                      </td>
                      <td className="px-4 py-3 text-slate-200">
                        <div className="font-medium">{item.subject}</div>
                        <div className="font-mono text-[10px] text-slate-500">
                          {item.idempotency_key}
                        </div>
                      </td>
                      <td className="px-4 py-3 text-slate-300">
                        {item.to.map((a) => a.address).join(', ')}
                      </td>
                      <td className="px-4 py-3 font-mono text-slate-400">{item.attempts}</td>
                      <td className="px-4 py-3 text-slate-400">
                        {formatDateFull(item.updated_at)}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </div>
    </div>
  );
}
