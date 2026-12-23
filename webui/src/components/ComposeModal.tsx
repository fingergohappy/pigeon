import { useCallback, useEffect, useId, useRef, useState } from 'react';
import { FileEdit, Send, Trash2, X } from 'lucide-react';
import type { AccountSummary, MessageDetail } from '../types';
import { getAccountLabel } from '../ui';
import { ModalDialog } from './ModalDialog';

export interface SaveDraftOptions {
  folder?: string | null;
  replaceUid?: number | null;
  silent?: boolean;
}

interface Props {
  accounts: AccountSummary[];
  accountLabels?: Record<string, string>;
  defaultAccountId: string;
  replyTo?: MessageDetail | null;
  forwardOf?: MessageDetail | null;
  editDraft?: MessageDetail | null;
  onSaveDraft: (
    accountId: string,
    payload: DraftPayload,
    options?: SaveDraftOptions,
  ) => Promise<{ folder: string; uid: number }>;
  onDeleteDraft?: (
    accountId: string,
    folder: string,
    uid: number,
    silent?: boolean,
  ) => Promise<void>;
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

const EMAIL_RE = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;
const AUTO_SAVE_DELAY_MS = 2500;

function parseList(raw: string): string[] {
  return raw
    .split(/[,;\s]+/)
    .map((s) => s.trim())
    .filter(Boolean);
}

function makeFingerprint(
  accountId: string,
  to: string,
  cc: string,
  subject: string,
  textBody: string,
): string {
  return JSON.stringify([accountId, to.trim(), cc.trim(), subject.trim(), textBody]);
}

function formatHHMM(date: Date): string {
  const hh = String(date.getHours()).padStart(2, '0');
  const mm = String(date.getMinutes()).padStart(2, '0');
  return `${hh}:${mm}`;
}

export function ComposeModal({
  accounts,
  accountLabels,
  defaultAccountId,
  replyTo,
  forwardOf,
  editDraft,
  onSaveDraft,
  onDeleteDraft,
  onSend,
  onClose,
}: Props) {
  const titleId = useId();
  const fromId = useId();
  const toId = useId();
  const ccId = useId();
  const subjectId = useId();
  const bodyId = useId();

  const initialAccountId = defaultAccountId || accounts[0]?.id || '';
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

  const [accountId, setAccountId] = useState(initialAccountId);
  const [to, setTo] = useState(initialTo);
  const [cc, setCc] = useState(initialCc);
  const [subject, setSubject] = useState(initialSubject);
  const [textBody, setTextBody] = useState(initialBody);
  const [busy, setBusy] = useState<'draft' | 'send' | 'discard' | null>(null);
  const [autoSaveStatus, setAutoSaveStatus] = useState<string | null>(null);
  const [hasDraft, setHasDraft] = useState(Boolean(editDraft));
  const [error, setError] = useState<string | null>(null);

  const draftRef = useRef<{ accountId: string; folder: string; uid: number } | null>(
    editDraft
      ? {
          accountId: initialAccountId,
          folder: editDraft.summary.folder,
          uid: editDraft.summary.uid,
        }
      : null,
  );
  const lastSavedFingerprintRef = useRef<string>(
    makeFingerprint(initialAccountId, initialTo, initialCc, initialSubject, initialBody),
  );
  const inFlightSaveRef = useRef<Promise<void> | null>(null);
  const mountedRef = useRef(true);
  const refsRef = useRef(refs);
  const inReplyToRef = useRef(inReplyTo);
  refsRef.current = refs;
  inReplyToRef.current = inReplyTo;

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const buildDraftPayload = useCallback(
    (
      curAccount: string,
      curTo: string,
      curCc: string,
      curSubject: string,
      curBody: string,
      autoSave: boolean,
    ): DraftPayload | null => {
      if (!curAccount) {
        if (!autoSave) setError('请选择发件账号');
        return null;
      }
      const rawTo = parseList(curTo);
      const rawCc = parseList(curCc);
      let toList: string[];
      let ccList: string[];

      if (autoSave) {
        toList = rawTo.filter((addr) => EMAIL_RE.test(addr));
        ccList = rawCc.filter((addr) => EMAIL_RE.test(addr));
      } else {
        const badTo = rawTo.find((addr) => !EMAIL_RE.test(addr));
        if (badTo) {
          setError(`收件人邮箱格式不正确：${badTo}`);
          return null;
        }
        const badCc = rawCc.find((addr) => !EMAIL_RE.test(addr));
        if (badCc) {
          setError(`抄送邮箱格式不正确：${badCc}`);
          return null;
        }
        toList = rawTo;
        ccList = rawCc;
      }

      const trimmedSubject = curSubject.trim();
      const hasContent =
        toList.length > 0 ||
        ccList.length > 0 ||
        trimmedSubject.length > 0 ||
        curBody.trim().length > 0;
      if (!hasContent) {
        if (!autoSave) setError('请至少填写收件人、主题或正文后再存草稿');
        return null;
      }

      return {
        to: toList,
        cc: ccList,
        subject: trimmedSubject,
        textBody: curBody,
        inReplyTo: inReplyToRef.current,
        references: refsRef.current,
      };
    },
    [],
  );

  const buildSendPayload = (): DraftPayload | null => {
    if (!accountId) {
      setError('请选择发件账号');
      return null;
    }
    const toList = parseList(to);
    if (toList.length === 0) {
      setError('请至少填写一个收件人邮箱');
      return null;
    }
    const badTo = toList.find((addr) => !EMAIL_RE.test(addr));
    if (badTo) {
      setError(`收件人邮箱格式不正确：${badTo}`);
      return null;
    }
    const ccList = parseList(cc);
    const badCc = ccList.find((addr) => !EMAIL_RE.test(addr));
    if (badCc) {
      setError(`抄送邮箱格式不正确：${badCc}`);
      return null;
    }
    if (!subject.trim()) {
      setError('请填写邮件主题');
      return null;
    }
    return {
      to: toList,
      cc: ccList,
      subject: subject.trim(),
      textBody,
      inReplyTo: inReplyToRef.current,
      references: refsRef.current,
    };
  };

  const persistDraft = useCallback(
    async (
      curAccount: string,
      curTo: string,
      curCc: string,
      curSubject: string,
      curBody: string,
      silent: boolean,
    ): Promise<boolean> => {
      if (inFlightSaveRef.current) {
        await inFlightSaveRef.current;
      }

      const fingerprint = makeFingerprint(curAccount, curTo, curCc, curSubject, curBody);
      if (fingerprint === lastSavedFingerprintRef.current && draftRef.current) {
        return true;
      }

      const payload = buildDraftPayload(curAccount, curTo, curCc, curSubject, curBody, silent);
      if (!payload) return false;

      const prevDraft = draftRef.current;
      const sameAccount = prevDraft && prevDraft.accountId === curAccount;

      const task = (async () => {
        if (mountedRef.current && silent) {
          setAutoSaveStatus('自动保存中…');
        }
        try {
          const saved = await onSaveDraft(curAccount, payload, {
            folder: sameAccount ? prevDraft.folder : null,
            replaceUid: sameAccount ? prevDraft.uid : null,
            silent,
          });
          if (prevDraft && !sameAccount && onDeleteDraft) {
            try {
              await onDeleteDraft(prevDraft.accountId, prevDraft.folder, prevDraft.uid, true);
            } catch {
              // 切换账号后删除旧草稿失败不阻塞新草稿保存
            }
          }
          draftRef.current = {
            accountId: curAccount,
            folder: saved.folder,
            uid: saved.uid,
          };
          lastSavedFingerprintRef.current = fingerprint;
          if (mountedRef.current) {
            setHasDraft(true);
            setAutoSaveStatus(`草稿已保存 ${formatHHMM(new Date())}`);
          }
        } catch (err) {
          if (mountedRef.current) {
            if (silent) {
              setAutoSaveStatus('自动保存失败');
            } else {
              throw err;
            }
          }
        }
      })();

      inFlightSaveRef.current = task;
      try {
        await task;
      } finally {
        if (inFlightSaveRef.current === task) {
          inFlightSaveRef.current = null;
        }
      }
      return true;
    },
    [buildDraftPayload, onDeleteDraft, onSaveDraft],
  );

  // 防抖自动保存（停止输入 2.5s 后静默替换远端草稿）
  useEffect(() => {
    if (busy !== null) return;
    const fingerprint = makeFingerprint(accountId, to, cc, subject, textBody);
    if (fingerprint === lastSavedFingerprintRef.current) return;

    const previewPayload = buildDraftPayload(accountId, to, cc, subject, textBody, true);
    if (!previewPayload) return;

    const timer = window.setTimeout(() => {
      void persistDraft(accountId, to, cc, subject, textBody, true);
    }, AUTO_SAVE_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [accountId, to, cc, subject, textBody, busy, buildDraftPayload, persistDraft]);

  const handleDraft = async () => {
    setBusy('draft');
    setError(null);
    try {
      if (inFlightSaveRef.current) {
        await inFlightSaveRef.current;
      }
      const fingerprint = makeFingerprint(accountId, to, cc, subject, textBody);
      if (fingerprint === lastSavedFingerprintRef.current && draftRef.current) {
        onClose();
        return;
      }
      const ok = await persistDraft(accountId, to, cc, subject, textBody, false);
      if (ok) onClose();
    } catch (err) {
      setError((err as Error).message);
    } finally {
      if (mountedRef.current) setBusy(null);
    }
  };

  const handleDiscard = async () => {
    setBusy('discard');
    setError(null);
    try {
      if (inFlightSaveRef.current) {
        await inFlightSaveRef.current;
      }
      const cur = draftRef.current;
      if (cur && onDeleteDraft) {
        await onDeleteDraft(cur.accountId, cur.folder, cur.uid, false);
        draftRef.current = null;
        setHasDraft(false);
      }
      onClose();
    } catch (err) {
      setError((err as Error).message);
    } finally {
      if (mountedRef.current) setBusy(null);
    }
  };

  const handleSend = async () => {
    const payload = buildSendPayload();
    if (!payload) return;
    setBusy('send');
    setError(null);
    try {
      if (inFlightSaveRef.current) {
        await inFlightSaveRef.current;
      }
      const idempotencyKey =
        typeof crypto !== 'undefined' && 'randomUUID' in crypto
          ? `webui-${crypto.randomUUID()}`
          : `webui-${Date.now()}-${Math.random().toString(16).slice(2)}`;
      await onSend(accountId, { ...payload, idempotencyKey });
      const cur = draftRef.current;
      if (cur && onDeleteDraft) {
        try {
          await onDeleteDraft(cur.accountId, cur.folder, cur.uid, true);
        } catch {
          // 邮件已成功入队，清理旧草稿失败不阻塞关闭弹窗
        }
        draftRef.current = null;
      }
      onClose();
    } catch (err) {
      setError((err as Error).message);
    } finally {
      if (mountedRef.current) setBusy(null);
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
          <div className="flex min-w-0 items-center gap-2">
            <h2 id={titleId} className="shrink-0 text-sm font-semibold text-[var(--text-primary)]">
              {title}
            </h2>
            <span className="shrink-0 rounded-md border border-[var(--border)] bg-[var(--bg-subtle)] px-1.5 py-0.5 font-mono text-[10px] font-medium text-[var(--text-secondary)]">
              {accountId}
            </span>
            {autoSaveStatus && (
              <span
                className={`truncate text-[11px] ${
                  autoSaveStatus.includes('失败')
                    ? 'text-[var(--danger)]'
                    : 'text-[var(--text-muted)]'
                }`}
              >
                {autoSaveStatus}
              </span>
            )}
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
              <label
                htmlFor={fromId}
                className="w-14 shrink-0 text-xs font-medium text-[var(--text-muted)]"
              >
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
                    {getAccountLabel(acc, accountLabels)} &lt;{acc.email.address}&gt;
                  </option>
                ))}
              </select>
            </div>
          )}

