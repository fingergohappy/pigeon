import { useState } from 'react';
import { FileEdit, Send, X } from 'lucide-react';
import type { AccountSummary, MessageDetail } from '../types';

interface Props {
  accounts: AccountSummary[];
  defaultAccountId: string;
  replyTo?: MessageDetail | null;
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
  editDraft,
  onSaveDraft,
  onSend,
  onClose,
}: Props) {
  const initialTo = editDraft
    ? editDraft.summary.to.map((a) => a.address).join(', ')
    : replyTo
      ? replyTo.summary.from.map((a) => a.address).join(', ')
      : '';
  const initialCc = editDraft ? editDraft.cc.map((a) => a.address).join(', ') : '';
  const initialSubject = editDraft
    ? editDraft.summary.subject
    : replyTo
      ? replyTo.summary.subject.toLowerCase().startsWith('re:')
        ? replyTo.summary.subject
        : `Re: ${replyTo.summary.subject}`
      : '';
  const initialBody = editDraft
    ? editDraft.text_body ?? ''
    : replyTo?.text_body
      ? `\n\n> ${replyTo.text_body.trim().replace(/\r?\n/g, '\n> ')}`
      : '';
  const refs = editDraft
    ? editDraft.references
    : replyTo
      ? [
          ...replyTo.references,
          ...(replyTo.summary.message_id ? [replyTo.summary.message_id] : []),
        ]
      : [];
  const inReplyTo = editDraft ? editDraft.in_reply_to : replyTo?.summary.message_id ?? null;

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

  const title = editDraft ? '编辑草稿' : replyTo ? '回复邮件' : '新建邮件';

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-4 backdrop-blur-sm">
      <div className="flex w-full max-w-2xl flex-col overflow-hidden rounded-2xl border border-slate-800 bg-slate-900 shadow-2xl">
        <div className="flex items-center justify-between border-b border-slate-800 px-5 py-3.5">
          <div className="text-sm font-medium text-slate-100">
            {title} · <span className="font-mono text-xs text-sky-400">{accountId}</span>
          </div>
          <button
            type="button"
            onClick={onClose}
            className="rounded-lg p-1 text-slate-400 hover:bg-slate-800 hover:text-slate-100"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="space-y-3 p-5">
          {accounts.length > 1 && (
            <div className="flex items-center gap-3 border-b border-slate-800 pb-2">
              <span className="w-12 text-xs text-slate-400">发件人</span>
              <select
                value={accountId}
                onChange={(e) => setAccountId(e.target.value)}
                className="flex-1 bg-slate-900 text-sm text-slate-100 outline-none"
              >
                {accounts.map((acc) => (
                  <option key={acc.id} value={acc.id}>
                    {acc.display_name} &lt;{acc.email.address}&gt;
                  </option>
                ))}
              </select>
            </div>
          )}
          <div className="flex items-center gap-3 border-b border-slate-800 pb-2">
            <span className="w-12 text-xs text-slate-400">收件人</span>
            <input
              value={to}
              onChange={(e) => setTo(e.target.value)}
              placeholder="bob@example.com（多个用逗号分隔）"
              className="flex-1 bg-transparent text-sm text-slate-100 outline-none placeholder:text-slate-600"
            />
          </div>
          <div className="flex items-center gap-3 border-b border-slate-800 pb-2">
            <span className="w-12 text-xs text-slate-400">抄送</span>
            <input
              value={cc}
              onChange={(e) => setCc(e.target.value)}
              placeholder="可选"
              className="flex-1 bg-transparent text-sm text-slate-100 outline-none placeholder:text-slate-600"
            />
          </div>
          <div className="flex items-center gap-3 border-b border-slate-800 pb-2">
            <span className="w-12 text-xs text-slate-400">主题</span>
            <input
              value={subject}
              onChange={(e) => setSubject(e.target.value)}
              placeholder="输入邮件主题"
              className="flex-1 bg-transparent text-sm text-slate-100 outline-none placeholder:text-slate-600"
            />
          </div>
          <textarea
            value={textBody}
            onChange={(e) => setTextBody(e.target.value)}
            rows={11}
            placeholder="输入纯文本正文..."
            className="w-full resize-none rounded-lg border border-slate-800 bg-slate-950 p-3 text-sm leading-relaxed text-slate-100 outline-none focus:border-sky-500"
          />

          {error && (
            <div className="rounded-lg bg-rose-500/10 px-3 py-2 text-xs text-rose-300 ring-1 ring-rose-500/30">
              {error}
            </div>
          )}
        </div>

        <div className="flex items-center justify-between border-t border-slate-800 bg-slate-950/40 px-5 py-3">
          <span className="text-xs text-slate-500">
            发送会自动生成幂等键并进入 Outbox 双阶段防重发队列
          </span>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={handleDraft}
              disabled={busy !== null}
              className="flex items-center gap-1.5 rounded-lg border border-slate-700 px-3.5 py-2 text-xs font-medium text-slate-200 hover:bg-slate-800 disabled:opacity-50"
            >
              <FileEdit className="h-3.5 w-3.5" />
              {busy === 'draft' ? '保存中...' : '存草稿'}
            </button>
            <button
              type="button"
              onClick={handleSend}
              disabled={busy !== null}
              className="flex items-center gap-1.5 rounded-lg bg-sky-500 px-4 py-2 text-xs font-semibold text-slate-950 hover:bg-sky-400 disabled:opacity-50"
            >
              <Send className="h-3.5 w-3.5" />
              {busy === 'send' ? '入队中...' : '发送'}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
