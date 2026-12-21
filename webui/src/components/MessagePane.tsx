import { useMemo, useState } from 'react';
import {
  ChevronDown,
  ChevronRight,
  Code2,
  FileEdit,
  FileText,
  FolderInput,
  MailOpen,
  Paperclip,
  Reply,
  ShieldAlert,
} from 'lucide-react';
import {
  parsePlainTextBlocks,
  sanitizeEmailHtml,
  URL_SPLIT_RE,
} from '../emailRender';
import {
  formatBytes,
  formatDateFull,
  formatEmailAddress,
  formatShortAddress,
  type Folder,
  type MessageDetail,
} from '../types';
import { getAvatarTone, getInitials } from '../ui';

interface Props {
  accountId: string;
  detail: MessageDetail | null;
  loading: boolean;
  folders: Folder[];
  isDraft?: boolean;
  autoLoadImages: boolean;
  trustedSenders: string[];
  onTrustSender: (address: string) => void;
  onOpenSettings: () => void;
  onReply: (accountId: string, detail: MessageDetail) => void;
  onEditDraft?: (accountId: string, detail: MessageDetail) => void;
  onMove: (accountId: string, detail: MessageDetail, targetFolder: string) => Promise<void>;
}

function LinkifiedLine({ line }: { line: string }) {
  const parts = line.split(URL_SPLIT_RE);
  return (
    <>
      {parts.map((part, idx) =>
        /^https?:\/\//i.test(part) ? (
          <a
            key={idx}
            href={part}
            target="_blank"
            rel="noopener noreferrer"
            className="text-[var(--accent-text)] underline decoration-[var(--accent)]/35 underline-offset-2 hover:decoration-[var(--accent)]"
          >
            {part}
          </a>
        ) : (
          <span key={idx}>{part}</span>
        ),
      )}
    </>
  );
}

function QuoteBlock({ lines }: { lines: string[] }) {
  const shouldCollapseByDefault = lines.length > 4;
  const [expanded, setExpanded] = useState(!shouldCollapseByDefault);

  if (!expanded) {
    return (
      <button
        type="button"
        onClick={() => setExpanded(true)}
        className="my-2.5 inline-flex items-center gap-1.5 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1 text-xs font-medium text-[var(--text-secondary)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
      >
        <ChevronRight className="h-3.5 w-3.5" />
        展开引用内容（{lines.length} 行）
      </button>
    );
  }

  return (
    <div className="my-2.5 rounded-r-lg border-l-2 border-[var(--border-strong)] bg-[var(--bg-subtle)]/65 py-2.5 pl-4 pr-3 text-[var(--text-secondary)]">
      {shouldCollapseByDefault && (
        <button
          type="button"
          onClick={() => setExpanded(false)}
          className="mb-1.5 inline-flex items-center gap-1 text-[11px] font-medium text-[var(--text-muted)] transition hover:text-[var(--text-primary)]"
        >
          <ChevronDown className="h-3 w-3" /> 收起引用
        </button>
      )}
      <div className="space-y-0.5 text-[13px] leading-6">
        {lines.map((line, i) => (
          <div key={i} className="whitespace-pre-wrap break-words">
            <LinkifiedLine line={line} />
          </div>
        ))}
      </div>
    </div>
  );
}

