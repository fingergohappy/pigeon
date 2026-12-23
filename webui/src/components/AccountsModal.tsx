import { useId, useState } from 'react';
import {
  ChevronDown,
  ChevronRight,
  ExternalLink,
  Eye,
  EyeOff,
  MailPlus,
  Pencil,
  Trash2,
  X,
} from 'lucide-react';
import type { AccountRuntimeStatus, AccountSummary, ProtocolKind } from '../types';
import {
  ACCOUNT_COLOR_OPTIONS,
  getAccountLabel,
  getAccountTone,
  getAvatarTone,
  getInitials,
  type AccountColorKey,
} from '../ui';
import { ModalDialog } from './ModalDialog';

interface Props {
  accounts: AccountSummary[];
  statuses: AccountRuntimeStatus[];
  accountColors: Record<string, AccountColorKey>;
  accountLabels: Record<string, string>;
  initialPreset?: string;
  onChangeAccountColor: (accountId: string, color: AccountColorKey) => void;
  onChangeAccountLabel: (accountId: string, label: string) => void;
  onUpsert: (params: Record<string, unknown>) => Promise<void>;
  onDelete: (accountId: string) => Promise<void>;
  onClose: () => void;
}

interface Preset {
  key: string;
  label: string;
  protocol: ProtocolKind;
  imapHost: string;
  imapPort: number;
  imapTls: boolean;
  smtpHost: string;
  smtpPort: number;
  smtpSecurity: 'implicit_tls' | 'start_tls' | 'plaintext';
  jmapUrl: string;
  secretLabel: string;
  secretHint: string;
  helpUrl?: string;
  helpText?: string;
}

const PRESETS: Preset[] = [
  {
    key: 'gmail',
    label: 'Gmail',
    protocol: 'imap_smtp',
    imapHost: 'imap.gmail.com',
    imapPort: 993,
    imapTls: true,
    smtpHost: 'smtp.gmail.com',
    smtpPort: 465,
    smtpSecurity: 'implicit_tls',
    jmapUrl: '',
    secretLabel: '应用专用密码（16 位）',
    secretHint: '需先开启 Google 两步验证，再生成一个应用专用密码（不是登录密码）。',
    helpUrl: 'https://myaccount.google.com/apppasswords',
    helpText: '前往生成',
  },
  {
    key: 'qq',
    label: 'QQ 邮箱',
    protocol: 'imap_smtp',
    imapHost: 'imap.qq.com',
    imapPort: 993,
    imapTls: true,
    smtpHost: 'smtp.qq.com',
    smtpPort: 465,
    smtpSecurity: 'implicit_tls',
    jmapUrl: '',
    secretLabel: 'IMAP 授权码（16 位）',
    secretHint: '在 QQ 邮箱网页版 → 设置 → 账户 → 开启 IMAP 服务后生成授权码。',
  },
  {
    key: '163',
    label: '网易 163',
    protocol: 'imap_smtp',
    imapHost: 'imap.163.com',
    imapPort: 993,
    imapTls: true,
    smtpHost: 'smtp.163.com',
    smtpPort: 465,
    smtpSecurity: 'implicit_tls',
    jmapUrl: '',
    secretLabel: '客户端授权密码',
    secretHint: '在网易邮箱网页版 → 设置 → POP3/SMTP/IMAP → 开启 IMAP 并生成授权密码。',
  },
  {
    key: 'outlook',
    label: 'Outlook',
    protocol: 'imap_smtp',
    imapHost: 'outlook.office365.com',
    imapPort: 993,
    imapTls: true,
    smtpHost: 'smtp.office365.com',
    smtpPort: 587,
    smtpSecurity: 'start_tls',
    jmapUrl: '',
    secretLabel: '应用密码或账号密码',
    secretHint: '如果开启了两步验证，请在 Microsoft 账户安全设置里生成应用密码。',
  },
  {
    key: 'fastmail',
    label: 'Fastmail',
    protocol: 'jmap',
    imapHost: '',
    imapPort: 993,
    imapTls: true,
    smtpHost: '',
    smtpPort: 465,
    smtpSecurity: 'implicit_tls',
    jmapUrl: 'https://api.fastmail.com',
    secretLabel: 'API Token',
    secretHint: '在 Fastmail → Settings → Privacy & Security → Integrations 生成 Token。',
  },
  {
    key: 'custom',
    label: '其他邮箱',
    protocol: 'imap_smtp',
    imapHost: '',
    imapPort: 993,
    imapTls: true,
    smtpHost: '',
    smtpPort: 465,
    smtpSecurity: 'implicit_tls',
    jmapUrl: '',
    secretLabel: '密码 / 授权码',
    secretHint: '请在下方「高级设置」中填写你的 IMAP / SMTP 服务器地址与端口。',
  },
];

