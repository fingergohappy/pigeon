import { useId, useState } from 'react';
import { FileEdit, Send, X } from 'lucide-react';
import type { AccountSummary, MessageDetail } from '../types';
import { ModalDialog } from './ModalDialog';

interface Props {
  accounts: AccountSummary[];
  defaultAccountId: string;
  replyTo?: MessageDetail | null;
  forwardOf?: MessageDetail | null;
  editDraft?: MessageDetail | null;
  onSaveDraft: (accountId: string, payload: DraftPayload) => Promise<void>;
  onSend: (
    accountId: string,
    payload: DraftPayload & { idempotencyKey: string },
  ) => Promise<void>;
  onClose: () => void;
}

export interface DraftPayload {
  to: string[];
  cc: string[];
  subject: string;
  textBody: string;
  inReplyTo: string | null;
  references: string[];
}

function parseList(raw: string): string[] {
  return raw
    .split(/[,;\s]+/)
    .map((s) => s.trim())
    .filter(Boolean);
}

export function ComposeModal({
  accounts,
  defaultAccountId,
  replyTo,
  forwardOf,
  editDraft,
  onSaveDraft,
  onSend,
  onClose,
}: Props) {
  const titleId = useId();
  const fromId = useId();
  const toId = useId();
  const ccId = useId();
  const subjectId = useId();
  const bodyId = useId();

  const initialTo = editDraft
    ? editDraft.summary.to.map((a) => a.address).join(', ')
    : forwardOf
      ? ''
      : replyTo
        ? replyTo.summary.from.map((a) => a.address).join(', ')
        : '';
  const initialCc = editDraft ? editDraft.cc.map((a) => a.address).join(', ') : '';
  const initialSubject = editDraft
    ? editDraft.summary.subject
    : forwardOf
      ? forwardOf.summary.subject.toLowerCase().startsWith('fwd:')
        ? forwardOf.summary.subject
        : `Fwd: ${forwardOf.summary.subject}`
      : replyTo
        ? replyTo.summary.subject.toLowerCase().startsWith('re:')
          ? replyTo.summary.subject
          : `Re: ${replyTo.summary.subject}`
        : '';
  const initialBody = editDraft
    ? editDraft.text_body ?? ''
    : forwardOf
      ? `\n\n---------- 转发邮件 ----------\n发件人: ${forwardOf.summary.from
          .map((a) => (a.name ? `${a.name} <${a.address}>` : a.address))
          .join(', ')}\n时间: ${forwardOf.summary.date ?? '-'}\n主题: ${
          forwardOf.summary.subject
        }\n\n${forwardOf.text_body ?? ''}`
      : replyTo?.text_body
        ? `\n\n> ${replyTo.text_body.trim().replace(/\r?\n/g, '\n> ')}`
        : '';
  const refs = editDraft
    ? editDraft.references
    : forwardOf
      ? []
      : replyTo
        ? [
            ...replyTo.references,
            ...(replyTo.summary.message_id ? [replyTo.summary.message_id] : []),
          ]
        : [];
  const inReplyTo = editDraft
    ? editDraft.in_reply_to
    : forwardOf
      ? null
      : replyTo?.summary.message_id ?? null;

  const [accountId, setAccountId] = useState(defaultAccountId || accounts[0]?.id || '');
  const [to, setTo] = useState(initialTo);
  const [cc, setCc] = useState(initialCc);
  const [subject, setSubject] = useState(initialSubject);
  const [textBody, setTextBody] = useState(initialBody);
  const [busy, setBusy] = useState<'draft' | 'send' | null>(null);
  const [error, setError] = useState<string | null>(null);

  const buildPayload = (): DraftPayload | null => {
    if (!accountId) {
      setError('请选择发件账号');
      return null;
    }
    const toList = parseList(to);
    if (toList.length === 0) {
      setError('请至少填写一个收件人邮箱');
      return null;
    }
    if (!subject.trim()) {
      setError('请填写邮件主题');
      return null;
    }
    return {
      to: toList,
      cc: parseList(cc),
      subject: subject.trim(),
      textBody,
      inReplyTo,
      references: refs,
    };
  };

  const handleDraft = async () => {
    const payload = buildPayload();
    if (!payload) return;
    setBusy('draft');
    setError(null);
    try {
      await onSaveDraft(accountId, payload);
      onClose();
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(null);
    }
  };

  const handleSend = async () => {
    const payload = buildPayload();
    if (!payload) return;
    setBusy('send');
    setError(null);
    try {
      const idempotencyKey =
        typeof crypto !== 'undefined' && 'randomUUID' in crypto
          ? `webui-${crypto.randomUUID()}`
          : `webui-${Date.now()}-${Math.random().toString(16).slice(2)}`;
      await onSend(accountId, { ...payload, idempotencyKey });
      onClose();
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(null);
    }
  };

  const handleBodyKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
      if (e.nativeEvent.isComposing || e.keyCode === 229) return;
      e.preventDefault();
      if (busy === null) void handleSend();
    }
  };

  const title = editDraft
    ? '编辑草稿'
    : forwardOf
      ? '转发邮件'
      : replyTo
        ? '回复邮件'
        : '新建邮件';

  return (
    <ModalDialog open onClose={onClose} labelledBy={titleId} maxWidthClass="max-w-2xl">
      <div className="flex max-h-[88vh] flex-col">
        <div className="flex items-center justify-between border-b border-[var(--border)] px-6 py-3.5">
          <div className="flex items-center gap-2">
            <h2 id={titleId} className="text-sm font-semibold text-[var(--text-primary)]">
              {title}
            </h2>
            <span className="rounded-md border border-[var(--border)] bg-[var(--bg-subtle)] px-1.5 py-0.5 font-mono text-[10px] font-medium text-[var(--text-secondary)]">
              {accountId}
            </span>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label="关闭写信窗口"
            className="rounded-lg p-1.5 text-[var(--text-muted)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="flex-1 overflow-y-auto px-6 py-3">
          {accounts.length > 1 && (
            <div className="flex items-center gap-3 border-b border-[var(--border)] py-2.5">
              <label htmlFor={fromId} className="w-14 shrink-0 text-xs font-medium text-[var(--text-muted)]">
                发件人
              </label>
              <select
                id={fromId}
                value={accountId}
                onChange={(e) => setAccountId(e.target.value)}
                className="flex-1 bg-transparent text-[13px] text-[var(--text-primary)] outline-none"
              >
                {accounts.map((acc) => (
                  <option key={acc.id} value={acc.id}>
                    {acc.display_name} &lt;{acc.email.address}&gt;
                  </option>
                ))}
              </select>
            </div>
          )}

          <div className="flex items-center gap-3 border-b border-[var(--border)] py-2.5">
            <label htmlFor={toId} className="w-14 shrink-0 text-xs font-medium text-[var(--text-muted)]">
              收件人
            </label>
            <input
              id={toId}
              autoFocus={Boolean(forwardOf) || (!replyTo && !editDraft)}
              value={to}
              onChange={(e) => setTo(e.target.value)}
              placeholder="bob@example.com（多个用逗号分隔）"
              className="flex-1 bg-transparent text-[13px] text-[var(--text-primary)] outline-none placeholder:text-[var(--text-muted)]"
            />
          </div>

          <div className="flex items-center gap-3 border-b border-[var(--border)] py-2.5">
            <label htmlFor={ccId} className="w-14 shrink-0 text-xs font-medium text-[var(--text-muted)]">
              抄送
            </label>
            <input
              id={ccId}
              value={cc}
              onChange={(e) => setCc(e.target.value)}
              placeholder="可选"
              className="flex-1 bg-transparent text-[13px] text-[var(--text-primary)] outline-none placeholder:text-[var(--text-muted)]"
            />
          </div>

          <div className="flex items-center gap-3 border-b border-[var(--border)] py-2.5">
            <label htmlFor={subjectId} className="w-14 shrink-0 text-xs font-medium text-[var(--text-muted)]">
              主题
            </label>
            <input
              id={subjectId}
              value={subject}
              onChange={(e) => setSubject(e.target.value)}
              placeholder="输入邮件主题"
              className="flex-1 bg-transparent text-[13px] font-medium text-[var(--text-primary)] outline-none placeholder:font-normal placeholder:text-[var(--text-muted)]"
            />
          </div>

          <div className="pt-3">
            <label htmlFor={bodyId} className="sr-only">
              邮件正文
            </label>
            <textarea
              id={bodyId}
              autoFocus={Boolean(!forwardOf && (replyTo || editDraft))}
              value={textBody}
              onChange={(e) => setTextBody(e.target.value)}
              onKeyDown={handleBodyKeyDown}
              placeholder="输入邮件正文…"
              className="compose-textarea pretty-text resize-none bg-transparent text-[14px] leading-[1.7] text-[var(--text-primary)] outline-none placeholder:text-[var(--text-muted)]"
            />
          </div>

          {error && (
            <div
              role="alert"
              className="mt-3 rounded-lg border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger)]"
            >
              {error}
            </div>
          )}
        </div>

        <div className="flex items-center justify-between border-t border-[var(--border)] bg-[var(--bg-rail)] px-6 py-3">
          <span className="text-[11px] text-[var(--text-muted)]">
            <kbd className="kbd mr-1">⌘</kbd>
            <kbd className="kbd mr-1.5">↵</kbd>
            发送 · 自动生成幂等键防重发
          </span>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={handleDraft}
              disabled={busy !== null}
              className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border)] bg-[var(--bg-canvas)] px-3.5 py-2 text-xs font-medium text-[var(--text-primary)] transition hover:bg-[var(--bg-subtle)] disabled:opacity-50"
            >
              <FileEdit className="h-3.5 w-3.5 text-[var(--text-secondary)]" />
              {busy === 'draft' ? '保存中...' : '存草稿'}
            </button>
            <button
              type="button"
              onClick={handleSend}
              disabled={busy !== null}
              className="inline-flex items-center gap-1.5 rounded-lg bg-[var(--accent)] px-4 py-2 text-xs font-medium text-white shadow-xs transition hover:bg-[var(--accent-hover)] disabled:opacity-50"
            >
              <Send className="h-3.5 w-3.5" />
              {busy === 'send' ? '入队中...' : '发送'}
            </button>
          </div>
        </div>
      </div>
    </ModalDialog>
  );
}
