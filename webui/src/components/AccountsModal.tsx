import { useId, useState } from 'react';
import { MailPlus, Trash2, X } from 'lucide-react';
import type { AccountRuntimeStatus, AccountSummary, ProtocolKind } from '../types';
import { getAccountTone, getAvatarTone, getInitials } from '../ui';
import { ModalDialog } from './ModalDialog';

interface Props {
  accounts: AccountSummary[];
  statuses: AccountRuntimeStatus[];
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
}

const PRESETS: Preset[] = [
  {
    key: 'gmail',
    label: 'Gmail / Workspace',
    protocol: 'imap_smtp',
    imapHost: 'imap.gmail.com',
    imapPort: 993,
    imapTls: true,
    smtpHost: 'smtp.gmail.com',
    smtpPort: 465,
    smtpSecurity: 'implicit_tls',
    jmapUrl: '',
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
  },
  {
    key: 'outlook',
    label: 'Outlook / M365',
    protocol: 'imap_smtp',
    imapHost: 'outlook.office365.com',
    imapPort: 993,
    imapTls: true,
    smtpHost: 'smtp.office365.com',
    smtpPort: 587,
    smtpSecurity: 'start_tls',
    jmapUrl: '',
  },
  {
    key: 'fastmail',
    label: 'Fastmail (JMAP)',
    protocol: 'jmap',
    imapHost: '',
    imapPort: 993,
    imapTls: true,
    smtpHost: '',
    smtpPort: 465,
    smtpSecurity: 'implicit_tls',
    jmapUrl: 'https://api.fastmail.com',
  },
  {
    key: 'custom',
    label: '自定义 IMAP/SMTP',
    protocol: 'imap_smtp',
    imapHost: '',
    imapPort: 993,
    imapTls: true,
    smtpHost: '',
    smtpPort: 465,
    smtpSecurity: 'implicit_tls',
    jmapUrl: '',
  },
];

function statusLabel(state: string): { text: string; dot: string } {
  switch (state) {
    case 'idle':
      return { text: '空闲', dot: 'bg-emerald-500' };
    case 'connecting':
      return { text: '连接中', dot: 'bg-blue-500 animate-pulse' };
    case 'syncing':
      return { text: '同步中', dot: 'bg-blue-500 animate-pulse' };
    case 'error':
      return { text: '异常', dot: 'bg-rose-500' };
    default:
      return { text: '未连接', dot: 'bg-stone-400' };
  }
}

const INPUT_CLS =
  'w-full rounded-lg border border-[var(--border)] bg-[var(--bg-canvas)] px-3 py-1.5 text-xs text-[var(--text-primary)] outline-none transition placeholder:text-[var(--text-muted)] focus:border-[var(--accent)] focus:ring-2 focus:ring-[var(--accent)]/15';

