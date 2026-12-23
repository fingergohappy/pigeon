import { useId, useState } from 'react';
import { Check, ChevronDown, Monitor, Moon, Pencil, Sun, X } from 'lucide-react';
import type { AccountSummary } from '../types';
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
  onClose: () => void;
}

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
  onClose,
}: Props) {
  const titleId = useId();
  const autoLoadLabelId = useId();
  const tintCardsLabelId = useId();

  const [editingLabelId, setEditingLabelId] = useState<string | null>(null);
  const [labelDraft, setLabelDraft] = useState('');
  const [expandedColorId, setExpandedColorId] = useState<string | null>(null);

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
    const nextLabels = { ...prefs.accountLabels };
    if (trimmed) {
      nextLabels[accountId] = trimmed;
    } else {
      delete nextLabels[accountId];
    }
    onChangePrefs({ ...prefs, accountLabels: nextLabels });
    setEditingLabelId(null);
  };

  const removeSender = (addr: string) => {
    onChangePrefs({
      ...prefs,
      trustedSenders: prefs.trustedSenders.filter((s) => s !== addr),
    });
  };

  const clearSenders = () => {
    onChangePrefs({ ...prefs, trustedSenders: [] });
  };

  return (
    <ModalDialog open onClose={onClose} labelledBy={titleId} maxWidthClass="max-w-[500px]">
      <div className="flex max-h-[86vh] flex-col bg-[var(--bg-rail)]">
        {/* 顶栏 */}
        <header className="flex shrink-0 items-center justify-between border-b border-[var(--border)] bg-[var(--bg-canvas)] px-5 py-3.5">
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
        </header>

        {/* 分组内容 */}
        <div className="min-h-0 flex-1 space-y-5 overflow-y-auto px-5 py-5">
          {/* 外观 */}
          <section>
            <h3 className="mb-2 px-1 text-[11.5px] font-medium text-[var(--text-muted)]">外观</h3>
            <div className="divide-y divide-[var(--border)] rounded-xl border border-[var(--border)] bg-[var(--bg-canvas)]">
              <div className="flex items-center justify-between gap-4 px-4 py-3">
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

              <div className="flex items-center justify-between gap-4 px-4 py-3">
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
          </section>

          {/* 邮箱名称与颜色 */}
          {accounts.length > 0 && (
            <section>
              <h3 className="mb-2 px-1 text-[11.5px] font-medium text-[var(--text-muted)]">
                邮箱名称与颜色
              </h3>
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
            </section>
          )}

          {/* 隐私与图片 */}
          <section>
            <h3 className="mb-2 px-1 text-[11.5px] font-medium text-[var(--text-muted)]">
              隐私与图片
            </h3>
            <div className="divide-y divide-[var(--border)] rounded-xl border border-[var(--border)] bg-[var(--bg-canvas)]">
              <div className="flex items-center justify-between gap-4 px-4 py-3">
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

              <div className="space-y-2.5 px-4 py-3">
                <div className="flex items-center justify-between gap-2">
                  <span className="text-[13px] font-medium text-[var(--text-primary)]">
                    信任发件人
                    <span className="ml-1.5 text-xs font-normal text-[var(--text-muted)]">
                      ({prefs.trustedSenders.length})
                    </span>
                  </span>
                  {prefs.trustedSenders.length > 0 && (
                    <button
                      type="button"
                      onClick={clearSenders}
                      className="cursor-pointer text-xs font-medium text-[var(--danger)] transition hover:underline"
                    >
                      清空
                    </button>
                  )}
                </div>

                {prefs.trustedSenders.length === 0 ? (
                  <p className="text-[11.5px] text-[var(--text-muted)]">
                    在阅读邮件时点击「信任发件人」，该发件人的图片将自动加载
                  </p>
                ) : (
                  <div className="flex flex-wrap gap-1.5">
                    {prefs.trustedSenders.map((addr) => (
                      <span
                        key={addr}
                        className="inline-flex max-w-full items-center gap-1 rounded-full border border-[var(--border)] bg-[var(--bg-subtle)]/70 py-0.5 pl-2.5 pr-1.5 text-[11.5px] text-[var(--text-secondary)]"
                      >
                        <span className="truncate">{addr}</span>
                        <button
                          type="button"
                          aria-label={`移除信任发件人 ${addr}`}
                          onClick={() => removeSender(addr)}
                          className="shrink-0 cursor-pointer rounded-full p-0.5 text-[var(--text-muted)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--danger)]"
                        >
                          <X className="h-3 w-3" />
                        </button>
                      </span>
                    ))}
                  </div>
                )}
              </div>
            </div>
          </section>
        </div>
      </div>
    </ModalDialog>
  );
}