function detectPresetByEmail(addr: string): string | null {
  const lower = addr.trim().toLowerCase();
  const at = lower.indexOf('@');
  if (at < 0) return null;
  const domain = lower.slice(at + 1);
  if (domain === 'gmail.com' || domain === 'googlemail.com') return 'gmail';
  if (domain === 'qq.com' || domain === 'foxmail.com') return 'qq';
  if (domain === '163.com' || domain === '126.com' || domain === 'yeah.net') return '163';
  if (
    domain === 'outlook.com' ||
    domain === 'hotmail.com' ||
    domain === 'live.com' ||
    domain === 'msn.com'
  ) {
    return 'outlook';
  }
  if (domain === 'fastmail.com' || domain === 'fastmail.fm') return 'fastmail';
  return null;
}

function generateAccountId(emailAddr: string, existing: AccountSummary[]): string {
  const [localRaw = 'mail', domainRaw = ''] = emailAddr.trim().toLowerCase().split('@');
  const domainBase = domainRaw.split('.')[0] ?? '';
  const sanitize = (s: string) => s.replace(/[^a-z0-9_-]+/g, '-').replace(/^-+|-+$/g, '');
  const local = sanitize(localRaw);
  const dom = sanitize(domainBase);
  const base = (dom ? `${local}-${dom}` : local || 'mailbox').slice(0, 28);
  const used = new Set(existing.map((a) => a.id));
  if (!used.has(base)) return base;
  for (let i = 2; i < 100; i++) {
    const candidate = `${base}-${i}`;
    if (!used.has(candidate)) return candidate;
  }
  return `${base}-${Date.now().toString(36).slice(-4)}`;
}

function statusLabel(state: string): { text: string; dot: string } {
  switch (state) {
    case 'idle':
      return { text: '已连接', dot: 'bg-emerald-500' };
    case 'connecting':
      return { text: '连接中', dot: 'bg-blue-500 animate-pulse' };
    case 'syncing':
      return { text: '同步中', dot: 'bg-blue-500 animate-pulse' };
    case 'error':
      return { text: '连接异常', dot: 'bg-rose-500' };
    default:
      return { text: '未连接', dot: 'bg-stone-400' };
  }
}

const INPUT_CLS =
  'w-full rounded-lg border border-[var(--border)] bg-[var(--bg-canvas)] px-3 py-2 text-xs text-[var(--text-primary)] outline-none transition placeholder:text-[var(--text-muted)] focus:border-[var(--accent)] focus:ring-2 focus:ring-[var(--accent)]/15';

