import { RefreshCw, Send } from 'lucide-react';
import { formatDateFull, type OutboxItem, type OutboxStatus } from '../types';

interface Props {
  items: OutboxItem[];
  pendingOnly: boolean;
  loading: boolean;
  onTogglePending: (val: boolean) => void;
  onRefresh: () => void;
}

function statusBadge(status: OutboxStatus): { label: string; style: React.CSSProperties } {
  switch (status.status) {
    case 'queued':
      return {
        label: '排队中',
        style: {
          backgroundColor: 'var(--draft-soft)',
          color: 'var(--draft-text)',
          borderColor: 'var(--draft-border)',
        },
      };
    case 'sending':
      return {
        label: '发送中',
        style: {
          backgroundColor: 'var(--accent-soft)',
          color: 'var(--accent-text)',
          borderColor: 'color-mix(in oklab, var(--accent) 30%, transparent)',
        },
      };
    case 'sent':
      return {
        label: '已发待归档',
        style: {
          backgroundColor: 'light-dark(#eef2ff, rgba(99, 102, 241, 0.16))',
          color: 'light-dark(#4338ca, #a5b4fc)',
          borderColor: 'light-dark(#c7d2fe, rgba(129, 140, 248, 0.35))',
        },
      };
    case 'archived_in_sent':
      return {
        label: '已完成',
        style: {
          backgroundColor: 'var(--success-soft)',
          color: 'var(--success)',
          borderColor: 'var(--success-border)',
        },
      };
    case 'failed':
      return {
        label: status.retryable ? '失败待重试' : '失败',
        style: {
          backgroundColor: 'var(--danger-soft)',
          color: 'var(--danger)',
          borderColor: 'var(--danger-border)',
        },
      };
  }
}

export function OutboxView({ items, pendingOnly, loading, onTogglePending, onRefresh }: Props) {
  return (
    <div className="flex h-full flex-col bg-[var(--bg-canvas)]">
      <div className="flex h-16 shrink-0 items-center justify-between border-b border-[var(--border)] px-6">
        <div className="flex items-center gap-2.5">
          <div className="flex h-8 w-8 items-center justify-center rounded-lg bg-[var(--accent-soft)] text-[var(--accent-text)]">
            <Send className="h-4 w-4" />
          </div>
          <div>
            <h2 className="text-sm font-semibold text-[var(--text-primary)]">发件队列</h2>
            <p className="text-[11px] text-[var(--text-muted)]">双阶段幂等发信与归档状态</p>
          </div>
        </div>
        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => onTogglePending(!pendingOnly)}
            className={`rounded-lg border px-3 py-1.5 text-xs font-medium transition ${
              pendingOnly
                ? 'border-[var(--accent)]/30 bg-[var(--accent-soft)] text-[var(--accent-text)]'
                : 'border-[var(--border)] bg-[var(--bg-canvas)] text-[var(--text-secondary)] hover:bg-[var(--bg-subtle)] hover:text-[var(--text-primary)]'
            }`}
          >
            {pendingOnly ? '仅待处理' : '全部记录'}
          </button>
          <button
            type="button"
            onClick={onRefresh}
            className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border)] bg-[var(--bg-canvas)] px-3 py-1.5 text-xs font-medium text-[var(--text-primary)] transition hover:bg-[var(--bg-subtle)]"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} />
            刷新
          </button>
        </div>
      </div>

      <div className="flex-1 overflow-y-auto p-6">
        {items.length === 0 ? (
          <div className="flex h-64 flex-col items-center justify-center gap-2 rounded-2xl border border-dashed border-[var(--border-strong)] bg-[var(--bg-subtle)]/40 text-center">
            <Send className="h-6 w-6 text-[var(--text-muted)]" />
            <p className="text-sm font-medium text-[var(--text-primary)]">发件队列为空</p>
            <p className="text-xs text-[var(--text-muted)]">
              {pendingOnly ? '当前没有待处理的发信任务' : '发出的邮件会在这里追踪发送与归档进度'}
            </p>
          </div>
        ) : (
          <div className="overflow-hidden rounded-xl border border-[var(--border)] bg-[var(--bg-canvas)]">
            <table className="w-full text-left text-xs">
              <thead className="border-b border-[var(--border)] bg-[var(--bg-subtle)] text-[var(--text-secondary)]">
                <tr>
                  <th className="px-4 py-2.5 font-medium">#</th>
                  <th className="px-4 py-2.5 font-medium">状态</th>
                  <th className="px-4 py-2.5 font-medium">主题</th>
                  <th className="px-4 py-2.5 font-medium">收件人</th>
                  <th className="px-4 py-2.5 font-medium">重试</th>
                  <th className="px-4 py-2.5 font-medium">更新时间</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-[var(--border)]">
                {items.map((item) => {
                  const badge = statusBadge(item.status);
                  return (
                    <tr key={item.id} className="transition hover:bg-[var(--bg-subtle)]/60">
                      <td className="tabular-nums px-4 py-3 font-mono text-[var(--text-muted)]">
                        {item.id}
                      </td>
                      <td className="px-4 py-3">
                        <span
                          className="inline-flex rounded-full border px-2.5 py-0.5 text-[11px] font-medium"
                          style={badge.style}
                        >
                          {badge.label}
                        </span>
                      </td>
                      <td className="px-4 py-3 text-[var(--text-primary)]">
                        <div className="font-medium">{item.subject}</div>
                        <div className="font-mono text-[10px] text-[var(--text-muted)]">
                          {item.idempotency_key}
                        </div>
                      </td>
                      <td className="px-4 py-3 text-[var(--text-secondary)]">
                        {item.to.map((a) => a.address).join(', ')}
                      </td>
                      <td className="tabular-nums px-4 py-3 font-mono text-[var(--text-secondary)]">
                        {item.attempts}
                      </td>
                      <td className="tabular-nums px-4 py-3 text-[var(--text-secondary)]">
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
