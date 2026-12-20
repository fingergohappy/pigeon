import { useState } from 'react';
import { MailPlus, Trash2, X } from 'lucide-react';
import type { AccountRuntimeStatus, AccountSummary, ProtocolKind } from '../types';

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

function stateDot(state: string): string {
  switch (state) {
    case 'idle':
      return 'bg-emerald-400';
    case 'connecting':
    case 'syncing':
      return 'bg-sky-400 animate-pulse';
    case 'error':
      return 'bg-rose-400';
    default:
      return 'bg-slate-500';
  }
}

export function AccountsModal({ accounts, statuses, onUpsert, onDelete, onClose }: Props) {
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
  const [error, setError] = useState<string | null>(null);
  const [success, setSuccess] = useState<string | null>(null);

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

  const handleDelete = async (accId: string) => {
    if (!window.confirm(`确定移除邮箱账号 "${accId}" 吗？（将同步清理本地缓存与凭证文件）`)) return;
    setError(null);
    setSuccess(null);
    try {
      await onDelete(accId);
      setSuccess(`已移除账号 ${accId}`);
    } catch (err) {
      setError((err as Error).message);
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-4 backdrop-blur-sm">
      <div className="flex max-h-[90vh] w-full max-w-3xl flex-col overflow-hidden rounded-2xl border border-slate-800 bg-slate-900 shadow-2xl">
        <div className="flex items-center justify-between border-b border-slate-800 px-5 py-3.5">
          <div className="flex items-center gap-2 font-medium text-slate-100">
            <MailPlus className="h-4 w-4 text-sky-400" />
            <span>配置邮箱账号（热加载 · 无需重启）</span>
          </div>
          <button
            type="button"
            onClick={onClose}
            className="rounded-lg p-1 text-slate-400 hover:bg-slate-800 hover:text-slate-100"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="grid min-h-0 flex-1 grid-cols-1 overflow-y-auto md:grid-cols-5">
          {/* 左：已配置账号 */}
          <div className="border-b border-slate-800 bg-slate-950/40 p-4 md:col-span-2 md:border-r md:border-b-0">
            <div className="mb-2.5 text-xs font-medium uppercase tracking-wider text-slate-400">
              已接入邮箱（{accounts.length}）
            </div>
            <div className="space-y-2">
              {accounts.map((acc) => {
                const st = statuses.find((s) => s.account === acc.id);
                return (
                  <div
                    key={acc.id}
                    className="flex items-start justify-between gap-2 rounded-xl border border-slate-800 bg-slate-900/70 p-3"
                  >
                    <div className="min-w-0">
                      <div className="flex items-center gap-2">
                        <span
                          className={`h-2 w-2 shrink-0 rounded-full ${stateDot(st?.state ?? 'disconnected')}`}
                        />
                        <span className="truncate text-xs font-semibold text-slate-100">
                          {acc.id}
                        </span>
                        <span className="rounded bg-slate-800 px-1.5 py-0.5 font-mono text-[10px] text-slate-400">
                          {acc.protocol}
                        </span>
                      </div>
                      <div className="mt-1 truncate text-[11px] text-slate-400">
                        {acc.email.address}
                      </div>
                      {st && (
                        <div className="mt-0.5 text-[10px] text-slate-500">
                          状态：{st.state}
                          {st.last_error ? ` (${st.last_error})` : ''}
                        </div>
                      )}
                    </div>
                    <button
                      type="button"
                      onClick={() => void handleDelete(acc.id)}
                      className="rounded-lg p-1.5 text-slate-500 hover:bg-slate-800 hover:text-rose-400"
                      title="删除账号"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </button>
                  </div>
                );
              })}
              {accounts.length === 0 && (
                <div className="rounded-xl border border-dashed border-slate-800 p-4 text-center text-xs text-slate-500">
                  还没有配置任何邮箱
                </div>
              )}
            </div>
          </div>

          {/* 右：新增 / 更新表单 */}
          <form onSubmit={handleSubmit} className="space-y-3.5 p-5 md:col-span-3">
            <div>
              <label className="mb-1.5 block text-xs font-medium text-slate-400">快速预设</label>
              <div className="flex flex-wrap gap-1.5">
                {PRESETS.map((p) => (
                  <button
                    key={p.key}
                    type="button"
                    onClick={() => applyPreset(p.key)}
                    className={`rounded-lg px-2.5 py-1 text-[11px] font-medium ring-1 transition ${
                      presetKey === p.key
                        ? 'bg-sky-500/20 text-sky-300 ring-sky-500/40'
                        : 'bg-slate-800/80 text-slate-300 ring-slate-700 hover:bg-slate-700'
                    }`}
                  >
                    {p.label}
                  </button>
                ))}
              </div>
            </div>

            <div className="grid grid-cols-2 gap-3">
              <div>
                <label className="mb-1 block text-xs text-slate-400">账号 ID</label>
                <input
                  value={id}
                  onChange={(e) => setId(e.target.value)}
                  placeholder="例如：qq / work"
                  className="w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-1.5 font-mono text-xs text-slate-100 outline-none focus:border-sky-500"
                />
              </div>
              <div>
                <label className="mb-1 block text-xs text-slate-400">显示名称</label>
                <input
                  value={displayName}
                  onChange={(e) => setDisplayName(e.target.value)}
                  placeholder="例如：个人 QQ 邮箱"
                  className="w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-1.5 text-xs text-slate-100 outline-none focus:border-sky-500"
                />
              </div>
            </div>

            <div className="grid grid-cols-2 gap-3">
              <div>
                <label className="mb-1 block text-xs text-slate-400">邮箱地址</label>
                <input
                  value={emailAddr}
                  onChange={(e) => setEmailAddr(e.target.value)}
                  placeholder="alice@example.com"
                  className="w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-1.5 text-xs text-slate-100 outline-none focus:border-sky-500"
                />
              </div>
              <div>
                <label className="mb-1 block text-xs text-slate-400">发件人昵称</label>
                <input
                  value={emailName}
                  onChange={(e) => setEmailName(e.target.value)}
                  placeholder="可选"
                  className="w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-1.5 text-xs text-slate-100 outline-none focus:border-sky-500"
                />
              </div>
            </div>

            {protocol === 'imap_smtp' ? (
              <>
                <div className="grid grid-cols-3 gap-2">
                  <div className="col-span-2">
                    <label className="mb-1 block text-xs text-slate-400">IMAP 服务器</label>
                    <input
                      value={imapHost}
                      onChange={(e) => setImapHost(e.target.value)}
                      placeholder="imap.gmail.com"
                      className="w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-1.5 font-mono text-xs text-slate-100 outline-none focus:border-sky-500"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-xs text-slate-400">端口</label>
                    <input
                      value={imapPort}
                      onChange={(e) => setImapPort(e.target.value)}
                      className="w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-1.5 font-mono text-xs text-slate-100 outline-none focus:border-sky-500"
                    />
                  </div>
                </div>

                <div className="grid grid-cols-3 gap-2">
                  <div>
                    <label className="mb-1 block text-xs text-slate-400">SMTP 服务器</label>
                    <input
                      value={smtpHost}
                      onChange={(e) => setSmtpHost(e.target.value)}
                      placeholder="smtp.gmail.com"
                      className="w-full rounded-lg border border-slate-700 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 outline-none focus:border-sky-500"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-xs text-slate-400">端口</label>
                    <input
                      value={smtpPort}
                      onChange={(e) => setSmtpPort(e.target.value)}
                      className="w-full rounded-lg border border-slate-700 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 outline-none focus:border-sky-500"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-xs text-slate-400">TLS 模式</label>
                    <select
                      value={smtpSecurity}
                      onChange={(e) =>
                        setSmtpSecurity(
                          e.target.value as 'implicit_tls' | 'start_tls' | 'plaintext',
                        )
                      }
                      className="w-full rounded-lg border border-slate-700 bg-slate-950 px-2 py-1.5 text-xs text-slate-100 outline-none focus:border-sky-500"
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
                <label className="mb-1 block text-xs text-slate-400">JMAP 服务地址</label>
                <input
                  value={jmapUrl}
                  onChange={(e) => setJmapUrl(e.target.value)}
                  placeholder="https://api.fastmail.com"
                  className="w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-1.5 font-mono text-xs text-slate-100 outline-none focus:border-sky-500"
                />
              </div>
            )}

            <div>
              <label className="mb-1 block text-xs text-slate-400">
                密码 / 应用专用密码 / 授权码 / API Token
              </label>
              <input
                type="password"
                value={secret}
                onChange={(e) => setSecret(e.target.value)}
                placeholder="独立写入服务端 0600 文件，不写入 config.toml"
                className="w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-1.5 font-mono text-xs text-slate-100 outline-none focus:border-sky-500"
              />
            </div>

            <label className="flex items-center gap-2 text-xs text-slate-300">
              <input
                type="checkbox"
                checked={syncOnStart}
                onChange={(e) => setSyncOnStart(e.target.checked)}
                className="rounded border-slate-600 bg-slate-950 accent-sky-500"
              />
              <span>接入后自动同步最近收件箱（支持本地中文搜索）</span>
            </label>

            {error && (
              <div className="rounded-lg bg-rose-500/10 px-3 py-2 text-xs text-rose-300 ring-1 ring-rose-500/30">
                {error}
              </div>
            )}
            {success && (
              <div className="rounded-lg bg-emerald-500/10 px-3 py-2 text-xs text-emerald-300 ring-1 ring-emerald-500/30">
                {success}
              </div>
            )}

            <div className="flex justify-end gap-2 pt-1">
              <button
                type="button"
                onClick={onClose}
                className="rounded-lg px-3.5 py-2 text-xs font-medium text-slate-400 hover:bg-slate-800 hover:text-slate-100"
              >
                关闭
              </button>
              <button
                type="submit"
                disabled={busy}
                className="rounded-lg bg-sky-500 px-4 py-2 text-xs font-semibold text-slate-950 hover:bg-sky-400 disabled:opacity-50"
              >
                {busy ? '保存并连接中...' : '保存并立即接入'}
              </button>
            </div>
          </form>
        </div>
      </div>
    </div>
  );
}
