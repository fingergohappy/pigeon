import { useId } from 'react';
import { Monitor, Moon, Palette, ShieldCheck, SlidersHorizontal, Sun, X } from 'lucide-react';
import type { AccountSummary } from '../types';
import {
  ACCOUNT_COLOR_OPTIONS,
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
  { value: 'system', label: '跟随系统', icon: Monitor },
];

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

  const setAccountLabelDraft = (accountId: string, value: string) => {
    onChangePrefs({
      ...prefs,
      accountLabels: { ...prefs.accountLabels, [accountId]: value },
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
    <ModalDialog open onClose={onClose} labelledBy={titleId} maxWidthClass="max-w-lg">
      <div className="flex max-h-[88vh] flex-col">
        <div className="flex shrink-0 items-center justify-between border-b border-[var(--border)] px-6 py-4">
          <div className="flex items-center gap-3">
            <div className="flex h-8 w-8 items-center justify-center rounded-lg bg-[var(--accent-soft)] text-[var(--accent-text)]">
              <SlidersHorizontal className="h-4 w-4" />
            </div>
            <div>
              <h2 id={titleId} className="text-sm font-semibold text-[var(--text-primary)]">
                偏好设置
              </h2>
              <p className="text-[11px] text-[var(--text-muted)]">保存在当前浏览器，立即生效</p>
            </div>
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

        <div className="min-h-0 flex-1 space-y-6 overflow-y-auto px-6 py-5">
          {/* 外观主题 */}
          <section className="space-y-2.5">
            <h3 className="text-xs font-semibold text-[var(--text-primary)]">外观主题</h3>
            <div className="grid grid-cols-3 gap-1.5 rounded-xl border border-[var(--border)] bg-[var(--bg-subtle)] p-1">
              {THEME_OPTIONS.map((opt) => {
                const Icon = opt.icon;
                const active = theme === opt.value;
                return (
                  <button
                    key={opt.value}
                    type="button"
                    aria-pressed={active}
                    onClick={() => onChangeTheme(opt.value)}
                    className={`flex items-center justify-center gap-1.5 rounded-lg px-3 py-2 text-xs font-medium transition ${
                      active
                        ? 'bg-[var(--bg-canvas)] text-[var(--text-primary)] shadow-xs ring-1 ring-[var(--border)]'
                        : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                    }`}
                  >
                    <Icon className="h-3.5 w-3.5" />
                    <span>{opt.label}</span>
                  </button>
                );
              })}
            </div>
          </section>

          {/* 邮件卡片与邮箱配色 */}
          <section className="space-y-3.5 border-t border-[var(--border)] pt-5">
            <div className="flex items-center gap-2">
              <Palette className="h-4 w-4 text-[var(--text-secondary)]" />
              <h3 className="text-xs font-semibold text-[var(--text-primary)]">邮件卡片与邮箱配色</h3>
            </div>

            <div className="flex items-start justify-between gap-4 rounded-xl border border-[var(--border)] bg-[var(--bg-subtle)]/55 p-3.5">
              <div className="min-w-0 space-y-0.5">
                <span
                  id={tintCardsLabelId}
                  className="block text-[13px] font-medium text-[var(--text-primary)]"
                >
                  邮件卡片按邮箱区分底色
                </span>
                <p className="text-xs leading-relaxed text-[var(--text-muted)]">
                  为每个邮箱的邮件卡片叠加淡色调底色与边框，多账号浏览时一眼区分
                </p>
              </div>
              <button
                type="button"
                role="switch"
                aria-checked={prefs.tintCardsByAccount}
                aria-labelledby={tintCardsLabelId}
                onClick={toggleTintCards}
                className={`relative mt-0.5 inline-flex h-6 w-11 shrink-0 cursor-pointer items-center rounded-full p-0.5 transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--accent)] focus-visible:ring-offset-2 focus-visible:ring-offset-[var(--bg-elevated)] ${
                  prefs.tintCardsByAccount ? 'bg-[var(--accent)]' : 'bg-[var(--border-strong)]'
                }`}
              >
                <span
                  className={`inline-block h-5 w-5 transform rounded-full bg-white shadow-xs transition-transform ${
                    prefs.tintCardsByAccount ? 'translate-x-5' : 'translate-x-0'
                  }`}
                />
              </button>
            </div>

            {accounts.length > 0 && (
              <div className="space-y-2.5">
                {accounts.map((acc) => {
                  const accTone = getAccountTone(acc.id, prefs.accountColors);
                  const fallbackName = acc.display_name || acc.id;
                  const inputValue =
                    acc.id in prefs.accountLabels ? prefs.accountLabels[acc.id] : fallbackName;
                  const labelForAria = inputValue.trim() || fallbackName;
                  return (
                    <div
                      key={acc.id}
                      className="rounded-xl border border-[var(--border)] bg-[var(--bg-canvas)] px-3.5 py-3"
                    >
                      <div className="flex items-center justify-between gap-3">
                        <div className="flex min-w-0 flex-1 items-center gap-2">
                          <span
                            className="h-2.5 w-2.5 shrink-0 rounded-full"
                            style={{ backgroundColor: accTone.dot }}
                            aria-hidden="true"
                          />
                          <input
                            type="text"
                            value={inputValue}
                            placeholder={fallbackName}
                            aria-label={`修改 ${acc.email.address} 的显示名称`}
                            onChange={(e) => setAccountLabelDraft(acc.id, e.target.value)}
                            onBlur={(e) => commitAccountLabel(acc.id, e.target.value)}
                            onKeyDown={(e) => {
                              if (e.key === 'Enter') e.currentTarget.blur();
                            }}
                            className="min-w-0 flex-1 rounded-md border border-transparent bg-[var(--bg-subtle)]/70 px-2 py-1 text-xs font-medium text-[var(--text-primary)] outline-none transition placeholder:text-[var(--text-muted)] hover:border-[var(--border-strong)] focus:border-[var(--accent)] focus:bg-[var(--bg-canvas)] focus:ring-2 focus:ring-[var(--accent)]/15"
                          />
                        </div>
                        <span
                          title={acc.email.address}
                          className="max-w-[44%] shrink-0 truncate text-[11px] text-[var(--text-muted)]"
                        >
                          {acc.email.address}
                        </span>
                      </div>

                      <div className="mt-2.5 flex items-center justify-between gap-2 border-t border-[var(--border)]/60 pt-2.5">
                        <span className="text-[11px] text-[var(--text-muted)]">卡片颜色</span>
                        <div
                          className="flex shrink-0 items-center gap-2"
                          role="group"
                          aria-label={`${labelForAria} 卡片颜色`}
                        >
                          {ACCOUNT_COLOR_OPTIONS.map((opt) => {
                            const selected = accTone.key === opt.key;
                            return (
                              <button
                                key={opt.key}
                                type="button"
                                title={opt.label}
                                aria-label={`设置 ${labelForAria} 颜色为${opt.label}`}
                                aria-pressed={selected}
                                onClick={() => setAccountColor(acc.id, opt.key)}
                                className={`h-4 w-4 cursor-pointer rounded-full transition ${
                                  selected
                                    ? 'scale-110 ring-2 ring-[var(--text-primary)]/75 ring-offset-2 ring-offset-[var(--bg-canvas)]'
                                    : 'opacity-80 hover:scale-110 hover:opacity-100'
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
              </div>
            )}
          </section>

          {/* 外链图片与隐私 */}
          <section className="space-y-4 border-t border-[var(--border)] pt-5">
            <div className="flex items-center gap-2">
              <ShieldCheck className="h-4 w-4 text-[var(--text-secondary)]" />
              <h3 className="text-xs font-semibold text-[var(--text-primary)]">外链图片与隐私</h3>
            </div>

            <div className="flex items-start justify-between gap-4 rounded-xl border border-[var(--border)] bg-[var(--bg-subtle)]/55 p-3.5">
              <div className="min-w-0 space-y-0.5">
                <span
                  id={autoLoadLabelId}
                  className="block text-[13px] font-medium text-[var(--text-primary)]"
                >
                  默认自动加载邮件外链图片
                </span>
                <p className="text-xs leading-relaxed text-[var(--text-muted)]">
                  开启后阅读邮件时自动显示外链图片；关闭可拦截追踪像素
                </p>
              </div>
              <button
                type="button"
                role="switch"
                aria-checked={prefs.autoLoadImages}
                aria-labelledby={autoLoadLabelId}
                onClick={toggleAutoLoad}
                className={`relative mt-0.5 inline-flex h-6 w-11 shrink-0 cursor-pointer items-center rounded-full p-0.5 transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--accent)] focus-visible:ring-offset-2 focus-visible:ring-offset-[var(--bg-elevated)] ${
                  prefs.autoLoadImages ? 'bg-[var(--accent)]' : 'bg-[var(--border-strong)]'
                }`}
              >
                <span
                  className={`inline-block h-5 w-5 transform rounded-full bg-white shadow-xs transition-transform ${
                    prefs.autoLoadImages ? 'translate-x-5' : 'translate-x-0'
                  }`}
                />
              </button>
            </div>

            <div className="space-y-2">
              <div className="flex items-center justify-between">
                <span className="text-xs font-medium text-[var(--text-secondary)]">
                  信任发件人（{prefs.trustedSenders.length}）
                </span>
                {prefs.trustedSenders.length > 1 && (
                  <button
                    type="button"
                    onClick={clearSenders}
                    className="text-xs font-medium text-[var(--danger)] transition hover:underline"
                  >
                    清空
                  </button>
                )}
              </div>

              {prefs.trustedSenders.length === 0 ? (
                <p className="rounded-xl border border-dashed border-[var(--border-strong)] px-3.5 py-3 text-xs text-[var(--text-muted)]">
                  在阅读邮件点击「信任发件人」后，该发件人的图片将自动加载
                </p>
              ) : (
                <div className="flex flex-wrap gap-1.5">
                  {prefs.trustedSenders.map((addr) => (
                    <span
                      key={addr}
                      className="inline-flex max-w-full items-center gap-1.5 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1 font-mono text-[11px] text-[var(--text-primary)]"
                    >
                      <span className="truncate">{addr}</span>
                      <button
                        type="button"
                        aria-label={`移除信任发件人 ${addr}`}
                        onClick={() => removeSender(addr)}
                        className="shrink-0 rounded p-0.5 text-[var(--text-muted)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--danger)]"
                      >
                        <X className="h-3 w-3" />
                      </button>
                    </span>
                  ))}
                </div>
              )}
            </div>
          </section>
        </div>

        <div className="flex shrink-0 justify-end border-t border-[var(--border)] bg-[var(--bg-rail)] px-6 py-3">
          <button
            type="button"
            onClick={onClose}
            className="rounded-lg bg-[var(--accent)] px-4 py-2 text-xs font-medium text-white shadow-xs transition hover:bg-[var(--accent-hover)]"
          >
            完成
          </button>
        </div>
      </div>
    </ModalDialog>
  );
}
