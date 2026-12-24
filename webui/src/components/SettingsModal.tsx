import { useId, useMemo, useState } from 'react';
import { Check, ChevronDown, Monitor, Moon, Pencil, Search, Sun, X } from 'lucide-react';
import type { AccountSummary } from '../types';
import {
  getNotificationPermission,
  getNotificationSupport,
  playNotificationChime,
  requestNotificationPermission,
  showDesktopNotification,
} from '../notifications';
import {
  ACCOUNT_COLOR_OPTIONS,
  getAccountLabel,
  getAccountTone,
  type AccountColorKey,
  type ThemeMode,
  type UserPreferences,
} from '../ui';
import { ModalDialog } from './ModalDialog';

interface Props {
  theme: ThemeMode;
  prefs: UserPreferences;
  accounts?: AccountSummary[];
  onChangeTheme: (mode: ThemeMode) => void;
  onChangePrefs: (next: UserPreferences) => void;
  onConfigureAccount?: (accountId: string) => void;
  onAddAccount?: () => void;
  onRenameAccount?: (accountId: string, displayName: string) => Promise<void>;
  onClose: () => void;
}

type SettingsTab = 'appearance' | 'accounts' | 'notifications' | 'privacy';

const TABS: Array<{ id: SettingsTab; label: string }> = [
  { id: 'appearance', label: '外观' },
  { id: 'accounts', label: '邮箱' },
  { id: 'notifications', label: '通知' },
  { id: 'privacy', label: '隐私' },
];

const THEME_OPTIONS: Array<{ value: ThemeMode; label: string; icon: typeof Sun }> = [
  { value: 'light', label: '浅色', icon: Sun },
  { value: 'dark', label: '深色', icon: Moon },
  { value: 'system', label: '系统', icon: Monitor },
];

function Switch({
  checked,
  labelledBy,
  onToggle,
}: {
  checked: boolean;
  labelledBy: string;
  onToggle: () => void;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-labelledby={labelledBy}
      onClick={onToggle}
      className={`relative inline-flex h-[22px] w-10 shrink-0 cursor-pointer items-center rounded-full p-0.5 transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--accent)] focus-visible:ring-offset-2 focus-visible:ring-offset-[var(--bg-canvas)] ${
        checked ? 'bg-[var(--accent)]' : 'bg-[var(--border-strong)]'
      }`}
    >
      <span
        className={`inline-block h-[18px] w-[18px] transform rounded-full bg-white shadow-xs transition-transform ${
          checked ? 'translate-x-[18px]' : 'translate-x-0'
        }`}
      />
    </button>
  );
}

