import { useState } from 'react';
import { Code2, FileText, FolderInput, MailOpen, Paperclip, Reply } from 'lucide-react';
import {
  formatBytes,
  formatDateFull,
  formatEmailAddress,
  type Folder,
  type MessageDetail,
} from '../types';

interface Props {
  detail: MessageDetail | null;
  loading: boolean;
  folders: Folder[];
  onReply: (detail: MessageDetail) => void;
  onMove: (detail: MessageDetail, targetFolder: string) => Promise<void>;
}

export function MessagePane({ detail, loading, folders, onReply, onMove }: Props) {
  const [viewMode, setViewMode] = useState<'html' | 'text'>('html');
  const [moving, setMoving] = useState(false);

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
  const showHtml = hasHtml && viewMode === 'html';
  const selectableFolders = folders.filter(
    (f) => f.selectable && f.path !== detail.summary.folder,
  );

  const handleMove = async (target: string) => {
    if (!target) return;
    setMoving(true);
    try {
      await onMove(detail, target);
    } finally {
      setMoving(false);
    }
  };

  return (
    <div className="flex h-full flex-col overflow-hidden">
      <div className="border-b border-slate-800 px-6 py-4">
        <div className="flex items-start justify-between gap-4">
          <h2 className="text-lg font-semibold leading-snug text-slate-100">
            {detail.summary.subject || '（无主题）'}
          </h2>
          <div className="flex shrink-0 items-center gap-2">
            <button
              type="button"
              onClick={() => onReply(detail)}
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

        {hasHtml && (
          <div className="mt-3 inline-flex rounded-lg bg-slate-900 p-0.5 ring-1 ring-slate-800">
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
      </div>

      <div className="flex-1 overflow-y-auto p-6">
        {showHtml && detail.html_body ? (
          <iframe
            title="email-html"
            sandbox=""
            srcDoc={detail.html_body}
            className="h-full min-h-[480px] w-full rounded-xl border border-slate-800 bg-white"
          />
        ) : (
          <pre className="whitespace-pre-wrap break-words font-sans text-sm leading-7 text-slate-200">
            {detail.text_body || '（此邮件无纯文本正文）'}
          </pre>
        )}
      </div>
    </div>
  );
}