          <div className="flex items-center gap-3 border-b border-[var(--border)] py-2.5">
            <label
              htmlFor={toId}
              className="w-14 shrink-0 text-xs font-medium text-[var(--text-muted)]"
            >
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
            <label
              htmlFor={ccId}
              className="w-14 shrink-0 text-xs font-medium text-[var(--text-muted)]"
            >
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
            <label
              htmlFor={subjectId}
              className="w-14 shrink-0 text-xs font-medium text-[var(--text-muted)]"
            >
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

        <div className="flex items-center justify-between gap-3 border-t border-[var(--border)] bg-[var(--bg-rail)] px-6 py-3">
          <div className="flex min-w-0 items-center gap-2.5">
            {hasDraft && onDeleteDraft && (
              <button
                type="button"
                onClick={handleDiscard}
                disabled={busy !== null}
                className="inline-flex shrink-0 items-center gap-1 rounded-lg border border-[var(--danger-border)] bg-[var(--danger-soft)] px-2.5 py-1.5 text-xs font-medium text-[var(--danger)] transition hover:opacity-85 disabled:opacity-50"
              >
                <Trash2 className="h-3.5 w-3.5" />
                {busy === 'discard' ? '丢弃中...' : '丢弃草稿'}
              </button>
            )}
            <span className="hidden truncate text-[11px] text-[var(--text-muted)] sm:inline">
              <kbd className="kbd mr-1">⌘</kbd>
              <kbd className="kbd mr-1.5">↵</kbd>
              发送 · 自动保存草稿
            </span>
          </div>
          <div className="flex shrink-0 items-center gap-2">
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