export function SettingsModal({
  theme,
  prefs,
  accounts = [],
  onChangeTheme,
  onChangePrefs,
  onConfigureAccount,
  onAddAccount,
  onRenameAccount,
  onClose,
}: Props) {
  const titleId = useId();
  const autoLoadLabelId = useId();
  const tintCardsLabelId = useId();
  const desktopNotifLabelId = useId();
  const notifyHiddenLabelId = useId();
  const soundLabelId = useId();

  const [activeTab, setActiveTab] = useState<SettingsTab>('appearance');
  const [editingLabelId, setEditingLabelId] = useState<string | null>(null);
  const [labelDraft, setLabelDraft] = useState('');
  const [expandedColorId, setExpandedColorId] = useState<string | null>(null);
  const [senderFilter, setSenderFilter] = useState('');
  const notifSupport = getNotificationSupport();
  const [notifPerm, setNotifPerm] = useState<NotificationPermission | 'unsupported'>(() =>
    getNotificationPermission(),
  );

  const handleEnableDesktopNotif = async () => {
    const res = await requestNotificationPermission();
    setNotifPerm(res);
    if (res === 'granted') {
      onChangePrefs({ ...prefs, desktopNotifications: true });
      showDesktopNotification({
        title: 'Pigeon 通知已开启',
        body: '收到新邮件时会在这里提醒你',
        tag: 'pigeon-test',
      });
    }
  };

  const filteredSenders = useMemo(() => {
    const q = senderFilter.trim().toLowerCase();
    if (!q) return prefs.trustedSenders;
    return prefs.trustedSenders.filter((addr) => addr.toLowerCase().includes(q));
  }, [prefs.trustedSenders, senderFilter]);

  const switchTab = (tab: SettingsTab) => {
    setActiveTab(tab);
    setEditingLabelId(null);
    setExpandedColorId(null);
  };

  const toggleAutoLoad = () => {
    onChangePrefs({ ...prefs, autoLoadImages: !prefs.autoLoadImages });
  };

  const toggleTintCards = () => {
    onChangePrefs({ ...prefs, tintCardsByAccount: !prefs.tintCardsByAccount });
  };

  const setAccountColor = (accountId: string, color: AccountColorKey) => {
    onChangePrefs({
      ...prefs,
      accountColors: { ...prefs.accountColors, [accountId]: color },
    });
  };

  const commitAccountLabel = (accountId: string, value: string) => {
    const trimmed = value.trim();
    setEditingLabelId(null);
    if (trimmed && onRenameAccount) {
      void onRenameAccount(accountId, trimmed);
      return;
    }
    const nextLabels = { ...prefs.accountLabels };
    if (trimmed) {
      nextLabels[accountId] = trimmed;
    } else {
      delete nextLabels[accountId];
    }
    onChangePrefs({ ...prefs, accountLabels: nextLabels });
  };

  const removeSender = (addr: string) => {
    onChangePrefs({
      ...prefs,
      trustedSenders: prefs.trustedSenders.filter((s) => s !== addr),
    });
  };

  const clearSenders = () => {
    onChangePrefs({ ...prefs, trustedSenders: [] });
    setSenderFilter('');
  };

  return (
    <ModalDialog open onClose={onClose} labelledBy={titleId} maxWidthClass="max-w-[520px]">
      <div className="flex max-h-[86vh] flex-col bg-[var(--bg-rail)]">
        {/* 顶栏 + 分类 Tab */}
        <header className="shrink-0 border-b border-[var(--border)] bg-[var(--bg-canvas)]">
          <div className="flex items-start justify-between px-5 pb-2 pt-4">
            <div>
              <h2
                id={titleId}
                className="text-[15px] font-semibold tracking-[-0.015em] text-[var(--text-primary)]"
              >
                偏好设置
              </h2>
              <p className="mt-0.5 text-[11.5px] text-[var(--text-muted)]">
                保存在当前浏览器，修改立即生效
              </p>
            </div>
            <button
              type="button"
              onClick={onClose}
              aria-label="关闭偏好设置"
              className="rounded-lg p-1.5 text-[var(--text-muted)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
            >
              <X className="h-4 w-4" />
            </button>
          </div>

          <div
            role="tablist"
            aria-label="偏好设置分类"
            className="flex items-center gap-5 px-5"
          >
            {TABS.map((tab) => {
              const active = activeTab === tab.id;
              return (
                <button
                  key={tab.id}
                  id={`settings-tab-${tab.id}`}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  aria-controls={`settings-panel-${tab.id}`}
                  onClick={() => switchTab(tab.id)}
                  className={`relative cursor-pointer py-2 text-[13px] font-medium transition ${
                    active
                      ? 'text-[var(--text-primary)]'
                      : 'text-[var(--text-muted)] hover:text-[var(--text-primary)]'
                  }`}
                >
                  {tab.label}
                  {active && (
                    <span
                      className="absolute inset-x-0 bottom-0 h-0.5 rounded-full bg-[var(--accent)]"
                      aria-hidden="true"
                    />
                  )}
                </button>
              );
            })}
          </div>
        </header>

        {/* Tab 内容区（固定最小高度避免切换跳动） */}
        <div
          id={`settings-panel-${activeTab}`}
          role="tabpanel"
          aria-labelledby={`settings-tab-${activeTab}`}
          className="min-h-[340px] max-h-[65vh] flex-1 overflow-y-auto px-5 py-5"
        >
          {activeTab === 'appearance' && (
            <div className="divide-y divide-[var(--border)] rounded-xl border border-[var(--border)] bg-[var(--bg-canvas)]">
              <div className="flex items-center justify-between gap-4 px-4 py-3.5">
                <span className="text-[13px] font-medium text-[var(--text-primary)]">
                  外观主题
                </span>
                <div className="inline-flex shrink-0 rounded-lg bg-[var(--bg-subtle)] p-0.5">
                  {THEME_OPTIONS.map((opt) => {
                    const Icon = opt.icon;
                    const active = theme === opt.value;
                    return (
                      <button
                        key={opt.value}
                        type="button"
                        aria-pressed={active}
                        onClick={() => onChangeTheme(opt.value)}
                        className={`inline-flex cursor-pointer items-center gap-1 rounded-md px-2.5 py-1 text-xs font-medium transition ${
                          active
                            ? 'bg-[var(--bg-canvas)] text-[var(--text-primary)] shadow-[0_1px_2px_rgba(0,0,0,0.06)]'
                            : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                        }`}
                      >
                        <Icon className="h-3.5 w-3.5" />
                        <span>{opt.label}</span>
                      </button>
                    );
                  })}
                </div>
              </div>

              <div className="flex items-center justify-between gap-4 px-4 py-3.5">
                <div className="min-w-0">
                  <span
                    id={tintCardsLabelId}
                    className="block text-[13px] font-medium text-[var(--text-primary)]"
                  >
                    邮件卡片按邮箱着色
                  </span>
                  <p className="mt-0.5 text-[11.5px] text-[var(--text-muted)]">
                    为卡片叠加对应邮箱的淡色调底色
                  </p>
                </div>
                <Switch
                  checked={prefs.tintCardsByAccount}
                  labelledBy={tintCardsLabelId}
                  onToggle={toggleTintCards}
                />
              </div>
            </div>
          )}

          {activeTab === 'accounts' && (
            accounts.length === 0 ? (
              <div className="space-y-3 rounded-xl border border-[var(--border)] bg-[var(--bg-canvas)] px-4 py-10 text-center">
                <p className="text-xs text-[var(--text-muted)]">暂未接入邮箱账号</p>
                {onAddAccount && (
                  <button
                    type="button"
                    onClick={onAddAccount}
                    className="cursor-pointer rounded-lg bg-[var(--accent)] px-3.5 py-1.5 text-xs font-medium text-white transition hover:bg-[var(--accent-hover)]"
                  >
                    添加邮箱
                  </button>
                )}
              </div>
            ) : (
              <div>
                <div className="mb-2.5 flex items-center justify-between gap-2 px-1">
                  <p className="text-[11.5px] text-[var(--text-muted)]">
                    点击名称改名，点击「配置」更新授权码或服务器
                  </p>
                  {onAddAccount && (
                    <button
                      type="button"
                      onClick={onAddAccount}
                      className="shrink-0 cursor-pointer text-[11.5px] font-medium text-[var(--accent-text)] hover:underline"
                    >
                      + 添加邮箱
                    </button>
                  )}
                </div>
                <div className="divide-y divide-[var(--border)] rounded-xl border border-[var(--border)] bg-[var(--bg-canvas)]">
                  {accounts.map((acc) => {
                    const accTone = getAccountTone(acc.id, prefs.accountColors);
                    const displayLabel = getAccountLabel(acc, prefs.accountLabels);
                    const isEditing = editingLabelId === acc.id;
                    const isColorOpen = expandedColorId === acc.id;

                    return (
                      <div key={acc.id} className="px-4 py-3">
                        <div className="flex items-center justify-between gap-3">
                          <div className="min-w-0 flex-1">
                            {isEditing ? (
                              <input
                                type="text"
                                autoFocus
                                value={labelDraft}
                                placeholder={acc.display_name || acc.id}
                                aria-label={`编辑 ${acc.email.address} 显示名称`}
                                onChange={(e) => setLabelDraft(e.target.value)}
                                onBlur={() => commitAccountLabel(acc.id, labelDraft)}
                                onKeyDown={(e) => {
                                  if (e.key === 'Enter') {
                                    e.preventDefault();
                                    e.currentTarget.blur();
                                  } else if (e.key === 'Escape') {
                                    e.preventDefault();
                                    e.stopPropagation();
                                    setEditingLabelId(null);
                                  }
                                }}
                                className="w-full rounded-md border border-[var(--accent)] bg-[var(--bg-canvas)] px-2 py-0.5 text-[13px] font-medium text-[var(--text-primary)] outline-none ring-2 ring-[var(--accent)]/15"
                              />
                            ) : (
                              <button
                                type="button"
                                title="点击修改显示名称"
                                onClick={() => {
                                  setEditingLabelId(acc.id);
                                  setLabelDraft(displayLabel);
                                }}
                                className="group inline-flex max-w-full cursor-pointer items-center gap-1.5 rounded-md py-0.5 text-left transition hover:text-[var(--accent-text)]"
                              >
                                <span className="truncate text-[13px] font-medium text-[var(--text-primary)] group-hover:text-[var(--accent-text)]">
                                  {displayLabel}
                                </span>
                                <Pencil className="h-3 w-3 shrink-0 text-[var(--text-muted)] opacity-50 transition group-hover:opacity-100" />
                              </button>
                            )}
                            <div className="truncate text-[11.5px] text-[var(--text-muted)]">
                              {acc.email.address}
                            </div>
                          </div>

                          <div className="flex shrink-0 items-center gap-1.5">
                            <button
                              type="button"
                              aria-expanded={isColorOpen}
                              aria-label={`${displayLabel} 颜色：${accTone.label}`}
                              onClick={() => setExpandedColorId(isColorOpen ? null : acc.id)}
                              className="inline-flex shrink-0 cursor-pointer items-center gap-1.5 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)]/55 px-2.5 py-1.5 text-xs font-medium text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                            >
                              <span
                                className="h-2.5 w-2.5 shrink-0 rounded-full"
                                style={{ backgroundColor: accTone.dot }}
                                aria-hidden="true"
                              />
                              <span>{accTone.label}</span>
                              <ChevronDown
                                className={`h-3.5 w-3.5 text-[var(--text-muted)] transition-transform ${
                                  isColorOpen ? 'rotate-180' : ''
                                }`}
                              />
                            </button>
                            {onConfigureAccount && (
                              <button
                                type="button"
                                onClick={() => onConfigureAccount(acc.id)}
                                className="shrink-0 cursor-pointer rounded-lg border border-[var(--border)] bg-[var(--bg-canvas)] px-2.5 py-1.5 text-xs font-medium text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                              >
                                配置
                              </button>
                            )}
                          </div>
                        </div>

                        {isColorOpen && (
                          <div className="mt-2.5 flex items-center justify-between gap-2 rounded-lg bg-[var(--bg-subtle)]/65 px-3 py-2">
                            <span className="text-[11px] text-[var(--text-muted)]">选择颜色</span>
                            <div
                              className="flex shrink-0 items-center gap-2"
                              role="group"
                              aria-label={`${displayLabel} 可选颜色`}
                            >
                              {ACCOUNT_COLOR_OPTIONS.map((opt) => {
                                const selected = accTone.key === opt.key;
                                return (
                                  <button
                                    key={opt.key}
                                    type="button"
                                    title={opt.label}
                                    aria-label={`设置 ${displayLabel} 颜色为${opt.label}`}
                                    aria-pressed={selected}
                                    onClick={() => setAccountColor(acc.id, opt.key)}
                                    className="flex h-6 w-6 cursor-pointer items-center justify-center rounded-full transition hover:scale-105"
                                    style={{ backgroundColor: opt.dot }}
                                  >
                                    {selected && (
                                      <Check className="h-3.5 w-3.5 stroke-[2.75] text-white" />
                                    )}
                                  </button>
                                );
                              })}
                            </div>
                          </div>
                        )}
                      </div>
                    );
                  })}
                </div>
              </div>
            )
          )}

          {activeTab === 'notifications' && (
            <div className="space-y-5">
              {/* 系统桌面通知 */}
              <section>
                <h3 className="mb-2 px-1 text-[11.5px] font-medium text-[var(--text-muted)]">
                  系统桌面通知
                </h3>
                <div className="divide-y divide-[var(--border)] rounded-xl border border-[var(--border)] bg-[var(--bg-canvas)]">
                  {notifSupport === 'supported' && notifPerm === 'granted' ? (
                    <div className="flex items-center justify-between gap-4 px-4 py-3.5">
                      <div className="min-w-0">
                        <span
                          id={desktopNotifLabelId}
                          className="block text-[13px] font-medium text-[var(--text-primary)]"
                        >
                          新邮件桌面通知
                        </span>
                        <p className="mt-0.5 text-[11.5px] text-[var(--text-muted)]">
                          收到新邮件时弹出系统横幅提醒
                        </p>
                      </div>
                      <div className="flex shrink-0 items-center gap-2">
                        <button
                          type="button"
                          onClick={() =>
                            showDesktopNotification({
                              title: 'Pigeon 测试通知',
                              body: '桌面通知工作正常',
                              tag: 'pigeon-test',
                            })
                          }
                          className="cursor-pointer rounded-md border border-[var(--border)] bg-[var(--bg-subtle)]/60 px-2 py-1 text-[11px] font-medium text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                        >
                          测试
                        </button>
                        <Switch
                          checked={prefs.desktopNotifications}
                          labelledBy={desktopNotifLabelId}
                          onToggle={() =>
                            onChangePrefs({
                              ...prefs,
                              desktopNotifications: !prefs.desktopNotifications,
                            })
                          }
                        />
                      </div>
                    </div>
                  ) : notifSupport === 'supported' && notifPerm === 'default' ? (
                    <div className="flex items-center justify-between gap-4 px-4 py-3.5">
                      <div className="min-w-0">
                        <span className="block text-[13px] font-medium text-[var(--text-primary)]">
                          新邮件桌面通知
                        </span>
                        <p className="mt-0.5 text-[11.5px] text-[var(--text-muted)]">
                          授权后可在收到新邮件时弹出系统提醒
                        </p>
                      </div>
                      <button
                        type="button"
                        onClick={() => void handleEnableDesktopNotif()}
                        className="shrink-0 cursor-pointer rounded-lg bg-[var(--accent)] px-3 py-1.5 text-xs font-medium text-white transition hover:bg-[var(--accent-hover)]"
                      >
                        开启通知
                      </button>
                    </div>
                  ) : notifSupport === 'supported' && notifPerm === 'denied' ? (
                    <div className="px-4 py-3.5">
                      <span className="block text-[13px] font-medium text-[var(--text-primary)]">
                        新邮件桌面通知
                      </span>
                      <p className="mt-1 text-[11.5px] leading-relaxed text-[var(--text-muted)]">
                        已被浏览器禁止。请在地址栏左侧的站点权限设置中重新允许「通知」。
                      </p>
                    </div>
                  ) : notifSupport === 'insecure_context' ? (
                    <div className="px-4 py-3.5">
                      <span className="block text-[13px] font-medium text-[var(--text-primary)]">
                        新邮件桌面通知（需 HTTPS）
                      </span>
                      <p className="mt-1 text-[11.5px] leading-relaxed text-[var(--text-muted)]">
                        当前通过 HTTP 访问，浏览器出于安全限制不允许弹出系统通知；但下方的提示音、标签页未读数和图标红点仍可正常提醒。改为 HTTPS（例如{' '}
                        <span className="font-mono text-[11px]">tailscale serve</span>）或通过{' '}
                        <span className="font-mono text-[11px]">localhost</span> 打开即可开启系统通知。
                      </p>
                    </div>
                  ) : (
                    <div className="px-4 py-3.5">
                      <span className="block text-[13px] font-medium text-[var(--text-primary)]">
                        新邮件桌面通知
                      </span>
                      <p className="mt-1 text-[11.5px] text-[var(--text-muted)]">
                        当前浏览器不支持系统通知。
                      </p>
                    </div>
                  )}

                  <div className="flex items-center justify-between gap-4 px-4 py-3.5">
                    <div className="min-w-0">
                      <span
                        id={notifyHiddenLabelId}
                        className="block text-[13px] font-medium text-[var(--text-primary)]"
                      >
                        仅在后台时提醒
                      </span>
                      <p className="mt-0.5 text-[11.5px] text-[var(--text-muted)]">
                        开启后仅在切到其他标签页或应用时触发提醒
                      </p>
                    </div>
                    <Switch
                      checked={prefs.notifyOnlyWhenHidden}
                      labelledBy={notifyHiddenLabelId}
                      onToggle={() =>
                        onChangePrefs({
                          ...prefs,
                          notifyOnlyWhenHidden: !prefs.notifyOnlyWhenHidden,
                        })
                      }
                    />
                  </div>
                </div>
              </section>

              {/* 提示音与标签页角标 */}
              <section>
                <h3 className="mb-2 px-1 text-[11.5px] font-medium text-[var(--text-muted)]">
                  提示音与标签页角标
                </h3>
                <div className="divide-y divide-[var(--border)] rounded-xl border border-[var(--border)] bg-[var(--bg-canvas)]">
                  <div className="flex items-center justify-between gap-4 px-4 py-3.5">
                    <div className="min-w-0">
                      <span
                        id={soundLabelId}
                        className="block text-[13px] font-medium text-[var(--text-primary)]"
                      >
                        新邮件提示音
                      </span>
                      <p className="mt-0.5 text-[11.5px] text-[var(--text-muted)]">
                        HTTP 与 HTTPS 均可使用
                      </p>
                    </div>
                    <div className="flex shrink-0 items-center gap-2">
                      <button
                        type="button"
                        onClick={() => playNotificationChime()}
                        className="cursor-pointer rounded-md border border-[var(--border)] bg-[var(--bg-subtle)]/60 px-2 py-1 text-[11px] font-medium text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                      >
                        试听
                      </button>
                      <Switch
                        checked={prefs.notificationSound}
                        labelledBy={soundLabelId}
                        onToggle={() =>
                          onChangePrefs({
                            ...prefs,
                            notificationSound: !prefs.notificationSound,
                          })
                        }
                      />
                    </div>
                  </div>
                  <div className="px-4 py-3 text-[11.5px] leading-relaxed text-[var(--text-muted)]">
                    浏览器标签页会自动显示未读数（例如{' '}
                    <span className="font-mono text-[11px]">(3) Pigeon</span>
                    ），后台收到新邮件时图标右上角会亮起红点。
                  </div>
                </div>
              </section>
            </div>
          )}

          {activeTab === 'privacy' && (
            <div className="space-y-5">
              {/* 外链图片开关 */}
              <div className="flex items-center justify-between gap-4 rounded-xl border border-[var(--border)] bg-[var(--bg-canvas)] px-4 py-3.5">
                <div className="min-w-0">
                  <span
                    id={autoLoadLabelId}
                    className="block text-[13px] font-medium text-[var(--text-primary)]"
                  >
                    默认自动加载外链图片
                  </span>
                  <p className="mt-0.5 text-[11.5px] text-[var(--text-muted)]">
                    关闭可拦截追踪像素，阅读时仍可单封显示
                  </p>
                </div>
                <Switch
                  checked={prefs.autoLoadImages}
                  labelledBy={autoLoadLabelId}
                  onToggle={toggleAutoLoad}
                />
              </div>

              {/* 信任发件人纵向列表 */}
              <section>
                <div className="mb-2 flex items-center justify-between px-1">
                  <h3 className="text-[11.5px] font-medium text-[var(--text-muted)]">
                    信任发件人（{prefs.trustedSenders.length}）
                  </h3>
                  {prefs.trustedSenders.length > 0 && (
                    <button
                      type="button"
                      onClick={clearSenders}
                      className="cursor-pointer text-[11.5px] font-medium text-[var(--danger)] transition hover:underline"
                    >
                      清空全部
                    </button>
                  )}
                </div>

                <div className="overflow-hidden rounded-xl border border-[var(--border)] bg-[var(--bg-canvas)]">
                  {prefs.trustedSenders.length > 5 && (
                    <div className="flex items-center gap-2 border-b border-[var(--border)] px-3.5 py-2">
                      <Search className="h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]" />
                      <input
                        type="text"
                        value={senderFilter}
                        onChange={(e) => setSenderFilter(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === 'Escape' && senderFilter) {
                            e.preventDefault();
                            e.stopPropagation();
                            setSenderFilter('');
                          }
                        }}
                        placeholder="筛选发件人…"
                        aria-label="筛选信任发件人"
                        className="min-w-0 flex-1 bg-transparent text-xs text-[var(--text-primary)] outline-none placeholder:text-[var(--text-muted)]"
                      />
                      {senderFilter && (
                        <button
                          type="button"
                          aria-label="清除筛选"
                          onClick={() => setSenderFilter('')}
                          className="cursor-pointer rounded p-0.5 text-[var(--text-muted)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                        >
                          <X className="h-3 w-3" />
                        </button>
                      )}
                    </div>
                  )}

                  {prefs.trustedSenders.length === 0 ? (
                    <p className="px-4 py-8 text-center text-xs text-[var(--text-muted)]">
                      暂无信任发件人，在阅读邮件时点击「信任发件人」会自动加入此列表
                    </p>
                  ) : filteredSenders.length === 0 ? (
                    <p className="px-4 py-6 text-center text-xs text-[var(--text-muted)]">
                      没有匹配的发件人
                    </p>
                  ) : (
                    <ul className="divide-y divide-[var(--border)]">
                      {filteredSenders.map((addr) => (
                        <li
                          key={addr}
                          className="flex items-center justify-between gap-3 px-4 py-2.5 transition hover:bg-[var(--bg-subtle)]/45"
                        >
                          <span
                            title={addr}
                            className="min-w-0 flex-1 truncate font-mono text-xs text-[var(--text-primary)]"
                          >
                            {addr}
                          </span>
                          <button
                            type="button"
                            aria-label={`移除信任发件人 ${addr}`}
                            onClick={() => removeSender(addr)}
                            className="shrink-0 cursor-pointer rounded-md px-2 py-1 text-xs font-medium text-[var(--text-muted)] transition hover:bg-[var(--danger-soft)] hover:text-[var(--danger)]"
                          >
                            移除
                          </button>
                        </li>
                      ))}
                    </ul>
                  )}
                </div>
              </section>
            </div>
          )}
        </div>
      </div>
    </ModalDialog>
  );
}