export function MessagePane({
  accountId,
  detail,
  loading,
  folders,
  isDraft = false,
  autoLoadImages,
  trustedSenders,
  onTrustSender,
  onOpenSettings,
  onReply,
  onEditDraft,
  onMove,
}: Props) {
  const [viewMode, setViewMode] = useState<'html' | 'text'>('html');
  const [moving, setMoving] = useState(false);
  const [allowedImageKey, setAllowedImageKey] = useState<string | null>(null);

  const msgKey = detail ? `${accountId}:${detail.summary.folder}:${detail.summary.uid}` : '';
  const senderAddr = detail?.summary.from[0]?.address?.trim().toLowerCase() ?? '';
  const isTrustedSender = Boolean(senderAddr && trustedSenders.includes(senderAddr));
  const allowImages =
    autoLoadImages || isTrustedSender || Boolean(msgKey && allowedImageKey === msgKey);

  const sanitized = useMemo(() => {
    if (!detail?.html_body) return null;
    return sanitizeEmailHtml(detail.html_body, !allowImages);
  }, [detail?.html_body, allowImages]);

  const plainBlocks = useMemo(() => {
    if (!detail?.text_body) return [];
    return parsePlainTextBlocks(detail.text_body);
  }, [detail?.text_body]);

  if (loading) {
    return (
      <div className="flex h-full flex-col bg-[var(--bg-canvas)]" aria-busy="true" aria-label="正在加载邮件正文">
        <div className="flex h-12 shrink-0 items-center justify-between border-b border-[var(--border)] px-6">
          <div className="skeleton-bar h-7 w-28" />
          <div className="flex gap-2">
            <div className="skeleton-bar h-7 w-16" />
            <div className="skeleton-bar h-7 w-24" />
          </div>
        </div>
        <div className="space-y-5 px-8 py-6">
          <div className="skeleton-bar h-7 w-2/3" />
          <div className="flex items-center gap-3">
            <div className="skeleton-bar h-9 w-9 rounded-full" />
            <div className="flex-1 space-y-1.5">
              <div className="skeleton-bar h-3.5 w-48" />
              <div className="skeleton-bar h-3 w-64" />
            </div>
          </div>
          <div className="space-y-2.5 pt-4">
            <div className="skeleton-bar h-3.5 w-full" />
            <div className="skeleton-bar h-3.5 w-11/12" />
            <div className="skeleton-bar h-3.5 w-4/5" />
            <div className="skeleton-bar h-3.5 w-3/5" />
          </div>
        </div>
      </div>
    );
  }

  if (!detail) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-4 bg-[var(--bg-canvas)] px-6 text-center">
        <div className="flex h-14 w-14 items-center justify-center rounded-2xl border border-[var(--border)] bg-[var(--bg-subtle)] text-[var(--text-muted)]">
          <MailOpen className="h-6 w-6 stroke-[1.5]" />
        </div>
        <div className="space-y-1">
          <p className="text-sm font-medium text-[var(--text-primary)]">选择一封邮件开始阅读</p>
          <p className="text-xs text-[var(--text-muted)]">使用键盘快捷键可以更高效地处理收件箱</p>
        </div>
        <div className="flex flex-wrap items-center justify-center gap-x-4 gap-y-2 pt-1 text-[11px] text-[var(--text-muted)]">
          <span className="inline-flex items-center gap-1.5">
            <kbd className="kbd">C</kbd> 写邮件
          </span>
          <span className="inline-flex items-center gap-1.5">
            <kbd className="kbd">/</kbd> 搜索
          </span>
          <span className="inline-flex items-center gap-1.5">
            <kbd className="kbd">J</kbd>
            <kbd className="kbd">K</kbd> 切换
          </span>
          <span className="inline-flex items-center gap-1.5">
            <kbd className="kbd">R</kbd> 回复
          </span>
        </div>
      </div>
    );
  }

  const hasHtml = Boolean(detail.html_body);
  const showHtml = hasHtml && viewMode === 'html' && sanitized !== null;
  const selectableFolders = folders.filter(
    (f) => f.selectable && f.path !== detail.summary.folder,
  );

  const primarySender = detail.summary.from[0];
  const senderLabel = formatShortAddress(primarySender);
  const senderAvatarSeed = primarySender?.address || senderLabel;
  const tone = getAvatarTone(senderAvatarSeed);
  const initials = getInitials(senderLabel);

  const handleMove = async (target: string) => {
    if (!target) return;
    setMoving(true);
    try {
      await onMove(accountId, detail, target);
    } finally {
      setMoving(false);
    }
  };

  return (
    <div className="flex h-full flex-col overflow-hidden bg-[var(--bg-canvas)]">
      {/* 紧凑工具栏 */}
      <div className="flex h-12 shrink-0 items-center justify-between gap-3 border-b border-[var(--border)] px-6">
        <div className="flex min-w-0 items-center gap-2.5">
          {hasHtml && (
            <div className="inline-flex rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] p-0.5">
              <button
                type="button"
                onClick={() => setViewMode('html')}
                className={`inline-flex items-center gap-1 rounded-md px-2.5 py-1 text-[11px] font-medium transition ${
                  showHtml
                    ? 'bg-[var(--bg-canvas)] text-[var(--text-primary)] shadow-xs'
                    : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                }`}
              >
                <Code2 className="h-3 w-3" /> HTML
              </button>
              <button
                type="button"
                onClick={() => setViewMode('text')}
                className={`inline-flex items-center gap-1 rounded-md px-2.5 py-1 text-[11px] font-medium transition ${
                  !showHtml
                    ? 'bg-[var(--bg-canvas)] text-[var(--text-primary)] shadow-xs'
                    : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                }`}
              >
                <FileText className="h-3 w-3" /> 纯文本
              </button>
            </div>
          )}

          {showHtml && sanitized && sanitized.blockedImageCount > 0 && (
            <div className="inline-flex min-w-0 items-center gap-2 rounded-lg border border-[var(--draft-border)] bg-[var(--draft-soft)] px-2.5 py-1 text-[11px] text-[var(--draft-text)]">
              <ShieldAlert className="h-3.5 w-3.5 shrink-0" />
              <span className="truncate">已拦截 {sanitized.blockedImageCount} 张外链图片</span>
              <button
                type="button"
                onClick={() => setAllowedImageKey(msgKey)}
                className="shrink-0 rounded-md px-1.5 py-0.5 font-semibold underline decoration-current/40 underline-offset-2 transition hover:bg-black/5"
              >
                显示图片
              </button>
              {senderAddr && (
                <button
                  type="button"
                  onClick={() => onTrustSender(senderAddr)}
                  className="shrink-0 rounded-md px-1.5 py-0.5 font-medium underline decoration-current/35 underline-offset-2 transition hover:bg-black/5"
                >
                  信任发件人
                </button>
              )}
              <button
                type="button"
                onClick={onOpenSettings}
                className="shrink-0 rounded-md px-1.5 py-0.5 font-medium opacity-85 transition hover:bg-black/5 hover:opacity-100"
              >
                设置
              </button>
            </div>
          )}
        </div>

        <div className="flex shrink-0 items-center gap-2">
          {isDraft && onEditDraft && (
            <button
              type="button"
              onClick={() => onEditDraft(accountId, detail)}
              className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--draft-border)] bg-[var(--draft-soft)] px-3 py-1.5 text-xs font-medium text-[var(--draft-text)] transition hover:brightness-95"
            >
              <FileEdit className="h-3.5 w-3.5" /> 继续编辑
            </button>
          )}
          <button
            type="button"
            onClick={() => onReply(accountId, detail)}
            className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border)] bg-[var(--bg-canvas)] px-3 py-1.5 text-xs font-medium text-[var(--text-primary)] transition hover:bg-[var(--bg-subtle)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--accent)]/40"
          >
            <Reply className="h-3.5 w-3.5 text-[var(--text-secondary)]" />
            <span>回复</span>
            <kbd className="kbd ml-0.5 hidden sm:inline-flex">R</kbd>
          </button>
          {selectableFolders.length > 0 && (
            <div className="relative flex items-center">
              <FolderInput className="pointer-events-none absolute left-2.5 h-3.5 w-3.5 text-[var(--text-secondary)]" />
              <select
                aria-label="移动邮件到文件夹"
                disabled={moving}
                defaultValue=""
                onChange={(e) => {
                  const val = e.target.value;
                  e.target.value = '';
                  void handleMove(val);
                }}
                className="appearance-none rounded-lg border border-[var(--border)] bg-[var(--bg-canvas)] py-1.5 pl-8 pr-4 text-xs font-medium text-[var(--text-primary)] outline-none transition hover:bg-[var(--bg-subtle)] focus-visible:ring-2 focus-visible:ring-[var(--accent)]/40 disabled:opacity-50"
              >
                <option value="">移动到...</option>
                {selectableFolders.map((f) => (
                  <option key={f.path} value={f.path}>
                    {f.name}
                  </option>
                ))}
              </select>
            </div>
          )}
        </div>
      </div>

      {/* 编辑感邮件头 */}
      <div className="shrink-0 border-b border-[var(--border)] px-8 pb-5 pt-6">
        <h2 className="text-[20px] font-semibold leading-snug tracking-[-0.015em] text-[var(--text-primary)]">
          {detail.summary.subject || '（无主题）'}
        </h2>

        <div className="mt-4 flex items-start justify-between gap-4">
          <div className="flex min-w-0 items-start gap-3">
            <div
              className="mt-0.5 flex h-9 w-9 shrink-0 items-center justify-center rounded-full text-sm font-semibold"
              style={{ backgroundColor: tone.bg, color: tone.fg }}
              aria-hidden="true"
            >
              {initials}
            </div>
            <div className="min-w-0 space-y-0.5 text-xs">
              <div className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5">
                <span className="text-[13px] font-semibold text-[var(--text-primary)]">
                  {senderLabel}
                </span>
                {primarySender?.name && (
                  <span className="truncate text-[var(--text-muted)]">
                    &lt;{primarySender.address}&gt;
                  </span>
                )}
              </div>
              <div className="truncate text-[var(--text-secondary)]">
                收件人：{detail.summary.to.map(formatEmailAddress).join(', ') || '-'}
              </div>
              {detail.cc.length > 0 && (
                <div className="truncate text-[var(--text-secondary)]">
                  抄送：{detail.cc.map(formatEmailAddress).join(', ')}
                </div>
              )}
            </div>
          </div>

          <div className="flex shrink-0 flex-col items-end gap-1.5 text-right">
            <span
              title={`UID ${detail.summary.uid}`}
              className="tabular-nums text-xs text-[var(--text-secondary)]"
            >
              {formatDateFull(detail.summary.date)}
            </span>
            <span className="rounded-md border border-[var(--border)] bg-[var(--bg-subtle)] px-1.5 py-0.5 font-mono text-[10px] font-medium text-[var(--text-secondary)]">
              {accountId}
            </span>
          </div>
        </div>

        {detail.attachments.length > 0 && (
          <div className="mt-4 flex flex-wrap gap-2">
            {detail.attachments.map((att) => (
              <span
                key={`${att.part_id}-${att.filename}`}
                className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1.5 text-xs text-[var(--text-primary)]"
              >
                <Paperclip className="h-3.5 w-3.5 text-[var(--text-muted)]" />
                <span className="max-w-[220px] truncate font-medium">{att.filename}</span>
                <span className="tabular-nums text-[var(--text-muted)]">
                  {formatBytes(att.size_bytes)}
                </span>
              </span>
            ))}
          </div>
        )}
      </div>

      {/* 正文阅读区 */}
      {showHtml && sanitized ? (
        <div className="paper-frame-wrapper min-h-0 flex-1 overflow-hidden">
          <div className="paper-frame-card">
            <iframe
              title="邮件 HTML 正文"
              sandbox="allow-popups allow-popups-to-escape-sandbox"
              srcDoc={sanitized.htmlDoc}
              className="h-full w-full border-0 bg-white"
            />
          </div>
        </div>
      ) : (
        <div className="min-h-0 flex-1 overflow-y-auto px-8 py-7">
          {plainBlocks.length === 0 ? (
            <div className="text-sm text-[var(--text-muted)]">（此邮件无纯文本正文）</div>
          ) : (
            <div className="pretty-text mx-auto max-w-3xl space-y-1 text-[14.5px] leading-[1.75] text-[var(--text-primary)]">
              {plainBlocks.map((block, idx) =>
                block.kind === 'quote' ? (
                  <QuoteBlock key={idx} lines={block.lines} />
                ) : (
                  <div key={idx}>
                    {block.lines.map((line, i) => (
                      <div key={i} className="whitespace-pre-wrap break-words">
                        {line === '' ? '\u00A0' : <LinkifiedLine line={line} />}
                      </div>
                    ))}
                  </div>
                ),
              )}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
