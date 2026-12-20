import { useEffect, useRef, type ReactNode } from 'react';

interface ModalDialogProps {
  open: boolean;
  onClose: () => void;
  labelledBy: string;
  maxWidthClass?: string;
  children: ReactNode;
}

/**
 * 原生 <dialog> 弹窗封装：
 * - 使用 showModal() 获得顶层渲染、焦点限制、Esc 退出与 inert 背景；
 * - 不重复添加 role="dialog" / aria-modal。
 */
export function ModalDialog({
  open,
  onClose,
  labelledBy,
  maxWidthClass = 'max-w-2xl',
  children,
}: ModalDialogProps) {
  const ref = useRef<HTMLDialogElement>(null);

  useEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    if (open && !dialog.open) {
      dialog.showModal();
    } else if (!open && dialog.open) {
      dialog.close();
    }
  }, [open]);

  return (
    <dialog
      ref={ref}
      aria-labelledby={labelledBy}
      onCancel={(e) => {
        e.preventDefault();
        onClose();
      }}
      onClick={(e) => {
        if (e.target === ref.current) {
          onClose();
        }
      }}
      className={`pigeon-dialog m-auto max-h-[90vh] w-[calc(100vw-2rem)] ${maxWidthClass} overflow-hidden rounded-2xl border border-[var(--border)] bg-[var(--bg-elevated)] p-0 text-[var(--text-primary)] shadow-[var(--shadow-modal)]`}
    >
      {children}
    </dialog>
  );
}
