import { useId, useState } from 'react';
import {
  AlertCircle,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  ExternalLink,
  Eye,
  EyeOff,
  Plus,
  Trash2,
  X,
} from 'lucide-react';
import type { AccountRuntimeStatus, AccountSummary, ProtocolKind } from '../types';
import {
  ACCOUNT_COLOR_OPTIONS,
  getAccountLabel,
  getAccountTone,
  loadAccountServers,
  removeAccountServer,
  saveAccountServer,
  type AccountColorKey,
} from '../ui';
import { ModalDialog } from './ModalDialog';

interface Props {
  accounts: AccountSummary[];
  statuses: AccountRuntimeStatus[];
  accountColors: Record<string, AccountColorKey>;
  accountLabels: Record<string, string>;
  initialPreset?: string;
  initialAccountId?: string | null;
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
    label: 'Gmail / Workspace',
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
    key: 'aliyun-qiye',
    label: '阿里企业邮箱',
    protocol: 'imap_smtp',
    imapHost: 'imap.qiye.aliyun.com',
    imapPort: 993,
    imapTls: true,
    smtpHost: 'smtp.qiye.aliyun.com',
    smtpPort: 465,
    smtpSecurity: 'implicit_tls',
    jmapUrl: '',
    secretLabel: '客户端授权密码 / 邮箱密码',
    secretHint: '使用阿里企业邮箱完整地址与密码（如已开启安全登录，请在网页版生成第三方客户端密码）。',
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
    secretHint: '请在下方「服务器设置」中填写你的 IMAP / SMTP 服务器地址与端口。',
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

function detectPresetForAccount(acc: AccountSummary): string | null {
  if (acc.protocol === 'jmap') return 'fastmail';
  const byEmail = detectPresetByEmail(acc.email.address);
  if (byEmail) return byEmail;
  const hint = `${acc.id} ${acc.display_name}`.toLowerCase();
  if (hint.includes('gmail') || hint.includes('google')) return 'gmail';
  if (hint.includes('qq') || hint.includes('foxmail')) return 'qq';
  if (hint.includes('163') || hint.includes('126') || hint.includes('yeah')) return '163';
  if (hint.includes('outlook') || hint.includes('hotmail') || hint.includes('office365')) {
    return 'outlook';
  }
  if (hint.includes('aliyun') || hint.includes('qiye') || hint.includes('阿里')) {
    return 'aliyun-qiye';
  }
  if (hint.includes('fastmail')) return 'fastmail';
  return null;
}

function resolveAccountInitState(
  acc: AccountSummary | undefined,
  initialPreset: string,
  accountColors: Record<string, AccountColorKey>,
  accountLabels: Record<string, string>,
) {
  if (acc) {
    const saved = loadAccountServers()[acc.id];
    if (saved) {
      const pKey =
        saved.presetKey && PRESETS.some((p) => p.key === saved.presetKey)
          ? saved.presetKey
          : detectPresetForAccount(acc) ?? 'custom';
      const missingHost =
        saved.protocol === 'imap_smtp' ? !saved.imapHost.trim() : !saved.jmapUrl.trim();
      return {
        editingAccId: acc.id,
        presetKey: pKey,
        presetTouched: true,
        showAdvanced: missingHost,
        id: acc.id,
        displayName: getAccountLabel(acc, accountLabels),
        emailName: acc.email.name ?? '',
        emailAddr: acc.email.address,
        protocol: saved.protocol,
        imapHost: saved.imapHost,
        imapPort: String(saved.imapPort),
        imapTls: saved.imapTls,
        smtpHost: saved.smtpHost,
        smtpPort: String(saved.smtpPort),
        smtpSecurity: saved.smtpSecurity,
        jmapUrl: saved.jmapUrl,
        syncOnStart: saved.syncOnStart,
        proxy: saved.proxy ?? '',
        selectedColor: getAccountTone(acc.id, accountColors).key as AccountColorKey | null,
      };
    }

    const detected = detectPresetForAccount(acc);
    const preset = PRESETS.find((p) => p.key === (detected ?? 'custom')) ?? PRESETS[0];
    return {
      editingAccId: acc.id,
      presetKey: preset.key,
      presetTouched: true,
      showAdvanced: preset.key === 'custom',
      id: acc.id,
      displayName: getAccountLabel(acc, accountLabels),
      emailName: acc.email.name ?? '',
      emailAddr: acc.email.address,
      protocol: acc.protocol,
      imapHost: preset.imapHost,
      imapPort: String(preset.imapPort),
      imapTls: preset.imapTls,
      smtpHost: preset.smtpHost,
      smtpPort: String(preset.smtpPort),
      smtpSecurity: preset.smtpSecurity,
      jmapUrl: preset.jmapUrl,
      syncOnStart: true,
      proxy: '',
      selectedColor: getAccountTone(acc.id, accountColors).key as AccountColorKey | null,
    };
  }

  const preset = PRESETS.find((p) => p.key === initialPreset) ?? PRESETS[0];
  return {
    editingAccId: null,
    presetKey: preset.key,
    presetTouched: initialPreset !== 'gmail',
    showAdvanced: preset.key === 'custom',
    id: '',
    displayName: '',
    emailName: '',
    emailAddr: '',
    protocol: preset.protocol,
    imapHost: preset.imapHost,
    imapPort: String(preset.imapPort),
    imapTls: preset.imapTls,
    smtpHost: preset.smtpHost,
    smtpPort: String(preset.smtpPort),
    smtpSecurity: preset.smtpSecurity,
    jmapUrl: preset.jmapUrl,
    syncOnStart: true,
    proxy: '',
    selectedColor: null as AccountColorKey | null,
  };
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

function statusLabel(state: string): { text: string; dot: string; badge: string } {
  switch (state) {
    case 'idle':
      return {
        text: '已连接',
        dot: 'bg-emerald-500',
        badge: 'bg-[var(--success-soft)] text-[var(--success)] border-[var(--success-border)]',
      };
    case 'connecting':
    case 'syncing':
      return {
        text: state === 'syncing' ? '同步中' : '连接中',
        dot: 'bg-blue-500 animate-pulse',
        badge: 'bg-[var(--accent-soft)] text-[var(--accent-text)] border-[var(--accent)]/25',
      };
    case 'error':
      return {
        text: '连接异常',
        dot: 'bg-rose-500',
        badge: 'bg-[var(--danger-soft)] text-[var(--danger)] border-[var(--danger-border)]',
      };
    default:
      return {
        text: '未连接',
        dot: 'bg-stone-400',
        badge: 'bg-[var(--bg-subtle)] text-[var(--text-muted)] border-[var(--border)]',
      };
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
  initialAccountId = null,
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
  const protocolId = useId();
  const imapHostId = useId();
  const imapPortId = useId();
  const smtpHostId = useId();
  const smtpPortId = useId();
  const smtpSecId = useId();
  const jmapUrlId = useId();
  const proxyId = useId();
  const secretId = useId();

  const initialAccount = initialAccountId
    ? accounts.find((a) => a.id === initialAccountId)
    : undefined;
  const initState = resolveAccountInitState(
    initialAccount,
    initialPreset,
    accountColors,
    accountLabels,
  );

  const [presetKey, setPresetKey] = useState(initState.presetKey);
  const [presetTouched, setPresetTouched] = useState(initState.presetTouched);
  const [showAdvanced, setShowAdvanced] = useState(initState.showAdvanced);
  const [showSecret, setShowSecret] = useState(false);

  const [id, setId] = useState(initState.id);
  const [displayName, setDisplayName] = useState(initState.displayName);
  const [emailName, setEmailName] = useState(initState.emailName);
  const [emailAddr, setEmailAddr] = useState(initState.emailAddr);
  const [protocol, setProtocol] = useState<ProtocolKind>(initState.protocol);
  const [imapHost, setImapHost] = useState(initState.imapHost);
  const [imapPort, setImapPort] = useState(initState.imapPort);
  const [imapTls, setImapTls] = useState(initState.imapTls);
  const [smtpHost, setSmtpHost] = useState(initState.smtpHost);
  const [smtpPort, setSmtpPort] = useState(initState.smtpPort);
  const [smtpSecurity, setSmtpSecurity] = useState<'implicit_tls' | 'start_tls' | 'plaintext'>(
    initState.smtpSecurity,
  );
  const [jmapUrl, setJmapUrl] = useState(initState.jmapUrl);
  const [secret, setSecret] = useState('');
  const [selectedColor, setSelectedColor] = useState<AccountColorKey | null>(
    initState.selectedColor,
  );
  const [syncOnStart, setSyncOnStart] = useState(initState.syncOnStart);
  const [proxy, setProxy] = useState(initState.proxy);
  const [proxyTouched, setProxyTouched] = useState(false);

  const [busy, setBusy] = useState(false);
  const [deletingId, setDeletingId] = useState<string | null>(null);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [editingAccId, setEditingAccId] = useState<string | null>(initState.editingAccId);
  const [error, setError] = useState<string | null>(null);
  const [success, setSuccess] = useState<string | null>(null);

  const activePreset = PRESETS.find((p) => p.key === presetKey) ?? PRESETS[0];
  const isEditing = Boolean(editingAccId);
  const editingAccount = editingAccId
    ? accounts.find((a) => a.id === editingAccId)
    : undefined;
  const editingStatus = editingAccId
    ? statuses.find((s) => s.account === editingAccId)
    : undefined;
  const editingStatusInfo = statusLabel(editingStatus?.state ?? 'disconnected');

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
    const next = resolveAccountInitState(undefined, 'gmail', accountColors, accountLabels);
    setEditingAccId(null);
    setPresetKey(next.presetKey);
    setPresetTouched(false);
    setShowAdvanced(false);
    setId('');
    setDisplayName('');
    setEmailName('');
    setEmailAddr('');
    setProtocol(next.protocol);
    setImapHost(next.imapHost);
    setImapPort(next.imapPort);
    setImapTls(next.imapTls);
    setSmtpHost(next.smtpHost);
    setSmtpPort(next.smtpPort);
    setSmtpSecurity(next.smtpSecurity);
    setJmapUrl(next.jmapUrl);
    setSyncOnStart(true);
    setProxy('');
    setProxyTouched(false);
    setSecret('');
    setSelectedColor(null);
    setShowSecret(false);
    setConfirmDeleteId(null);
    setError(null);
    setSuccess(null);
  };

  const selectAccountForEdit = (acc: AccountSummary) => {
    const next = resolveAccountInitState(acc, 'gmail', accountColors, accountLabels);
    setEditingAccId(acc.id);
    setPresetKey(next.presetKey);
    setPresetTouched(true);
    setShowAdvanced(next.showAdvanced);
    setId(next.id);
    setDisplayName(next.displayName);
    setEmailName(next.emailName);
    setEmailAddr(next.emailAddr);
    setProtocol(next.protocol);
    setImapHost(next.imapHost);
    setImapPort(next.imapPort);
    setImapTls(next.imapTls);
    setSmtpHost(next.smtpHost);
    setSmtpPort(next.smtpPort);
    setSmtpSecurity(next.smtpSecurity);
    setJmapUrl(next.jmapUrl);
    setSyncOnStart(next.syncOnStart);
    setProxy(next.proxy);
    setProxyTouched(false);
    setSecret('');
    setSelectedColor(next.selectedColor);
    setShowSecret(false);
    setConfirmDeleteId(null);
    setError(null);
    setSuccess(null);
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
      return setError('请在服务器设置中填写 IMAP 服务器地址');
    }
    if (protocol === 'jmap' && !jmapUrl.trim()) {
      setShowAdvanced(true);
      return setError('请在服务器设置中填写 JMAP 服务地址');
    }

    const cleanId = editingAccId || id.trim() || generateAccountId(cleanAddr, accounts);
    const exists = accounts.some((a) => a.id === cleanId);
    if (!exists && !secret.trim()) {
      return setError(`请填写${activePreset.secretLabel}`);
    }

    const cleanDisplayName = displayName.trim() || cleanAddr.split('@')[0] || cleanId;
    const resolvedImapPort = Number(imapPort) || 993;
    const resolvedSmtpPort = Number(smtpPort) || (smtpSecurity === 'start_tls' ? 587 : 465);

    setBusy(true);
    try {
      const payload: Record<string, unknown> = {
        id: cleanId,
        display_name: cleanDisplayName,
        email: {
          name: emailName.trim() || null,
          address: cleanAddr,
        },
        protocol,
        imap_host: protocol === 'imap_smtp' ? imapHost.trim() : null,
        imap_port: protocol === 'imap_smtp' ? resolvedImapPort : null,
        imap_tls: protocol === 'imap_smtp' ? imapTls : null,
        smtp_host: protocol === 'imap_smtp' && smtpHost.trim() ? smtpHost.trim() : null,
        smtp_port: protocol === 'imap_smtp' && smtpHost.trim() ? resolvedSmtpPort : null,
        smtp_security: protocol === 'imap_smtp' && smtpHost.trim() ? smtpSecurity : null,
        jmap_server_url: protocol === 'jmap' ? jmapUrl.trim() : null,
        secret: secret.trim() || null,
        sync_on_start: syncOnStart,
      };
      if (!isEditing || proxyTouched) {
        payload.proxy = proxy.trim();
      }
      await onUpsert(payload);

      if (protocol === 'imap_smtp' || protocol === 'jmap') {
        const prevSaved = loadAccountServers()[cleanId];
        saveAccountServer(cleanId, {
          presetKey,
          protocol,
          imapHost: imapHost.trim(),
          imapPort: resolvedImapPort,
          imapTls,
          smtpHost: smtpHost.trim(),
          smtpPort: resolvedSmtpPort,
          smtpSecurity,
          jmapUrl: jmapUrl.trim(),
          syncOnStart,
          proxy: !isEditing || proxyTouched ? proxy.trim() : prevSaved?.proxy,
        });
      }

      if (selectedColor) {
        onChangeAccountColor(cleanId, selectedColor);
      }
      if (displayName.trim()) {
        onChangeAccountLabel(cleanId, displayName.trim());
      }

      if (isEditing) {
        setSecret('');
        setShowSecret(false);
        setSuccess('配置已保存，已重新连接');
      } else {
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
      }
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
      removeAccountServer(accId);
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
        ? `${imapHost}:${imapPort}${smtpHost ? ` · ${smtpHost}:${smtpPort}` : ''}`
        : '请展开填写服务器地址';

  return (
    <ModalDialog open onClose={onClose} labelledBy={titleId} maxWidthClass="max-w-3xl">
      <div className="flex max-h-[88vh] flex-col bg-[var(--bg-canvas)]">
        {/* 顶栏 */}
        <header className="flex shrink-0 items-center justify-between border-b border-[var(--border)] px-6 py-4">
          <div>
            <h2
              id={titleId}
              className="text-[15px] font-semibold tracking-[-0.015em] text-[var(--text-primary)]"
            >
              邮箱配置
            </h2>
            <p className="mt-0.5 text-[11.5px] text-[var(--text-muted)]">
              更新授权码 / 应用密码、调整服务器配置或添加新邮箱
            </p>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label="关闭邮箱配置"
            className="rounded-lg p-1.5 text-[var(--text-muted)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
          >
            <X className="h-4 w-4" />
          </button>
        </header>

        <div className="grid min-h-0 flex-1 grid-cols-1 overflow-y-auto md:grid-cols-5">
          {/* 左：已接入账号列表 */}
          <aside className="border-b border-[var(--border)] bg-[var(--bg-rail)] p-4 md:col-span-2 md:border-b-0 md:border-r">
            <div className="mb-3 flex items-center justify-between px-1">
              <span className="text-[11.5px] font-medium text-[var(--text-muted)]">
                已接入邮箱（{accounts.length}）
              </span>
              <button
                type="button"
                onClick={resetToNew}
                className={`inline-flex cursor-pointer items-center gap-1 rounded-md px-2 py-1 text-[11.5px] font-medium transition ${
                  !isEditing
                    ? 'bg-[var(--accent-soft)] text-[var(--accent-text)]'
                    : 'text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
                }`}
              >
                <Plus className="h-3.5 w-3.5" />
                <span>新增</span>
              </button>
            </div>

            <div className="space-y-1.5">
              {accounts.map((acc) => {
                const st = statuses.find((s) => s.account === acc.id);
                const info = statusLabel(st?.state ?? 'disconnected');
                const accTone = getAccountTone(acc.id, accountColors);
                const accLabel = getAccountLabel(acc, accountLabels);
                const isSelected = editingAccId === acc.id;

                return (
                  <button
                    key={acc.id}
                    type="button"
                    onClick={() => selectAccountForEdit(acc)}
                    className={`w-full cursor-pointer rounded-xl border px-3 py-2.5 text-left transition ${
                      isSelected
                        ? 'border-[var(--accent)]/40 bg-[var(--bg-canvas)] ring-1 ring-[var(--accent)]/15'
                        : 'border-transparent bg-transparent hover:border-[var(--border)] hover:bg-[var(--bg-canvas)]/75'
                    }`}
                  >
                    <div className="flex items-center justify-between gap-2">
                      <span className="flex min-w-0 items-center gap-2">
                        <span
                          className="h-2.5 w-2.5 shrink-0 rounded-full"
                          style={{ backgroundColor: accTone.dot }}
                          aria-hidden="true"
                        />
                        <span className="truncate text-[13px] font-medium text-[var(--text-primary)]">
                          {accLabel}
                        </span>
                      </span>
                      <span
                        className="inline-flex shrink-0 items-center gap-1 text-[10.5px] text-[var(--text-muted)]"
                        title={st?.last_error ?? info.text}
                      >
                        <span className={`h-1.5 w-1.5 rounded-full ${info.dot}`} />
                        <span className={st?.state === 'error' ? 'text-[var(--danger)]' : ''}>
                          {info.text}
                        </span>
                      </span>
                    </div>
                    <div className="mt-0.5 truncate pl-[18px] text-[11.5px] text-[var(--text-muted)]">
                      {acc.email.address}
                    </div>
                  </button>
                );
              })}

              {accounts.length === 0 && (
                <div className="rounded-xl border border-dashed border-[var(--border-strong)] p-5 text-center text-xs text-[var(--text-muted)]">
                  还没有添加邮箱，在右侧填写地址和授权码即可开始
                </div>
              )}
            </div>
          </aside>

          {/* 右：配置 / 更新授权码表单 */}
          <form onSubmit={handleSubmit} className="space-y-4 p-6 md:col-span-3">
            {isEditing && editingAccount ? (
              <>
                {/* 当前账号摘要卡 */}
                <div className="rounded-xl border border-[var(--border)] bg-[var(--bg-subtle)]/50 px-4 py-3">
                  <div className="flex items-start justify-between gap-3">
                    <div className="min-w-0">
                      <div className="flex flex-wrap items-center gap-2">
                        <span
                          className="h-2.5 w-2.5 shrink-0 rounded-full"
                          style={{
                            backgroundColor: getAccountTone(editingAccount.id, accountColors).dot,
                          }}
                          aria-hidden="true"
                        />
                        <span className="truncate text-sm font-semibold text-[var(--text-primary)]">
                          {getAccountLabel(editingAccount, accountLabels)}
                        </span>
                        <span
                          className={`inline-flex shrink-0 items-center gap-1 rounded-full border px-2 py-0.5 text-[10.5px] font-medium ${editingStatusInfo.badge}`}
                        >
                          <span className={`h-1.5 w-1.5 rounded-full ${editingStatusInfo.dot}`} />
                          {editingStatusInfo.text}
                        </span>
                      </div>
                      <div className="mt-0.5 truncate pl-[18px] text-xs text-[var(--text-muted)]">
                        {editingAccount.email.address}
                      </div>
                    </div>
                    {confirmDeleteId !== editingAccount.id && (
                      <button
                        type="button"
                        onClick={() => setConfirmDeleteId(editingAccount.id)}
                        className="inline-flex shrink-0 cursor-pointer items-center gap-1 rounded-lg px-2 py-1 text-xs font-medium text-[var(--text-muted)] transition hover:bg-[var(--danger-soft)] hover:text-[var(--danger)]"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                        <span>移除</span>
                      </button>
                    )}
                  </div>

                  {confirmDeleteId === editingAccount.id && (
                    <div className="mt-3 flex items-center justify-between gap-2 rounded-lg border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3 py-2 text-xs">
                      <span className="text-[var(--danger)]">确定移除此邮箱账号？</span>
                      <div className="flex shrink-0 gap-1.5">
                        <button
                          type="button"
                          onClick={() => setConfirmDeleteId(null)}
                          className="cursor-pointer rounded px-2 py-0.5 font-medium text-[var(--text-secondary)] hover:bg-black/5"
                        >
                          取消
                        </button>
                        <button
                          type="button"
                          disabled={deletingId === editingAccount.id}
                          onClick={() => void handleConfirmDelete(editingAccount.id)}
                          className="cursor-pointer rounded bg-[var(--danger)] px-2.5 py-0.5 font-medium text-white hover:brightness-95 disabled:opacity-50"
                        >
                          {deletingId === editingAccount.id ? '移除中…' : '确认移除'}
                        </button>
                      </div>
                    </div>
                  )}
                </div>

                {editingStatus?.last_error && (
                  <div
                    role="alert"
                    className="flex items-start gap-2 rounded-lg border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3 py-2.5 text-xs leading-relaxed text-[var(--danger)]"
                  >
                    <AlertCircle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                    <div className="min-w-0 break-words">
                      <span className="font-medium">当前连接异常：</span>
                      {editingStatus.last_error}
                      <span className="block opacity-85">
                        如果是授权码失效，请在下方输入新的授权码后点击「保存并重新连接」。
                      </span>
                    </div>
                  </div>
                )}

                {/* 更新授权码 / 应用密码（编辑模式置顶） */}
                <div>
                  <div className="mb-1.5 flex items-center justify-between gap-2">
                    <label
                      htmlFor={secretId}
                      className="text-xs font-medium text-[var(--text-primary)]"
                    >
                      更新{activePreset.secretLabel}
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
                      placeholder="输入新的授权码 / 应用密码（留空则保留现有凭证）"
                      className={`${INPUT_CLS} pr-9 font-mono`}
                    />
                    <button
                      type="button"
                      onClick={() => setShowSecret((v) => !v)}
                      aria-label={showSecret ? '隐藏密码' : '显示密码'}
                      className="absolute right-2 top-1/2 -translate-y-1/2 cursor-pointer rounded p-1 text-[var(--text-muted)] transition hover:text-[var(--text-primary)]"
                    >
                      {showSecret ? (
                        <EyeOff className="h-3.5 w-3.5" />
                      ) : (
                        <Eye className="h-3.5 w-3.5" />
                      )}
                    </button>
                  </div>
                  <p className="mt-1.5 text-[11px] leading-relaxed text-[var(--text-muted)]">
                    {activePreset.secretHint} 新凭证仅保存在服务端独立 0600 文件中。
                  </p>
                </div>

                {/* 可选修改邮箱地址与服务商预设 */}
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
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
                      value={emailAddr}
                      onChange={(e) => handleEmailChange(e.target.value)}
                      className={INPUT_CLS}
                    />
                  </div>
                  <div>
                    <label
                      htmlFor={nameInputId}
                      className="mb-1.5 block text-xs font-medium text-[var(--text-secondary)]"
                    >
                      显示名称
                    </label>
                    <input
                      id={nameInputId}
                      value={displayName}
                      onChange={(e) => setDisplayName(e.target.value)}
                      placeholder="例如：工作邮箱"
                      className={INPUT_CLS}
                    />
                  </div>
                </div>
              </>
            ) : (
              <>
                <div>
                  <div className="mb-2 text-xs font-medium text-[var(--text-secondary)]">
                    选择邮箱类型
                  </div>
                  <div className="flex flex-wrap gap-1.5">
                    {PRESETS.map((p) => (
                      <button
                        key={p.key}
                        type="button"
                        onClick={() => applyPreset(p.key, true)}
                        className={`cursor-pointer rounded-lg border px-2.5 py-1 text-[11px] font-medium transition ${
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
                    autoFocus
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
                      placeholder="粘贴应用密码或授权码（仅保存在你的服务端）"
                      className={`${INPUT_CLS} pr-9 font-mono`}
                    />
                    <button
                      type="button"
                      onClick={() => setShowSecret((v) => !v)}
                      aria-label={showSecret ? '隐藏密码' : '显示密码'}
                      className="absolute right-2 top-1/2 -translate-y-1/2 cursor-pointer rounded p-1 text-[var(--text-muted)] transition hover:text-[var(--text-primary)]"
                    >
                      {showSecret ? (
                        <EyeOff className="h-3.5 w-3.5" />
                      ) : (
                        <Eye className="h-3.5 w-3.5" />
                      )}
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
                  <div
                    className="flex flex-wrap items-center gap-2"
                    role="group"
                    aria-label="选择邮箱卡片颜色"
                  >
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
                              ? 'scale-110 ring-2 ring-[var(--text-primary)]/70 ring-offset-2 ring-offset-[var(--bg-canvas)]'
                              : 'opacity-80 hover:scale-110 hover:opacity-100'
                          }`}
                          style={{ backgroundColor: opt.dot }}
                        />
                      );
                    })}
                  </div>
                </div>
              </>
            )}

            {/* 可折叠服务器设置 */}
            <div className="rounded-xl border border-[var(--border)] bg-[var(--bg-subtle)]/45">
              <button
                type="button"
                aria-expanded={showAdvanced}
                onClick={() => setShowAdvanced((v) => !v)}
                className="flex w-full cursor-pointer items-center justify-between gap-2 px-3.5 py-2.5 text-left text-xs transition hover:bg-[var(--bg-subtle)]"
              >
                <span className="inline-flex items-center gap-1.5 font-medium text-[var(--text-secondary)]">
                  {showAdvanced ? (
                    <ChevronDown className="h-3.5 w-3.5" />
                  ) : (
                    <ChevronRight className="h-3.5 w-3.5" />
                  )}
                  服务器设置
                </span>
                {!showAdvanced && (
                  <span className="truncate font-mono text-[10.5px] text-[var(--text-muted)]">
                    {serverSummary}
                  </span>
                )}
              </button>

              {showAdvanced && (
                <div className="space-y-3 border-t border-[var(--border)] px-3.5 pb-3.5 pt-3">
                  {isEditing && (
                    <div>
                      <div className="mb-1.5 text-[11px] font-medium text-[var(--text-muted)]">
                        快速套用服务商预设
                      </div>
                      <div className="flex flex-wrap gap-1.5">
                        {PRESETS.map((p) => (
                          <button
                            key={p.key}
                            type="button"
                            onClick={() => applyPreset(p.key, true)}
                            className={`cursor-pointer rounded-md border px-2 py-0.5 text-[11px] font-medium transition ${
                              presetKey === p.key
                                ? 'border-[var(--accent)]/35 bg-[var(--accent-soft)] text-[var(--accent-text)]'
                                : 'border-[var(--border)] bg-[var(--bg-canvas)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                            }`}
                          >
                            {p.label}
                          </button>
                        ))}
                      </div>
                    </div>
                  )}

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
                        内部标识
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

                  {presetKey === 'custom' && (
                    <div>
                      <label
                        htmlFor={protocolId}
                        className="mb-1 block text-xs font-medium text-[var(--text-secondary)]"
                      >
                        协议类型
                      </label>
                      <select
                        id={protocolId}
                        value={protocol}
                        onChange={(e) => setProtocol(e.target.value as ProtocolKind)}
                        className={INPUT_CLS}
                      >
                        <option value="imap_smtp">IMAP / SMTP</option>
                        <option value="jmap">JMAP</option>
                      </select>
                    </div>
                  )}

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

                      <label className="flex cursor-pointer items-center gap-2 text-xs text-[var(--text-secondary)]">
                        <input
                          type="checkbox"
                          checked={imapTls}
                          onChange={(e) => setImapTls(e.target.checked)}
                          className="h-3.5 w-3.5 rounded"
                        />
                        <span>IMAP 启用 SSL/TLS 加密</span>
                      </label>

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

                  {protocol === 'imap_smtp' && (
                    <div>
                      <label
                        htmlFor={proxyId}
                        className="mb-1 block text-xs font-medium text-[var(--text-secondary)]"
                      >
                        网络代理（可选）
                      </label>
                      <input
                        id={proxyId}
                        value={proxy}
                        onChange={(e) => {
                          setProxy(e.target.value);
                          setProxyTouched(true);
                        }}
                        placeholder="socks5h://100.68.137.116:7895 或 http://127.0.0.1:7890"
                        className={`${INPUT_CLS} font-mono`}
                      />
                      <p className="mt-1 text-[10.5px] leading-relaxed text-[var(--text-muted)]">
                        留空直连；支持 socks5h:// / socks5:// / http://（域名由代理远端解析），仅该邮箱收发流量走代理。
                      </p>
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
                className="flex items-start gap-2 rounded-lg border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger)]"
              >
                <AlertCircle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                <span className="break-words">{error}</span>
              </div>
            )}
            {success && (
              <div
                role="status"
                className="flex items-center gap-2 rounded-lg border border-[var(--success-border)] bg-[var(--success-soft)] px-3 py-2 text-xs text-[var(--success)]"
              >
                <CheckCircle2 className="h-3.5 w-3.5 shrink-0" />
                <span>{success}</span>
              </div>
            )}

            <div className="flex justify-end gap-2 border-t border-[var(--border)] pt-4">
              <button
                type="button"
                onClick={onClose}
                className="cursor-pointer rounded-lg px-3.5 py-2 text-xs font-medium text-[var(--text-secondary)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
              >
                关闭
              </button>
              <button
                type="submit"
                disabled={busy}
                className="cursor-pointer rounded-lg bg-[var(--accent)] px-4 py-2 text-xs font-medium text-white shadow-xs transition hover:bg-[var(--accent-hover)] disabled:opacity-50"
              >
                {busy ? '连接验证中…' : isEditing ? '保存并重新连接' : '连接邮箱'}
              </button>
            </div>
          </form>
        </div>
      </div>
    </ModalDialog>
  );
}