export function AccountsModal({
  accounts,
  statuses,
  accountColors,
  accountLabels,
  initialPreset = 'gmail',
  onChangeAccountColor,
  onChangeAccountLabel,
  onUpsert,
  onDelete,
  onClose,
}: Props) {
  const titleId = useId();
  const idInputId = useId();
  const nameInputId = useId();
  const addrInputId = useId();
  const nickInputId = useId();
  const imapHostId = useId();
  const imapPortId = useId();
  const smtpHostId = useId();
  const smtpPortId = useId();
  const smtpSecId = useId();
  const jmapUrlId = useId();
  const secretId = useId();

  const resolvedInitPreset =
    PRESETS.find((p) => p.key === initialPreset) ?? PRESETS[0];

  const [presetKey, setPresetKey] = useState(resolvedInitPreset.key);
  const [presetTouched, setPresetTouched] = useState(initialPreset !== 'gmail');
  const [showAdvanced, setShowAdvanced] = useState(resolvedInitPreset.key === 'custom');
  const [showSecret, setShowSecret] = useState(false);

  const [id, setId] = useState('');
  const [displayName, setDisplayName] = useState('');
  const [emailName, setEmailName] = useState('');
  const [emailAddr, setEmailAddr] = useState('');
  const [protocol, setProtocol] = useState<ProtocolKind>(resolvedInitPreset.protocol);
  const [imapHost, setImapHost] = useState(resolvedInitPreset.imapHost);
  const [imapPort, setImapPort] = useState(String(resolvedInitPreset.imapPort));
  const [imapTls, setImapTls] = useState(resolvedInitPreset.imapTls);
  const [smtpHost, setSmtpHost] = useState(resolvedInitPreset.smtpHost);
  const [smtpPort, setSmtpPort] = useState(String(resolvedInitPreset.smtpPort));
  const [smtpSecurity, setSmtpSecurity] = useState<'implicit_tls' | 'start_tls' | 'plaintext'>(
    resolvedInitPreset.smtpSecurity,
  );
  const [jmapUrl, setJmapUrl] = useState(resolvedInitPreset.jmapUrl);
  const [secret, setSecret] = useState('');
  const [selectedColor, setSelectedColor] = useState<AccountColorKey | null>(null);
  const [syncOnStart, setSyncOnStart] = useState(true);
  const [busy, setBusy] = useState(false);
  const [deletingId, setDeletingId] = useState<string | null>(null);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [editingAccId, setEditingAccId] = useState<string | null>(null);
  const [renamingId, setRenamingId] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [success, setSuccess] = useState<string | null>(null);

  const activePreset = PRESETS.find((p) => p.key === presetKey) ?? PRESETS[0];
  const isEditing = Boolean(editingAccId);

  const applyPreset = (key: string, manual = false) => {
    setPresetKey(key);
    if (manual) setPresetTouched(true);
    const p = PRESETS.find((item) => item.key === key);
    if (!p) return;
    setProtocol(p.protocol);
    setImapHost(p.imapHost);
    setImapPort(String(p.imapPort));
    setImapTls(p.imapTls);
    setSmtpHost(p.smtpHost);
    setSmtpPort(String(p.smtpPort));
    setSmtpSecurity(p.smtpSecurity);
    setJmapUrl(p.jmapUrl);
    if (key === 'custom') setShowAdvanced(true);
  };

  const resetToNew = () => {
    setEditingAccId(null);
    setPresetTouched(false);
    setId('');
    setDisplayName('');
    setEmailName('');
    setEmailAddr('');
    setSecret('');
    setSelectedColor(null);
    setShowSecret(false);
    setShowAdvanced(false);
    setError(null);
    setSuccess(null);
    applyPreset('gmail');
  };

  const selectAccountForEdit = (acc: AccountSummary) => {
    setEditingAccId(acc.id);
    setPresetTouched(true);
    setId(acc.id);
    setDisplayName(getAccountLabel(acc, accountLabels));
    setEmailAddr(acc.email.address);
    setEmailName(acc.email.name ?? '');
    setProtocol(acc.protocol);
    setSecret('');
    setSelectedColor(getAccountTone(acc.id, accountColors).key);
    setShowSecret(false);
    setError(null);
    setSuccess(null);

    if (acc.protocol === 'jmap') {
      applyPreset('fastmail');
      setShowAdvanced(false);
    } else {
      const detected = detectPresetByEmail(acc.email.address);
      if (detected) {
        applyPreset(detected);
        setShowAdvanced(false);
      } else {
        applyPreset('custom');
        setShowAdvanced(true);
      }
    }
  };

  const handleEmailChange = (val: string) => {
    setEmailAddr(val);
    if (!editingAccId && !presetTouched) {
      const detected = detectPresetByEmail(val);
      if (detected && detected !== presetKey) {
        applyPreset(detected);
      }
    }
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setError(null);
    setSuccess(null);
    const cleanAddr = emailAddr.trim();
    if (!cleanAddr || !cleanAddr.includes('@')) {
      return setError('请填写有效的邮箱地址');
    }
    if (protocol === 'imap_smtp' && !imapHost.trim()) {
      setShowAdvanced(true);
      return setError('请在高级设置中填写 IMAP 服务器地址');
    }
    if (protocol === 'jmap' && !jmapUrl.trim()) {
      setShowAdvanced(true);
      return setError('请在高级设置中填写 JMAP 服务地址');
    }

    const cleanId = editingAccId || id.trim() || generateAccountId(cleanAddr, accounts);
    const exists = accounts.some((a) => a.id === cleanId);
    if (!exists && !secret.trim()) {
      return setError(`请填写${activePreset.secretLabel}`);
    }

    const cleanDisplayName =
      displayName.trim() || cleanAddr.split('@')[0] || cleanId;

    setBusy(true);
    try {
      await onUpsert({
        id: cleanId,
        display_name: cleanDisplayName,
        email: {
          name: emailName.trim() || null,
          address: cleanAddr,
        },
        protocol,
        imap_host: protocol === 'imap_smtp' ? imapHost.trim() : null,
        imap_port: protocol === 'imap_smtp' ? Number(imapPort) || 993 : null,
        imap_tls: protocol === 'imap_smtp' ? imapTls : null,
        smtp_host: protocol === 'imap_smtp' && smtpHost.trim() ? smtpHost.trim() : null,
        smtp_port: protocol === 'imap_smtp' && smtpHost.trim() ? Number(smtpPort) || 465 : null,
        smtp_security: protocol === 'imap_smtp' && smtpHost.trim() ? smtpSecurity : null,
        jmap_server_url: protocol === 'jmap' ? jmapUrl.trim() : null,
        secret: secret.trim() || null,
        sync_on_start: syncOnStart,
      });
      if (selectedColor) {
        onChangeAccountColor(cleanId, selectedColor);
      }
      if (displayName.trim()) {
        onChangeAccountLabel(cleanId, displayName.trim());
      }
      setSuccess(`${cleanDisplayName} 已保存并连接`);
      setEditingAccId(null);
      setPresetTouched(false);
      setId('');
      setDisplayName('');
      setEmailName('');
      setEmailAddr('');
      setSecret('');
      setSelectedColor(null);
      setShowSecret(false);
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  };

  const handleConfirmDelete = async (accId: string) => {
    setDeletingId(accId);
    setError(null);
    setSuccess(null);
    try {
      await onDelete(accId);
      setConfirmDeleteId(null);
      if (editingAccId === accId) resetToNew();
      setSuccess('已移除该邮箱');
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setDeletingId(null);
    }
  };

  const serverSummary =
    protocol === 'jmap'
      ? jmapUrl || '未填写服务地址'
      : imapHost
        ? `已自动配置 ${imapHost}:${imapPort}${smtpHost ? ` · ${smtpHost}:${smtpPort}` : ''}`
        : '请展开填写服务器地址';

  return (
    <ModalDialog open onClose={onClose} labelledBy={titleId} maxWidthClass="max-w-3xl">
      <div className="flex max-h-[88vh] flex-col">
        <div className="flex items-center justify-between border-b border-[var(--border)] px-6 py-4">
          <div className="flex items-center gap-3">
            <div className="flex h-8 w-8 items-center justify-center rounded-lg bg-[var(--accent-soft)] text-[var(--accent-text)]">
              <MailPlus className="h-4 w-4" />
            </div>
            <div>
              <h2 id={titleId} className="text-sm font-semibold text-[var(--text-primary)]">
                邮箱账号
              </h2>
              <p className="text-[11px] text-[var(--text-muted)]">填写邮箱和授权码即可接入，保存后立即生效</p>
            </div>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label="关闭窗口"
            className="rounded-lg p-1.5 text-[var(--text-muted)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="grid min-h-0 flex-1 grid-cols-1 overflow-y-auto md:grid-cols-5">
          {/* 左：已接入账号 */}
          <div className="border-b border-[var(--border)] bg-[var(--bg-rail)] p-5 md:col-span-2 md:border-b-0 md:border-r">
            <div className="mb-3 flex items-center justify-between">
              <span className="text-[11px] font-medium text-[var(--text-muted)]">已接入邮箱</span>
              <span className="tabular-nums rounded-full bg-[var(--bg-hover)] px-2 py-0.5 text-[10px] font-medium text-[var(--text-secondary)]">
                {accounts.length}
              </span>
            </div>

            <div className="space-y-2">
              {accounts.map((acc) => {
                const st = statuses.find((s) => s.account === acc.id);
                const info = statusLabel(st?.state ?? 'disconnected');
                const tone = getAvatarTone(acc.email.address);
                const accTone = getAccountTone(acc.id, accountColors);
                const accLabel = getAccountLabel(acc, accountLabels);
                const isConfirming = confirmDeleteId === acc.id;
                const isSelected = editingAccId === acc.id;
                const isRenaming = renamingId === acc.id;

                return (
                  <div
                    key={acc.id}
                    className={`rounded-xl border bg-[var(--bg-canvas)] p-3 transition ${
                      isSelected
                        ? 'border-[var(--accent)] ring-1 ring-[var(--accent)]/25'
                        : 'border-[var(--border)] hover:border-[var(--border-strong)]'
                    }`}
                  >
                    <div className="flex items-start gap-2">
                      <button
                        type="button"
                        onClick={() => selectAccountForEdit(acc)}
                        className="flex min-w-0 flex-1 items-start gap-2.5 text-left"
                      >
                        <div
                          className="mt-0.5 flex h-8 w-8 shrink-0 items-center justify-center rounded-full text-xs font-semibold"
                          style={{ backgroundColor: tone.bg, color: tone.fg }}
                          aria-hidden="true"
                        >
                          {getInitials(accLabel)}
                        </div>
                        <div className="min-w-0 flex-1">
                          {isRenaming ? (
                            <input
                              type="text"
                              autoFocus
                              value={renameDraft}
                              placeholder={acc.display_name || acc.id}
                              aria-label={`编辑 ${acc.email.address} 显示名称`}
                              onClick={(e) => e.stopPropagation()}
                              onChange={(e) => setRenameDraft(e.target.value)}
                              onBlur={() => {
                                onChangeAccountLabel(acc.id, renameDraft);
                                if (editingAccId === acc.id) {
                                  setDisplayName(
                                    renameDraft.trim() || acc.display_name || acc.id,
                                  );
                                }
                                setRenamingId(null);
                              }}
                              onKeyDown={(e) => {
                                if (e.key === 'Enter') {
                                  e.preventDefault();
                                  e.currentTarget.blur();
                                } else if (e.key === 'Escape') {
                                  e.preventDefault();
                                  e.stopPropagation();
                                  setRenamingId(null);
                                }
                              }}
                              className="w-full rounded-md border border-[var(--accent)] bg-[var(--bg-canvas)] px-1.5 py-0.5 text-[13px] font-medium text-[var(--text-primary)] outline-none ring-2 ring-[var(--accent)]/15"
                            />
                          ) : (
                            <div className="flex items-center gap-1.5">
                              <span
                                className="h-2 w-2 shrink-0 rounded-full"
                                style={{ backgroundColor: accTone.dot }}
                                aria-hidden="true"
                              />
                              <span className="truncate text-[13px] font-medium text-[var(--text-primary)]">
                                {accLabel}
                              </span>
                            </div>
                          )}
                          <div className="mt-0.5 truncate text-[11px] text-[var(--text-secondary)]">
                            {acc.email.address}
                          </div>
                          <div className="mt-1 flex min-w-0 items-center gap-1.5 text-[11px] text-[var(--text-muted)]">
                            <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${info.dot}`} />
                            <span className="shrink-0 whitespace-nowrap">{info.text}</span>
                            {st?.last_error && (
                              <span
                                title={st.last_error}
                                className="min-w-0 truncate text-[var(--danger)]"
                              >
                                ({st.last_error})
                              </span>
                            )}
                          </div>
                        </div>
                      </button>
                      {!isConfirming && (
                        <div className="flex shrink-0 items-center gap-0.5">
                          <button
                            type="button"
                            title="重命名"
                            aria-label={`重命名 ${accLabel}`}
                            onClick={(e) => {
                              e.stopPropagation();
                              setRenamingId(acc.id);
                              setRenameDraft(accLabel);
                            }}
                            className="shrink-0 rounded-lg p-1.5 text-[var(--text-muted)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                          >
                            <Pencil className="h-3.5 w-3.5" />
                          </button>
                          <button
                            type="button"
                            onClick={(e) => {
                              e.stopPropagation();
                              setConfirmDeleteId(acc.id);
                            }}
                            aria-label={`移除邮箱 ${accLabel}`}
                            className="shrink-0 rounded-lg p-1.5 text-[var(--text-muted)] transition hover:bg-[var(--danger-soft)] hover:text-[var(--danger)]"
                          >
                            <Trash2 className="h-3.5 w-3.5" />
                          </button>
                        </div>
                      )}
                    </div>

                    {isConfirming && (
                      <div className="mt-2.5 flex items-center justify-between gap-2 rounded-lg border border-[var(--danger-border)] bg-[var(--danger-soft)] px-2.5 py-2 text-[11px]">
                        <span className="text-[var(--danger)]">确定移除此邮箱？</span>
                        <div className="flex shrink-0 gap-1.5">
                          <button
                            type="button"
                            onClick={() => setConfirmDeleteId(null)}
                            className="rounded px-2 py-0.5 font-medium text-[var(--text-secondary)] hover:bg-black/5"
                          >
                            取消
                          </button>
                          <button
                            type="button"
                            disabled={deletingId === acc.id}
                            onClick={() => void handleConfirmDelete(acc.id)}
                            className="rounded bg-[var(--danger)] px-2 py-0.5 font-medium text-white hover:brightness-95 disabled:opacity-50"
                          >
                            {deletingId === acc.id ? '移除中…' : '移除'}
                          </button>
                        </div>
                      </div>
                    )}

                    <div className="mt-2.5 flex items-center justify-between gap-2 border-t border-[var(--border)]/60 pt-2">
                      <span className="shrink-0 text-[10px] text-[var(--text-muted)]">卡片颜色</span>
                      <div
                        className="flex items-center gap-1.5"
                        role="group"
                        aria-label={`${accLabel} 卡片颜色`}
                      >
                        {ACCOUNT_COLOR_OPTIONS.map((opt) => {
                          const activeColor = accTone.key === opt.key;
                          return (
                            <button
                              key={opt.key}
                              type="button"
                              title={opt.label}
                              aria-label={`设置 ${accLabel} 颜色为${opt.label}`}
                              aria-pressed={activeColor}
                              onClick={(e) => {
                                e.stopPropagation();
                                onChangeAccountColor(acc.id, opt.key);
                                if (editingAccId === acc.id) {
                                  setSelectedColor(opt.key);
                                }
                              }}
                              className={`h-3.5 w-3.5 cursor-pointer rounded-full transition ${
                                activeColor
                                  ? 'scale-110 ring-2 ring-[var(--text-primary)]/70 ring-offset-1 ring-offset-[var(--bg-canvas)]'
                                  : 'opacity-75 hover:scale-110 hover:opacity-100'
                              }`}
                              style={{ backgroundColor: opt.dot }}
                            />
                          );
                        })}
                      </div>
                    </div>
                  </div>
                );
              })}

              {accounts.length === 0 && (
                <div className="rounded-xl border border-dashed border-[var(--border-strong)] p-5 text-center text-xs text-[var(--text-muted)]">
                  还没有添加邮箱，在右侧输入地址和密码即可开始
                </div>
              )}
            </div>
          </div>

          {/* 右：极简 2 步表单 + 可折叠高级设置 */}
          <form onSubmit={handleSubmit} className="space-y-4 p-6 md:col-span-3">
            {editingAccId && (
              <div className="flex items-center justify-between gap-2 rounded-lg border border-[var(--accent)]/25 bg-[var(--accent-soft)] px-3 py-2 text-xs text-[var(--accent-text)]">
                <span className="truncate">
                  正在编辑：<strong>{displayName || editingAccId}</strong>
                </span>
                <button
                  type="button"
                  onClick={resetToNew}
                  className="shrink-0 rounded px-2 py-0.5 font-medium hover:bg-black/5"
                >
                  改为新增
                </button>
              </div>
            )}

            <div>
              <div className="mb-2 text-xs font-medium text-[var(--text-secondary)]">选择邮箱类型</div>
              <div className="flex flex-wrap gap-1.5">
                {PRESETS.map((p) => (
                  <button
                    key={p.key}
                    type="button"
                    onClick={() => applyPreset(p.key, true)}
                    className={`rounded-lg border px-2.5 py-1 text-[11px] font-medium transition ${
                      presetKey === p.key
                        ? 'border-[var(--accent)]/35 bg-[var(--accent-soft)] text-[var(--accent-text)]'
                        : 'border-[var(--border)] bg-[var(--bg-subtle)] text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
                    }`}
                  >
                    {p.label}
                  </button>
                ))}
              </div>
            </div>

            <div>
              <label
                htmlFor={addrInputId}
                className="mb-1.5 block text-xs font-medium text-[var(--text-secondary)]"
              >
                邮箱地址
              </label>
              <input
                id={addrInputId}
                type="email"
                autoFocus={!isEditing}
                value={emailAddr}
                onChange={(e) => handleEmailChange(e.target.value)}
                placeholder="alice@gmail.com"
                className={INPUT_CLS}
              />
            </div>

            <div>
              <label
                htmlFor={nameInputId}
                className="mb-1.5 block text-xs font-medium text-[var(--text-secondary)]"
              >
                显示名称（可选）
              </label>
              <input
                id={nameInputId}
                value={displayName}
                onChange={(e) => setDisplayName(e.target.value)}
                placeholder="例如：工作邮箱、个人 Gmail"
                className={INPUT_CLS}
              />
            </div>

            <div>
              <div className="mb-1.5 flex items-center justify-between gap-2">
                <label
                  htmlFor={secretId}
                  className="text-xs font-medium text-[var(--text-secondary)]"
                >
                  {activePreset.secretLabel}
                </label>
                {activePreset.helpUrl && (
                  <a
                    href={activePreset.helpUrl}
                    target="_blank"
                    rel="noopener noreferrer"
                    className="inline-flex items-center gap-1 text-[11px] font-medium text-[var(--accent-text)] hover:underline"
                  >
                    <span>{activePreset.helpText ?? '获取教程'}</span>
                    <ExternalLink className="h-3 w-3" />
                  </a>
                )}
              </div>
              <div className="relative">
                <input
                  id={secretId}
                  type={showSecret ? 'text' : 'password'}
                  value={secret}
                  onChange={(e) => setSecret(e.target.value)}
                  placeholder={
                    isEditing
                      ? '留空保留原密码'
                      : '粘贴应用密码或授权码（仅保存在你的服务端）'
                  }
                  className={`${INPUT_CLS} pr-9 font-mono`}
                />
                <button
                  type="button"
                  onClick={() => setShowSecret((v) => !v)}
                  aria-label={showSecret ? '隐藏密码' : '显示密码'}
                  className="absolute right-2 top-1/2 -translate-y-1/2 rounded p-1 text-[var(--text-muted)] transition hover:text-[var(--text-primary)]"
                >
                  {showSecret ? <EyeOff className="h-3.5 w-3.5" /> : <Eye className="h-3.5 w-3.5" />}
                </button>
              </div>
              <p className="mt-1.5 text-[11px] leading-relaxed text-[var(--text-muted)]">
                {activePreset.secretHint}
              </p>
            </div>

            <div>
              <div className="mb-1.5 flex items-center justify-between gap-2">
                <span className="text-xs font-medium text-[var(--text-secondary)]">
                  卡片颜色
                </span>
                <span className="text-[11px] text-[var(--text-muted)]">
                  {selectedColor
                    ? ACCOUNT_COLOR_OPTIONS.find((o) => o.key === selectedColor)?.label
                    : '自动分配'}
                </span>
              </div>
              <div className="flex flex-wrap items-center gap-2" role="group" aria-label="选择邮箱卡片颜色">
                {ACCOUNT_COLOR_OPTIONS.map((opt) => {
                  const activeColor = selectedColor === opt.key;
                  return (
                    <button
                      key={opt.key}
                      type="button"
                      title={opt.label}
                      aria-label={`卡片颜色：${opt.label}`}
                      aria-pressed={activeColor}
                      onClick={() =>
                        setSelectedColor((prev) => (prev === opt.key ? null : opt.key))
                      }
                      className={`h-5 w-5 cursor-pointer rounded-full transition ${
                        activeColor
                          ? 'scale-110 ring-2 ring-[var(--text-primary)]/70 ring-offset-2 ring-offset-[var(--bg-elevated)]'
                          : 'opacity-80 hover:scale-110 hover:opacity-100'
                      }`}
                      style={{ backgroundColor: opt.dot }}
                    />
                  );
                })}
              </div>
            </div>

            {/* 可折叠高级设置 */}
            <div className="rounded-xl border border-[var(--border)] bg-[var(--bg-subtle)]/45">
              <button
                type="button"
                aria-expanded={showAdvanced}
                onClick={() => setShowAdvanced((v) => !v)}
                className="flex w-full items-center justify-between gap-2 px-3.5 py-2.5 text-left text-xs transition hover:bg-[var(--bg-subtle)]"
              >
                <span className="inline-flex items-center gap-1.5 font-medium text-[var(--text-secondary)]">
                  {showAdvanced ? (
                    <ChevronDown className="h-3.5 w-3.5" />
                  ) : (
                    <ChevronRight className="h-3.5 w-3.5" />
                  )}
                  高级设置（服务器与发件人昵称）
                </span>
                {!showAdvanced && (
                  <span className="truncate font-mono text-[10px] text-[var(--text-muted)]">
                    {serverSummary}
                  </span>
                )}
              </button>

              {showAdvanced && (
                <div className="space-y-3 border-t border-[var(--border)] px-3.5 pb-3.5 pt-3">
                  <div className="grid grid-cols-2 gap-3">
                    <div>
                      <label
                        htmlFor={nickInputId}
                        className="mb-1 block text-xs font-medium text-[var(--text-secondary)]"
                      >
                        发件人昵称
                      </label>
                      <input
                        id={nickInputId}
                        value={emailName}
                        onChange={(e) => setEmailName(e.target.value)}
                        placeholder="可选"
                        className={INPUT_CLS}
                      />
                    </div>
                    <div>
                      <label
                        htmlFor={idInputId}
                        className="mb-1 block text-xs font-medium text-[var(--text-secondary)]"
                      >
                        内部标识（可选）
                      </label>
                      <input
                        id={idInputId}
                        disabled={isEditing}
                        value={id}
                        onChange={(e) => setId(e.target.value)}
                        placeholder="留空自动生成"
                        className={`${INPUT_CLS} font-mono disabled:opacity-60`}
                      />
                    </div>
                  </div>

                  {protocol === 'imap_smtp' ? (
                    <>
                      <div className="grid grid-cols-3 gap-2.5">
                        <div className="col-span-2">
                          <label
                            htmlFor={imapHostId}
                            className="mb-1 block text-xs font-medium text-[var(--text-secondary)]"
                          >
                            IMAP 服务器
                          </label>
                          <input
                            id={imapHostId}
                            value={imapHost}
                            onChange={(e) => setImapHost(e.target.value)}
                            placeholder="imap.example.com"
                            className={`${INPUT_CLS} font-mono`}
                          />
                        </div>
                        <div>
                          <label
                            htmlFor={imapPortId}
                            className="mb-1 block text-xs font-medium text-[var(--text-secondary)]"
                          >
                            端口
                          </label>
                          <input
                            id={imapPortId}
                            inputMode="numeric"
                            value={imapPort}
                            onChange={(e) => setImapPort(e.target.value)}
                            className={`${INPUT_CLS} font-mono tabular-nums`}
                          />
                        </div>
                      </div>

                      <div className="grid grid-cols-3 gap-2.5">
                        <div>
                          <label
                            htmlFor={smtpHostId}
                            className="mb-1 block text-xs font-medium text-[var(--text-secondary)]"
                          >
                            SMTP 服务器
                          </label>
                          <input
                            id={smtpHostId}
                            value={smtpHost}
                            onChange={(e) => setSmtpHost(e.target.value)}
                            placeholder="smtp.example.com"
                            className={`${INPUT_CLS} font-mono`}
                          />
                        </div>
                        <div>
                          <label
                            htmlFor={smtpPortId}
                            className="mb-1 block text-xs font-medium text-[var(--text-secondary)]"
                          >
                            端口
                          </label>
                          <input
                            id={smtpPortId}
                            inputMode="numeric"
                            value={smtpPort}
                            onChange={(e) => setSmtpPort(e.target.value)}
                            className={`${INPUT_CLS} font-mono tabular-nums`}
                          />
                        </div>
                        <div>
                          <label
                            htmlFor={smtpSecId}
                            className="mb-1 block text-xs font-medium text-[var(--text-secondary)]"
                          >
                            加密方式
                          </label>
                          <select
                            id={smtpSecId}
                            value={smtpSecurity}
                            onChange={(e) =>
                              setSmtpSecurity(
                                e.target.value as 'implicit_tls' | 'start_tls' | 'plaintext',
                              )
                            }
                            className={INPUT_CLS}
                          >
                            <option value="implicit_tls">SSL/TLS</option>
                            <option value="start_tls">STARTTLS</option>
                            <option value="plaintext">无加密</option>
                          </select>
                        </div>
                      </div>
                    </>
                  ) : (
                    <div>
                      <label
                        htmlFor={jmapUrlId}
                        className="mb-1 block text-xs font-medium text-[var(--text-secondary)]"
                      >
                        JMAP 服务地址
                      </label>
                      <input
                        id={jmapUrlId}
                        value={jmapUrl}
                        onChange={(e) => setJmapUrl(e.target.value)}
                        placeholder="https://api.fastmail.com"
                        className={`${INPUT_CLS} font-mono`}
                      />
                    </div>
                  )}

                  <label className="flex cursor-pointer items-center gap-2 pt-0.5 text-xs text-[var(--text-secondary)]">
                    <input
                      type="checkbox"
                      checked={syncOnStart}
                      onChange={(e) => setSyncOnStart(e.target.checked)}
                      className="h-3.5 w-3.5 rounded"
                    />
                    <span>接入后自动缓存最近邮件（支持秒开和本地中文搜索）</span>
                  </label>
                </div>
              )}
            </div>

            {error && (
              <div
                role="alert"
                className="rounded-lg border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger)]"
              >
                {error}
              </div>
            )}
            {success && (
              <div
                role="status"
                className="rounded-lg border border-[var(--success-border)] bg-[var(--success-soft)] px-3 py-2 text-xs text-[var(--success)]"
              >
                {success}
              </div>
            )}

            <div className="flex justify-end gap-2 border-t border-[var(--border)] pt-4">
              <button
                type="button"
                onClick={onClose}
                className="rounded-lg px-3.5 py-2 text-xs font-medium text-[var(--text-secondary)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
              >
                关闭
              </button>
              <button
                type="submit"
                disabled={busy}
                className="rounded-lg bg-[var(--accent)] px-4 py-2 text-xs font-medium text-white shadow-xs transition hover:bg-[var(--accent-hover)] disabled:opacity-50"
              >
                {busy ? '连接中...' : isEditing ? '保存更新' : '连接邮箱'}
              </button>
            </div>
          </form>
        </div>
      </div>
    </ModalDialog>
  );
}