export function AccountsModal({ accounts, statuses, onUpsert, onDelete, onClose }: Props) {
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

  const [presetKey, setPresetKey] = useState('gmail');
  const [id, setId] = useState('');
  const [displayName, setDisplayName] = useState('');
  const [emailName, setEmailName] = useState('');
  const [emailAddr, setEmailAddr] = useState('');
  const [protocol, setProtocol] = useState<ProtocolKind>('imap_smtp');
  const [imapHost, setImapHost] = useState('imap.gmail.com');
  const [imapPort, setImapPort] = useState('993');
  const [imapTls, setImapTls] = useState(true);
  const [smtpHost, setSmtpHost] = useState('smtp.gmail.com');
  const [smtpPort, setSmtpPort] = useState('465');
  const [smtpSecurity, setSmtpSecurity] = useState<'implicit_tls' | 'start_tls' | 'plaintext'>(
    'implicit_tls',
  );
  const [jmapUrl, setJmapUrl] = useState('');
  const [secret, setSecret] = useState('');
  const [syncOnStart, setSyncOnStart] = useState(true);
  const [busy, setBusy] = useState(false);
  const [deletingId, setDeletingId] = useState<string | null>(null);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [editingAccId, setEditingAccId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [success, setSuccess] = useState<string | null>(null);

  const isExistingId = accounts.some((a) => a.id === id.trim());

  const resetToNew = () => {
    setEditingAccId(null);
    setId('');
    setDisplayName('');
    setEmailName('');
    setEmailAddr('');
    setSecret('');
    setError(null);
    setSuccess(null);
    applyPreset('gmail');
  };

  const selectAccountForEdit = (acc: AccountSummary) => {
    setEditingAccId(acc.id);
    setId(acc.id);
    setDisplayName(acc.display_name);
    setEmailAddr(acc.email.address);
    setEmailName(acc.email.name ?? '');
    setProtocol(acc.protocol);
    setSecret('');
    setError(null);
    setSuccess(null);
    if (acc.protocol === 'jmap') {
      setPresetKey('fastmail');
    } else if (acc.email.address.endsWith('@qq.com')) {
      applyPreset('qq');
    } else if (acc.email.address.endsWith('@163.com')) {
      applyPreset('163');
    } else if (acc.email.address.endsWith('@outlook.com') || acc.email.address.endsWith('@hotmail.com')) {
      applyPreset('outlook');
    } else if (acc.email.address.endsWith('@gmail.com')) {
      applyPreset('gmail');
    } else {
      setPresetKey('custom');
    }
  };

  const applyPreset = (key: string) => {
    setPresetKey(key);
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
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setError(null);
    setSuccess(null);
    const cleanId = id.trim();
    const cleanAddr = emailAddr.trim();
    if (!cleanId) return setError('请填写账号 ID（如 personal / work / qq）');
    if (!cleanAddr || !cleanAddr.includes('@')) return setError('请填写合法的邮箱地址');
    if (protocol === 'imap_smtp' && !imapHost.trim()) return setError('请填写 IMAP 服务器地址');
    if (protocol === 'jmap' && !jmapUrl.trim()) return setError('请填写 JMAP 服务地址');

    const exists = accounts.some((a) => a.id === cleanId);
    if (!exists && !secret.trim()) {
      return setError('新增邮箱必须填写密码 / 应用专用密码 / 授权码');
    }

    setBusy(true);
    try {
      await onUpsert({
        id: cleanId,
        display_name: displayName.trim() || cleanId,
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
      setSuccess(`账号 ${cleanId} 已保存并热加载`);
      setEditingAccId(null);
      setId('');
      setDisplayName('');
      setEmailName('');
      setEmailAddr('');
      setSecret('');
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
      setSuccess(`已移除账号 ${accId}`);
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setDeletingId(null);
    }
  };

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
              <p className="text-[11px] text-[var(--text-muted)]">保存后立即生效，无需重启服务</p>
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
                const accTone = getAccountTone(acc.id);
                const isConfirming = confirmDeleteId === acc.id;
                const isEditing = editingAccId === acc.id;

                return (
                  <div
                    key={acc.id}
                    className={`rounded-xl border bg-[var(--bg-canvas)] p-3 transition ${
                      isEditing
                        ? 'border-[var(--accent)] ring-1 ring-[var(--accent)]/25'
                        : 'border-[var(--border)] hover:border-[var(--border-strong)]'
                    }`}
                  >
                    <div className="flex items-start gap-2.5">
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
                          {getInitials(acc.display_name || acc.id)}
                        </div>
                        <div className="min-w-0 flex-1">
                          <div className="flex items-center gap-1.5">
                            <span
                              className="inline-flex items-center gap-1 truncate rounded-md border px-1.5 py-0.5 font-mono text-[10px] font-semibold"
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
                              {acc.id}
                            </span>
                            <span className="truncate rounded bg-[var(--bg-subtle)] px-1.5 py-0.5 font-mono text-[10px] text-[var(--text-muted)]">
                              {acc.protocol}
                            </span>
                          </div>
                          <div className="mt-1 truncate text-[11px] text-[var(--text-secondary)]">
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
                        <button
                          type="button"
                          onClick={(e) => {
                            e.stopPropagation();
                            setConfirmDeleteId(acc.id);
                          }}
                          aria-label={`移除账号 ${acc.id}`}
                          className="shrink-0 rounded-lg p-1.5 text-[var(--text-muted)] transition hover:bg-[var(--danger-soft)] hover:text-[var(--danger)]"
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </button>
                      )}
                    </div>

                    {isConfirming && (
                      <div className="mt-2.5 flex items-center justify-between gap-2 rounded-lg border border-[var(--danger-border)] bg-[var(--danger-soft)] px-2.5 py-2 text-[11px]">
                        <span className="text-[var(--danger)]">将清理缓存与凭证</span>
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
                            {deletingId === acc.id ? '移除中…' : '确认删除'}
                          </button>
                        </div>
                      </div>
                    )}
                  </div>
                );
              })}

              {accounts.length === 0 && (
                <div className="rounded-xl border border-dashed border-[var(--border-strong)] p-5 text-center text-xs text-[var(--text-muted)]">
                  还没有配置任何邮箱
                </div>
              )}
            </div>
          </div>

          {/* 右：新增 / 更新表单 */}
          <form onSubmit={handleSubmit} className="space-y-4 p-6 md:col-span-3">
            {editingAccId && (
              <div className="flex items-center justify-between gap-2 rounded-lg border border-[var(--accent)]/25 bg-[var(--accent-soft)] px-3 py-2 text-xs text-[var(--accent-text)]">
                <span>
                  正在编辑：<strong className="font-mono font-semibold">{editingAccId}</strong>
                </span>
                <button
                  type="button"
                  onClick={resetToNew}
                  className="shrink-0 rounded px-2 py-0.5 font-medium hover:bg-black/5"
                >
                  新建账号
                </button>
              </div>
            )}

            <div>
              <div className="mb-2 text-xs font-medium text-[var(--text-secondary)]">快速预设</div>
              <div className="flex flex-wrap gap-1.5">
                {PRESETS.map((p) => (
                  <button
                    key={p.key}
                    type="button"
                    onClick={() => applyPreset(p.key)}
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

            <div className="grid grid-cols-2 gap-3">
              <div>
                <label
                  htmlFor={idInputId}
                  className="mb-1 block text-xs font-medium text-[var(--text-secondary)]"
                >
                  账号 ID
                </label>
                <input
                  id={idInputId}
                  value={id}
                  onChange={(e) => setId(e.target.value)}
                  placeholder="例如：qq / work"
                  className={`${INPUT_CLS} font-mono`}
                />
              </div>
              <div>
                <label
                  htmlFor={nameInputId}
                  className="mb-1 block text-xs font-medium text-[var(--text-secondary)]"
                >
                  显示名称
                </label>
                <input
                  id={nameInputId}
                  value={displayName}
                  onChange={(e) => setDisplayName(e.target.value)}
                  placeholder="例如：个人 QQ 邮箱"
                  className={INPUT_CLS}
                />
              </div>
            </div>

            <div className="grid grid-cols-2 gap-3">
              <div>
                <label
                  htmlFor={addrInputId}
                  className="mb-1 block text-xs font-medium text-[var(--text-secondary)]"
                >
                  邮箱地址
                </label>
                <input
                  id={addrInputId}
                  type="email"
                  value={emailAddr}
                  onChange={(e) => setEmailAddr(e.target.value)}
                  placeholder="alice@example.com"
                  className={INPUT_CLS}
                />
              </div>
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
                      placeholder="imap.gmail.com"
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
                      placeholder="smtp.gmail.com"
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
                      TLS 模式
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
                      <option value="implicit_tls">Implicit TLS</option>
                      <option value="start_tls">STARTTLS</option>
                      <option value="plaintext">Plaintext</option>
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

            <div>
              <label
                htmlFor={secretId}
                className="mb-1 block text-xs font-medium text-[var(--text-secondary)]"
              >
                密码 / 应用专用密码 / 授权码 / API Token
              </label>
              <input
                id={secretId}
                type="password"
                value={secret}
                onChange={(e) => setSecret(e.target.value)}
                placeholder={
                  isExistingId
                    ? '留空则保留原凭证，填写则覆盖更新'
                    : '独立写入服务端 0600 文件，不写入 config.toml'
                }
                className={`${INPUT_CLS} font-mono`}
              />
            </div>

            <label className="flex cursor-pointer items-center gap-2 text-xs text-[var(--text-secondary)]">
              <input
                type="checkbox"
                checked={syncOnStart}
                onChange={(e) => setSyncOnStart(e.target.checked)}
                className="h-3.5 w-3.5 rounded"
              />
              <span>接入后自动同步最近收件箱（支持本地中文搜索）</span>
            </label>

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
                {busy ? '保存并连接中...' : isExistingId ? '保存更新' : '保存并立即接入'}
              </button>
            </div>
          </form>
        </div>
      </div>
    </ModalDialog>
  );
}
