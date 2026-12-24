import { useMemo, useState } from 'react';
import {
  Archive,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Code2,
  Download,
  Eye,
  FileEdit,
  FileText,
  FolderInput,
  Forward,
  Info,
  Loader2,
  Mail,
  MailOpen,
  Paperclip,
  Reply,
  ShieldAlert,
  Star,
  Trash2,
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
  isFlagged,
  isSeen,
  type AttachmentMeta,
  type Folder,
  type MessageDetail,
  type MessageSummary,
} from '../types';

const PREVIEWABLE_MIMES = new Set([
  'image/png',
  'image/jpeg',
  'image/gif',
  'image/webp',
  'application/pdf',
]);

function isPreviewableAttachment(att: AttachmentMeta): boolean {
  const base = att.content_type.split(';')[0]?.trim().toLowerCase() ?? '';
  return PREVIEWABLE_MIMES.has(base);
}
import {
  getAccountTone,
  getAvatarTone,
  getInitials,
  type AccountColorKey,
} from '../ui';

interface Props {
  accountId: string;
  accountLabel?: string;
  accountColors?: Record<string, AccountColorKey>;
  detail: MessageDetail | null;
  pendingSummary?: MessageSummary | null;
  loading: boolean;
  folders: Folder[];
  isDraft?: boolean;
  autoLoadImages: boolean;
  trustedSenders: string[];
  onTrustSender: (address: string) => void;
  onOpenSettings: () => void;
  onToggleSeen: (accountId: string, detail: MessageDetail, nextSeen: boolean) => void;
  onToggleFlagged: (accountId: string, detail: MessageDetail, nextFlagged: boolean) => void;
  onReply: (accountId: string, detail: MessageDetail) => void;
  onForward: (accountId: string, detail: MessageDetail) => void;
  onEditDraft?: (accountId: string, detail: MessageDetail) => void;
  onMove: (accountId: string, detail: MessageDetail, targetFolder: string) => Promise<void>;
  onDownloadAttachment: (
    accountId: string,
    folder: string,
    uid: number,
    att: AttachmentMeta,
    mode: 'download' | 'preview',
  ) => Promise<void>;
  onBack?: () => void;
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
  accountLabel,
  accountColors,
  detail,
  pendingSummary = null,
  loading,
  folders,
  isDraft = false,
  autoLoadImages,
  trustedSenders,
  onTrustSender,
  onOpenSettings,
  onToggleSeen,
  onToggleFlagged,
  onReply,
  onForward,
  onEditDraft,
  onMove,
  onDownloadAttachment,
  onBack,
}: Props) {
  const [viewMode, setViewMode] = useState<'html' | 'text'>('html');
  const [moving, setMoving] = useState(false);
  const [allowedImageKey, setAllowedImageKey] = useState<string | null>(null);
  const [showMeta, setShowMeta] = useState(false);
  const [loadingPartKey, setLoadingPartKey] = useState<string | null>(null);

  const handleAttachmentAction = async (
    att: AttachmentMeta,
    mode: 'download' | 'preview',
  ) => {
    if (!detail) return;
    const key = `${detail.summary.folder}:${detail.summary.uid}:${att.part_id}:${mode}`;
    setLoadingPartKey(key);
    try {
      await onDownloadAttachment(
        accountId,
        detail.summary.folder,
        detail.summary.uid,
        att,
        mode,
      );
    } finally {
      setLoadingPartKey((cur) => (cur === key ? null : cur));
    }
  };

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
    if (pendingSummary) {
      const pSender = pendingSummary.from[0];
      const pLabel = formatShortAddress(pSender);
      const pTone = getAvatarTone(pSender?.address || pLabel);
      const pAccTone = getAccountTone(accountId, accountColors);
      const pInitials = getInitials(pLabel);

      return (
        <div
          className="flex h-full flex-col overflow-hidden bg-[var(--bg-canvas)]"
          aria-busy="true"
          aria-label="正在加载邮件正文"
        >
          <div className="flex h-12 shrink-0 items-center justify-between gap-2 border-b border-[var(--border)] px-3 md:px-6">
            <div className="flex min-w-0 items-center gap-2">
              {onBack && (
                <button
                  type="button"
                  onClick={onBack}
                  aria-label="返回邮件列表"
                  className="inline-flex shrink-0 items-center gap-0.5 rounded-lg border border-[var(--border)] bg-[var(--bg-canvas)] px-2 py-1 text-xs font-medium text-[var(--text-primary)] transition hover:bg-[var(--bg-subtle)] md:hidden"
                >
                  <ChevronLeft className="h-3.5 w-3.5" /> 返回
                </button>
              )}
              <span className="text-xs text-[var(--text-muted)]">正在加载正文…</span>
            </div>
          </div>
          <div className="min-h-0 flex-1 overflow-y-auto px-5 py-6 md:px-8">
            <div className="mx-auto max-w-[880px]">
              <h1 className="text-xl font-semibold leading-snug tracking-[-0.015em] text-[var(--text-primary)] md:text-[22px]">
                {pendingSummary.subject || '(无主题)'}
              </h1>
              <div className="mt-4 flex items-center gap-3 border-b border-[var(--border)] pb-5">
                <span
                  className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full text-xs font-semibold"
                  style={{ backgroundColor: pTone.bg, color: pTone.fg }}
                  aria-hidden="true"
                >
                  {pInitials}
                </span>
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-baseline justify-between gap-2">
                    <span className="truncate text-sm font-semibold text-[var(--text-primary)]">
                      {pLabel}
                    </span>
                    <span className="shrink-0 font-mono text-[11px] tabular-nums text-[var(--text-muted)]">
                      {formatDateFull(pendingSummary.date)}
                    </span>
                  </div>
                  <div className="mt-0.5 flex flex-wrap items-center gap-2 text-xs text-[var(--text-muted)]">
                    {pSender?.address && <span className="truncate">{pSender.address}</span>}
                    {accountId && (
                      <span
                        className="inline-flex max-w-[160px] shrink-0 items-center gap-1 rounded-full px-1.5 py-0.5 text-[10px] font-medium"
                        style={{ backgroundColor: pAccTone.bg, color: pAccTone.fg }}
                      >
                        <span
                          className="h-1.5 w-1.5 shrink-0 rounded-full"
                          style={{ backgroundColor: pAccTone.dot }}
                        />
                        <span className="truncate">{accountLabel || accountId}</span>
                      </span>
                    )}
                  </div>
                </div>
              </div>
              <div className="space-y-3 pt-6">
                <div className="skeleton-bar h-3.5 w-full" />
                <div className="skeleton-bar h-3.5 w-11/12" />
                <div className="skeleton-bar h-3.5 w-4/5" />
                <div className="skeleton-bar h-3.5 w-3/4" />
                <div className="skeleton-bar h-3.5 w-2/3" />
              </div>
            </div>
          </div>
        </div>
      );
    }

    return (
      <div
        className="flex h-full flex-col bg-[var(--bg-canvas)]"
        aria-busy="true"
        aria-label="正在加载邮件正文"
      >
        <div className="flex h-12 shrink-0 items-center justify-between border-b border-[var(--border)] px-4 md:px-6">
          <div className="skeleton-bar h-7 w-28" />
          <div className="flex gap-2">
            <div className="skeleton-bar h-7 w-16" />
            <div className="skeleton-bar h-7 w-24" />
          </div>
        </div>
        <div className="space-y-5 px-5 py-6 md:px-8">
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
          <p className="text-xs text-[var(--text-muted)]">使用键盘快捷键可以更高效地处理邮件</p>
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
  const seen = isSeen(detail.summary.flags);
  const flagged = isFlagged(detail.summary.flags);
  const selectableFolders = folders.filter(
    (f) => f.selectable && f.path !== detail.summary.folder,
  );
  const archiveTarget = selectableFolders.find(
    (f) => f.special_use === 'archive' || f.special_use === 'all',
  );
  const trashTarget = selectableFolders.find((f) => f.special_use === 'trash');
  const currentFolderName =
    folders.find((f) => f.path === detail.summary.folder)?.name ?? detail.summary.folder;

  const primarySender = detail.summary.from[0];
  const senderLabel = formatShortAddress(primarySender);
  const senderAvatarSeed = primarySender?.address || senderLabel;
  const tone = getAvatarTone(senderAvatarSeed);
  const accTone = getAccountTone(accountId, accountColors);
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
      <div className="flex h-12 shrink-0 items-center justify-between gap-2 border-b border-[var(--border)] px-3 md:px-6">
        <div className="flex min-w-0 items-center gap-2">
          {onBack && (
            <button
              type="button"
              onClick={onBack}
              aria-label="返回邮件列表"
              className="inline-flex shrink-0 items-center gap-0.5 rounded-lg border border-[var(--border)] bg-[var(--bg-canvas)] px-2 py-1 text-xs font-medium text-[var(--text-primary)] transition hover:bg-[var(--bg-subtle)] md:hidden"
            >
              <ChevronLeft className="h-3.5 w-3.5" /> 返回
            </button>
          )}

          {hasHtml && (
            <div className="inline-flex shrink-0 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] p-0.5">
              <button
                type="button"
                onClick={() => setViewMode('html')}
                className={`inline-flex items-center gap-1 rounded-md px-2 py-1 text-[11px] font-medium transition ${
                  showHtml
                    ? 'bg-[var(--bg-canvas)] text-[var(--text-primary)] shadow-xs'
                    : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                }`}
              >
                <Code2 className="h-3 w-3" /> <span className="hidden sm:inline">HTML</span>
              </button>
              <button
                type="button"
                onClick={() => setViewMode('text')}
                className={`inline-flex items-center gap-1 rounded-md px-2 py-1 text-[11px] font-medium transition ${
                  !showHtml
                    ? 'bg-[var(--bg-canvas)] text-[var(--text-primary)] shadow-xs'
                    : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                }`}
              >
                <FileText className="h-3 w-3" /> <span className="hidden sm:inline">纯文本</span>
              </button>
            </div>
          )}

          {showHtml && sanitized && sanitized.blockedImageCount > 0 && (
            <div className="hidden min-w-0 items-center gap-2 rounded-lg border border-[var(--draft-border)] bg-[var(--draft-soft)] px-2.5 py-1 text-[11px] text-[var(--draft-text)] sm:inline-flex">
              <ShieldAlert className="h-3.5 w-3.5 shrink-0" />
              <span className="truncate">已拦截 {sanitized.blockedImageCount} 张图</span>
              <button
                type="button"
                onClick={() => setAllowedImageKey(msgKey)}
                className="shrink-0 rounded-md px-1 py-0.5 font-semibold underline decoration-current/40 underline-offset-2 transition hover:bg-black/5"
              >
                显示图片
              </button>
              {senderAddr && (
                <button
                  type="button"
                  onClick={() => onTrustSender(senderAddr)}
                  className="hidden shrink-0 rounded-md px-1 py-0.5 font-medium underline decoration-current/35 underline-offset-2 transition hover:bg-black/5 lg:inline"
                >
                  信任发件人
                </button>
              )}
              <button
                type="button"
                onClick={onOpenSettings}
                className="shrink-0 rounded-md px-1 py-0.5 font-medium opacity-85 transition hover:bg-black/5 hover:opacity-100"
              >
                设置
              </button>
            </div>
          )}
        </div>

        <div className="flex shrink-0 items-center gap-1.5">
          {isDraft && onEditDraft && (
            <button
              type="button"
              onClick={() => onEditDraft(accountId, detail)}
              className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--draft-border)] bg-[var(--draft-soft)] px-2.5 py-1.5 text-xs font-medium text-[var(--draft-text)] transition hover:brightness-95"
            >
              <FileEdit className="h-3.5 w-3.5" /> <span>继续编辑</span>
            </button>
          )}
          <button
            type="button"
            onClick={() => onToggleFlagged(accountId, detail, !flagged)}
            title={flagged ? '取消星标' : '加星标'}
            aria-label={flagged ? '取消星标' : '加星标'}
            aria-pressed={flagged}
            className={`inline-flex items-center justify-center rounded-lg border p-1.5 transition ${
              flagged
                ? 'border-[var(--draft-border)] bg-[var(--draft-soft)] text-amber-500'
                : 'border-[var(--border)] bg-[var(--bg-canvas)] text-[var(--text-secondary)] hover:bg-[var(--bg-subtle)] hover:text-[var(--text-primary)]'
            }`}
          >
            <Star className={`h-3.5 w-3.5 ${flagged ? 'fill-amber-400' : ''}`} />
          </button>
          <button
            type="button"
            onClick={() => onToggleSeen(accountId, detail, !seen)}
            title={seen ? '标为未读' : '标为已读'}
            aria-label={seen ? '标为未读' : '标为已读'}
            className="inline-flex items-center justify-center rounded-lg border border-[var(--border)] bg-[var(--bg-canvas)] p-1.5 text-[var(--text-secondary)] transition hover:bg-[var(--bg-subtle)] hover:text-[var(--text-primary)]"
          >
            {seen ? <Mail className="h-3.5 w-3.5" /> : <MailOpen className="h-3.5 w-3.5" />}
          </button>
          <button
            type="button"
            onClick={() => onReply(accountId, detail)}
            title="回复 (R)"
            className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border)] bg-[var(--bg-canvas)] px-2.5 py-1.5 text-xs font-medium text-[var(--text-primary)] transition hover:bg-[var(--bg-subtle)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--accent)]/40"
          >
            <Reply className="h-3.5 w-3.5 text-[var(--text-secondary)]" />
            <span className="hidden sm:inline">回复</span>
          </button>
          <button
            type="button"
            onClick={() => onForward(accountId, detail)}
            title="转发"
            aria-label="转发邮件"
            className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border)] bg-[var(--bg-canvas)] px-2.5 py-1.5 text-xs font-medium text-[var(--text-primary)] transition hover:bg-[var(--bg-subtle)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--accent)]/40"
          >
            <Forward className="h-3.5 w-3.5 text-[var(--text-secondary)]" />
            <span className="hidden lg:inline">转发</span>
          </button>
          {archiveTarget && (
            <button
              type="button"
              disabled={moving}
              onClick={() => void handleMove(archiveTarget.path)}
              title={`归档到 ${archiveTarget.name}`}
              aria-label="归档邮件"
              className="inline-flex items-center justify-center rounded-lg border border-[var(--border)] bg-[var(--bg-canvas)] p-1.5 text-[var(--text-secondary)] transition hover:bg-[var(--bg-subtle)] hover:text-[var(--text-primary)] disabled:opacity-50"
            >
              <Archive className="h-3.5 w-3.5" />
            </button>
          )}
          {trashTarget && (
            <button
              type="button"
              disabled={moving}
              onClick={() => void handleMove(trashTarget.path)}
              title="移到已删除邮件"
              aria-label="删除邮件"
              className="inline-flex items-center justify-center rounded-lg border border-[var(--border)] bg-[var(--bg-canvas)] p-1.5 text-[var(--text-secondary)] transition hover:border-[var(--danger-border)] hover:bg-[var(--danger-soft)] hover:text-[var(--danger)] disabled:opacity-50"
            >
              <Trash2 className="h-3.5 w-3.5" />
            </button>
          )}
          {selectableFolders.length > 0 && (
            <div className="relative hidden items-center sm:flex">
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
                <option value="">移动到…</option>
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

      {/* 移动端图片拦截提示条 */}
      {showHtml && sanitized && sanitized.blockedImageCount > 0 && (
        <div className="flex shrink-0 items-center justify-between gap-2 border-b border-[var(--draft-border)] bg-[var(--draft-soft)] px-4 py-1.5 text-[11px] text-[var(--draft-text)] sm:hidden">
          <span className="truncate">已拦截 {sanitized.blockedImageCount} 张外链图片</span>
          <div className="flex shrink-0 items-center gap-2">
            <button
              type="button"
              onClick={() => setAllowedImageKey(msgKey)}
              className="font-semibold underline"
            >
              显示
            </button>
            <button type="button" onClick={onOpenSettings} className="font-medium">
              设置
            </button>
          </div>
        </div>
      )}

      {/* 编辑感邮件头 */}
      <div className="shrink-0 border-b border-[var(--border)] px-5 pb-4 pt-5 md:px-8 md:pb-5 md:pt-6">
        <h2 className="text-[18px] font-semibold leading-snug tracking-[-0.015em] text-[var(--text-primary)] md:text-[20px]">
          {detail.summary.subject || '（无主题）'}
        </h2>

        <div className="mt-3.5 flex items-start justify-between gap-4">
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
              <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[var(--text-secondary)]">
                <span className="truncate">
                  收件人：{detail.summary.to.map(formatEmailAddress).join(', ') || '-'}
                </span>
                <button
                  type="button"
                  onClick={() => setShowMeta((v) => !v)}
                  aria-expanded={showMeta}
                  className="inline-flex shrink-0 items-center gap-0.5 rounded px-1 py-0.5 text-[11px] font-medium text-[var(--text-muted)] transition hover:bg-[var(--bg-subtle)] hover:text-[var(--text-primary)]"
                >
                  <Info className="h-3 w-3" /> 详情
                </button>
              </div>
            </div>
          </div>

          <div className="flex shrink-0 flex-col items-end gap-1.5 text-right">
            <span className="tabular-nums text-xs text-[var(--text-secondary)]">
              {formatDateFull(detail.summary.date)}
            </span>
            <div className="flex items-center gap-1.5">
              <span className="rounded-md border border-[var(--border)] bg-[var(--bg-subtle)] px-1.5 py-0.5 text-[10px] font-medium text-[var(--text-secondary)]">
                {currentFolderName}
              </span>
              <span
                className="hidden max-w-[160px] items-center gap-1 rounded-md border px-1.5 py-0.5 text-[10px] font-medium sm:inline-flex"
                style={{
                  backgroundColor: accTone.bg,
                  color: accTone.fg,
                  borderColor: accTone.border,
                }}
              >
                <span
                  className="h-1.5 w-1.5 shrink-0 rounded-full"
                  style={{ backgroundColor: accTone.dot }}
                  aria-hidden="true"
                />
                <span className="truncate">{accountLabel || accountId}</span>
              </span>
            </div>
          </div>
        </div>

        {showMeta && (
          <dl className="mt-3 grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 rounded-xl border border-[var(--border)] bg-[var(--bg-subtle)]/65 px-4 py-3 text-[11.5px]">
            <dt className="text-[var(--text-muted)]">发件人</dt>
            <dd className="break-all text-[var(--text-primary)]">
              {detail.summary.from.map(formatEmailAddress).join(', ') || '-'}
            </dd>
            <dt className="text-[var(--text-muted)]">收件人</dt>
            <dd className="break-all text-[var(--text-primary)]">
              {detail.summary.to.map(formatEmailAddress).join(', ') || '-'}
            </dd>
            {detail.cc.length > 0 && (
              <>
                <dt className="text-[var(--text-muted)]">抄送</dt>
                <dd className="break-all text-[var(--text-primary)]">
                  {detail.cc.map(formatEmailAddress).join(', ')}
                </dd>
              </>
            )}
            <dt className="text-[var(--text-muted)]">所在目录</dt>
            <dd className="font-mono text-[var(--text-secondary)]">
              {currentFolderName} ({detail.summary.folder})
            </dd>
            <dt className="text-[var(--text-muted)]">大小 / UID</dt>
            <dd className="tabular-nums font-mono text-[var(--text-secondary)]">
              {formatBytes(detail.summary.size_bytes)} · UID {detail.summary.uid}
            </dd>
          </dl>
        )}

        {detail.attachments.length > 0 && (
          <div className="mt-3.5 flex flex-wrap gap-2">
            {detail.attachments.map((att) => {
              const dlKey = `${detail.summary.folder}:${detail.summary.uid}:${att.part_id}:download`;
              const pvKey = `${detail.summary.folder}:${detail.summary.uid}:${att.part_id}:preview`;
              const isDownloading = loadingPartKey === dlKey;
              const isPreviewing = loadingPartKey === pvKey;
              const canPreview = isPreviewableAttachment(att);
              return (
                <div
                  key={`${att.part_id}-${att.filename}`}
                  className="inline-flex items-center overflow-hidden rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] text-xs text-[var(--text-primary)]"
                >
                  <button
                    type="button"
                    onClick={() => void handleAttachmentAction(att, 'download')}
                    disabled={isDownloading || isPreviewing}
                    title={`下载附件 ${att.filename}`}
                    className="inline-flex items-center gap-1.5 px-2.5 py-1.5 transition hover:bg-[var(--bg-hover)] disabled:opacity-60"
                  >
                    {isDownloading ? (
                      <Loader2 className="h-3.5 w-3.5 animate-spin text-[var(--accent)]" />
                    ) : (
                      <Paperclip className="h-3.5 w-3.5 text-[var(--text-muted)]" />
                    )}
                    <span className="max-w-[200px] truncate font-medium">{att.filename}</span>
                    <span className="tabular-nums text-[var(--text-muted)]">
                      {formatBytes(att.size_bytes)}
                    </span>
                    <Download className="h-3.5 w-3.5 text-[var(--text-muted)]" />
                  </button>
                  {canPreview && (
                    <button
                      type="button"
                      onClick={() => void handleAttachmentAction(att, 'preview')}
                      disabled={isDownloading || isPreviewing}
                      title={`预览 ${att.filename}`}
                      aria-label={`预览 ${att.filename}`}
                      className="border-l border-[var(--border)] px-2 py-1.5 text-[var(--text-secondary)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)] disabled:opacity-60"
                    >
                      {isPreviewing ? (
                        <Loader2 className="h-3.5 w-3.5 animate-spin text-[var(--accent)]" />
                      ) : (
                        <Eye className="h-3.5 w-3.5" />
                      )}
                    </button>
                  )}
                </div>
              );
            })}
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
        <div className="min-h-0 flex-1 overflow-y-auto px-5 py-6 md:px-8 md:py-7">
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
