import { useEffect, useRef, type ReactNode } from "react";
import { captureFocus, focusTrapDecision, restoreFocus } from "./modalFocus";

const FOCUSABLE_SELECTOR =
  'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

interface ModalProps {
  title: string;
  testId: string;
  onClose: () => void;
  children: ReactNode;
  /** Width class for the panel; defaults match the widest legacy variant. */
  panelClassName?: string;
}

/**
 * Shared modal shell: fixed overlay + centred panel.
 *
 * - Backdrop click closes; Escape closes
 * - Initial focus lands on the close button
 * - Tab cycles within the dialog (focus trap)
 * - Focus is restored to the previously focused element on unmount
 */
export function Modal({ title, testId, onClose, children, panelClassName }: ModalProps) {
  const dialogRef = useRef<HTMLDivElement>(null);
  const closeRef = useRef<HTMLButtonElement>(null);
  // Latest onClose in a ref: callers pass a fresh arrow every render, and
  // the mount effect below must not re-run (and steal focus) on re-render.
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    const previouslyFocused = captureFocus(
      document.activeElement as HTMLElement | null,
      closeRef.current,
    );

    function onKeyDown(event: KeyboardEvent) {
      if (event.key === "Escape") {
        event.preventDefault();
        onCloseRef.current();
        return;
      }
      if (event.key !== "Tab") return;
      const dialog = dialogRef.current;
      if (!dialog) return;
      const focusable = Array.from(dialog.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR));
      const current = focusable.indexOf(document.activeElement as HTMLElement);
      const decision = focusTrapDecision(current, focusable.length, event.shiftKey);
      if (decision.preventDefault) {
        event.preventDefault();
        if (decision.target >= 0) focusable[decision.target]?.focus();
      }
    }

    document.addEventListener("keydown", onKeyDown, true);
    return () => {
      document.removeEventListener("keydown", onKeyDown, true);
      restoreFocus(previouslyFocused);
    };
    // Mount-only by design: focus capture/restore runs exactly once per
    // open; onClose is read through a ref so re-renders never re-run this.
  }, []);

  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center overflow-y-auto bg-black/40 p-4"
      data-testid={testId}
      onClick={onClose}
    >
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby={`${testId}-title`}
        className={`w-full ${panelClassName ?? "max-w-2xl"} rounded-lg bg-white p-6 shadow-xl`}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="mb-4 flex items-center justify-between">
          <h2 id={`${testId}-title`} className="text-lg font-semibold">{title}</h2>
          <button
            ref={closeRef}
            type="button"
            data-testid={`${testId}-close`}
            className="rounded-md border border-line px-2 py-1 text-sm hover:bg-black/5"
            onClick={onClose}
          >
            Close
          </button>
        </div>
        {children}
      </div>
    </div>
  );
}
