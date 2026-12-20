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
  type Folder,
  type MessageDetail,
} from '../types';

interface Props {
  accountId: string;
  detail: MessageDetail | null;
  loading: boolean;
  folders: Folder[];
  isDraft?: boolean;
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
            className="text-sky-400 underline decoration-sky-400/40 underline-offset-2 hover:text-sky-300"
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
        className="my-2 inline-flex items-center gap-1 rounded-md border border-slate-800 bg-slate-900/80 px-2.5 py-1 text-xs text-slate-400 hover:border-slate-700 hover:text-slate-200"
      >
        <ChevronRight className="h-3.5 w-3.5" />
        展开引用内容（{lines.length} 行）
      </button>
    );
  }

  return (
    <div className="my-2 rounded-lg border-l-2 border-slate-700 bg-slate-900/40 py-2 pl-3 pr-2 text-slate-400">
      {shouldCollapseByDefault && (
        <button
          type="button"
          onClick={() => setExpanded(false)}
          className="mb-1 inline-flex items-center gap-1 text-[11px] text-slate-500 hover:text-slate-300"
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
  onReply,
  onEditDraft,
  onMove,
}: Props) {
  const [viewMode, setViewMode] = useState<'html' | 'text'>('html');
  const [moving, setMoving] = useState(false);
  const [allowedImageKey, setAllowedImageKey] = useState<string | null>(null);

  const msgKey = detail ? `${accountId}:${detail.summary.folder}:${detail.summary.uid}` : '';
  const allowImages = Boolean(msgKey && allowedImageKey === msgKey);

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
      <div className="flex h-full items-center justify-center text-sm text-slate-500">
        正在读取邮件...
      </div>
    );
  }

  if (!detail) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3 text-slate-500">
        <MailOpen className="h-10 w-10 stroke-[1.3] text-slate-700" />
        <p className="text-sm">选择左侧一封邮件开始阅读</p>
      </div>
    );
  }

  const hasHtml = Boolean(detail.html_body);
  const showHtml = hasHtml && viewMode === 'html' && sanitized !== null;
  const selectableFolders = folders.filter(
    (f) => f.selectable && f.path !== detail.summary.folder,
  );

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
    <div className="flex h-full flex-col overflow-hidden">
      <div className="shrink-0 border-b border-slate-800 px-6 py-4">
        <div className="flex items-start justify-between gap-4">
          <h2 className="text-lg font-semibold leading-snug text-slate-100">
            {detail.summary.subject || '（无主题）'}
          </h2>
          <div className="flex shrink-0 items-center gap-2">
            {isDraft && onEditDraft && (
              <button
                type="button"
                onClick={() => onEditDraft(accountId, detail)}
                className="flex items-center gap-1.5 rounded-lg bg-amber-500/20 px-3 py-1.5 text-xs font-medium text-amber-200 ring-1 ring-amber-500/40 hover:bg-amber-500/30"
              >
                <FileEdit className="h-3.5 w-3.5" /> 继续编辑 / 发送
              </button>
            )}
            <button
              type="button"
              onClick={() => onReply(accountId, detail)}
              className="flex items-center gap-1.5 rounded-lg bg-sky-500/15 px-3 py-1.5 text-xs font-medium text-sky-300 ring-1 ring-sky-500/30 hover:bg-sky-500/25"
            >
              <Reply className="h-3.5 w-3.5" /> 回复
            </button>
            {selectableFolders.length > 0 && (
              <div className="relative flex items-center">
                <FolderInput className="pointer-events-none absolute left-2.5 h-3.5 w-3.5 text-slate-400" />
                <select
                  disabled={moving}
                  defaultValue=""
                  onChange={(e) => {
                    const val = e.target.value;
                    e.target.value = '';
                    void handleMove(val);
                  }}
                  className="appearance-none rounded-lg border border-slate-700 bg-slate-900 py-1.5 pl-8 pr-3 text-xs text-slate-200 outline-none hover:border-slate-500 disabled:opacity-50"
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

        <div className="mt-3 space-y-1 text-xs text-slate-400">
          <div className="flex flex-wrap items-center gap-x-4 gap-y-1">
            <span>
              <strong className="font-medium text-slate-300">发件人：</strong>
              {detail.summary.from.map(formatEmailAddress).join(', ') || '-'}
            </span>
            <span className="text-slate-500">{formatDateFull(detail.summary.date)}</span>
            <span className="rounded bg-slate-800 px-1.5 py-0.5 font-mono text-[10px] text-sky-300">
              {accountId}
            </span>
            <span className="rounded bg-slate-800 px-1.5 py-0.5 font-mono text-[10px] text-slate-400">
              UID {detail.summary.uid}
            </span>
          </div>
          <div>
            <strong className="font-medium text-slate-300">收件人：</strong>
            {detail.summary.to.map(formatEmailAddress).join(', ') || '-'}
          </div>
          {detail.cc.length > 0 && (
            <div>
              <strong className="font-medium text-slate-300">抄送：</strong>
              {detail.cc.map(formatEmailAddress).join(', ')}
            </div>
          )}
        </div>

        {detail.attachments.length > 0 && (
          <div className="mt-3 flex flex-wrap gap-2">
            {detail.attachments.map((att) => (
              <span
                key={`${att.part_id}-${att.filename}`}
                className="inline-flex items-center gap-1.5 rounded-lg bg-slate-800/80 px-2.5 py-1 text-xs text-slate-300 ring-1 ring-slate-700"
              >
                <Paperclip className="h-3 w-3 text-slate-400" />
                <span>{att.filename}</span>
                <span className="text-slate-500">{formatBytes(att.size_bytes)}</span>
              </span>
            ))}
          </div>
        )}

        <div className="mt-3 flex flex-wrap items-center gap-3">
          {hasHtml && (
            <div className="inline-flex rounded-lg bg-slate-900 p-0.5 ring-1 ring-slate-800">
              <button
                type="button"
                onClick={() => setViewMode('html')}
                className={`flex items-center gap-1 rounded-md px-2.5 py-1 text-[11px] font-medium transition ${
                  showHtml ? 'bg-slate-800 text-slate-100' : 'text-slate-400 hover:text-slate-200'
                }`}
              >
                <Code2 className="h-3 w-3" /> HTML
              </button>
              <button
                type="button"
                onClick={() => setViewMode('text')}
                className={`flex items-center gap-1 rounded-md px-2.5 py-1 text-[11px] font-medium transition ${
                  !showHtml ? 'bg-slate-800 text-slate-100' : 'text-slate-400 hover:text-slate-200'
                }`}
              >
                <FileText className="h-3 w-3" /> 纯文本
              </button>
            </div>
          )}

          {showHtml && sanitized && sanitized.blockedImageCount > 0 && (
            <div className="inline-flex items-center gap-2 rounded-lg bg-amber-500/10 px-2.5 py-1 text-[11px] text-amber-300 ring-1 ring-amber-500/25">
              <ShieldAlert className="h-3.5 w-3.5 shrink-0" />
              <span>已拦截 {sanitized.blockedImageCount} 张外链图片（防追踪像素）</span>
              <button
                type="button"
                onClick={() => setAllowedImageKey(msgKey)}
                className="rounded bg-amber-500/20 px-2 py-0.5 font-medium text-amber-200 hover:bg-amber-500/30"
              >
                显示图片
              </button>
            </div>
          )}
        </div>
      </div>

      {showHtml && sanitized ? (
        <div className="min-h-0 flex-1 overflow-hidden bg-white">
          <iframe
            title="email-html"
            sandbox="allow-popups allow-popups-to-escape-sandbox"
            srcDoc={sanitized.htmlDoc}
            className="h-full w-full border-0 bg-white"
          />
        </div>
      ) : (
        <div className="min-h-0 flex-1 overflow-y-auto p-6">
          {plainBlocks.length === 0 ? (
            <div className="text-sm text-slate-500">（此邮件无纯文本正文）</div>
          ) : (
            <div className="max-w-3xl space-y-1 text-sm leading-7 text-slate-200">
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
