import * as React from "react";
import { X } from "lucide-react";
import { Dialog as DialogPrimitive } from "@animate-ui/react/primitives/radix-ui";

import { cn } from "@/lib/utils";

/**
 * Dialog on the Animate UI Radix wrappers. Radix owns the behaviors
 * the legacy hand-rolled Modal reimplemented (focus trap, Escape,
 * restore-focus, scroll lock) — and adds aria wiring for free:
 * `role=dialog` + `aria-modal` on Content, labelled Title.
 *
 * `DialogShell` keeps the old `Modal` props (`title`, `testId`,
 * `onClose`, `panelClassName`) so pages migrate by import swap only;
 * the shell is always mounted controlled by the caller.
 */
const Dialog = DialogPrimitive.Root;
const DialogPortal = DialogPrimitive.Portal;

const DialogOverlay = React.forwardRef<
  React.ComponentRef<typeof DialogPrimitive.Overlay>,
  React.ComponentPropsWithoutRef<typeof DialogPrimitive.Overlay>
>(({ className, ...props }, ref) => (
  <DialogPrimitive.Overlay
    ref={ref}
    data-slot="dialog-overlay"
    className={cn("fixed inset-0 z-50 bg-black/66", className)}
    {...props}
  />
));
DialogOverlay.displayName = "DialogOverlay";

const DialogContent = React.forwardRef<
  React.ComponentRef<typeof DialogPrimitive.Content>,
  React.ComponentPropsWithoutRef<typeof DialogPrimitive.Content> & { closeFirst?: boolean }
>(({ className, children, closeFirst = false, ...props }, ref) => {
  const closeButton = (
    <DialogPrimitive.Close
      className="absolute right-4 top-[18px] inline-flex size-7 items-center justify-center rounded-[7px] text-muted transition-colors hover:bg-glass-strong hover:text-ink focus:outline-none focus-visible:ring-2 focus-visible:ring-ring"
      aria-label="Close"
    >
      <X className="size-4" aria-hidden="true" />
    </DialogPrimitive.Close>
  );
  return (
    <DialogPortal>
      <DialogOverlay />
      <DialogPrimitive.Content
        ref={ref}
        data-slot="dialog-content"
        className={cn(
          "fixed left-1/2 top-1/2 z-50 grid w-full max-w-lg -translate-x-1/2 -translate-y-1/2 gap-4 rounded-2xl border border-white/10 bg-elevated p-6 text-ink shadow-[0_32px_80px_rgba(0,0,0,0.72)] focus:outline-none",
          className,
        )}
        {...props}
      >
        {closeFirst ? closeButton : null}
        {children}
        {closeFirst ? null : closeButton}
      </DialogPrimitive.Content>
    </DialogPortal>
  );
});
DialogContent.displayName = "DialogContent";

const DialogHeader = React.forwardRef<
  HTMLDivElement,
  React.ComponentProps<"div">
>(({ className, ...props }, ref) => (
  <div
    ref={ref}
    data-slot="dialog-header"
    className={cn("flex flex-col space-y-1.5 text-left", className)}
    {...props}
  />
));
DialogHeader.displayName = "DialogHeader";

const DialogFooter = React.forwardRef<
  HTMLDivElement,
  React.ComponentProps<"div">
>(({ className, ...props }, ref) => (
  <div
    ref={ref}
    data-slot="dialog-footer"
    className={cn("flex flex-col-reverse gap-2 sm:flex-row sm:justify-end", className)}
    {...props}
  />
));
DialogFooter.displayName = "DialogFooter";

const DialogTitle = React.forwardRef<
  React.ComponentRef<typeof DialogPrimitive.Title>,
  React.ComponentPropsWithoutRef<typeof DialogPrimitive.Title>
>(({ className, ...props }, ref) => (
  <DialogPrimitive.Title
    ref={ref}
    data-slot="dialog-title"
    className={cn("text-lg font-semibold leading-none tracking-tight", className)}
    {...props}
  />
));
DialogTitle.displayName = "DialogTitle";

const DialogDescription = React.forwardRef<
  React.ComponentRef<typeof DialogPrimitive.Description>,
  React.ComponentPropsWithoutRef<typeof DialogPrimitive.Description>
>(({ className, ...props }, ref) => (
  <DialogPrimitive.Description
    ref={ref}
    data-slot="dialog-description"
    className={cn("text-sm text-muted", className)}
    {...props}
  />
));
DialogDescription.displayName = "DialogDescription";

export interface DialogShellProps {
  title: string;
  /** Optional subtitle under the title (the dialog's own header slot). */
  subtitle?: React.ReactNode;
  /** Legacy Modal testid: panel renders at `${testId}-panel`, title at `${testId}-title`. */
  testId: string;
  onClose: () => void;
  children?: React.ReactNode;
  /** Width class for the panel; defaults match the widest legacy variant. */
  panelClassName?: string;
  /**
   * Header classes. A panel with `p-0` (a dialog that manages its own
   * padding) must pass its own header padding here, or the title sits
   * flush against the panel edge under the close control.
   */
  headerClassName?: string;
  /** Type override for the title when the dialog's spec differs from the default. */
  titleClassName?: string;
  /** Put the close control before the content in DOM order (tab order starts at close). */
  closeFirst?: boolean;
  /**
   * False for dialogs holding unsaved input: clicking the scrim must not
   * dismiss them (the spec's Create dialog guard).
   */
  dismissOnOutsideClick?: boolean;
}

/**
 * Drop-in replacement for the retired hand-rolled `Modal`: same
 * props, same testids, Radix-grade focus/Escape/backdrop behavior.
 *
 * Focus guarantees Radix alone does not deliver in every harness
 * (probed under happy-dom, recorded in dialog.test.tsx):
 * - `aria-modal="true"` on the panel: Radix renders `role="dialog"`
 *   without it, so AT would not treat the page behind as inert.
 * - Focus-restore: the opener (element focused when the shell
 *   mounts) is remembered and refocused on unmount, exactly once.
 *   Radix's own restore is animation-timing dependent and never
 *   lands when presence animations do not run; this shell-level
 *   restore covers that gap without fighting Radix in a browser
 *   (refocusing the same element is idempotent).
 * - Shift+Tab wrap is enforced by the scope-guards focus trap in
 *   `trapFocusWithin` below, belt-and-braces over Radix's Tab trap
 *   (which happy-dom shows leaking backward out of the panel).
 */
function DialogShell({
  title,
  subtitle,
  testId,
  onClose,
  children,
  panelClassName,
  headerClassName,
  titleClassName,
  closeFirst = false,
  dismissOnOutsideClick = true,
}: DialogShellProps) {
  const panelRef = React.useRef<HTMLDivElement | null>(null);
  const openerRef = React.useRef<Element | null>(null);
  const restoredRef = React.useRef(false);
  const onCloseRef = React.useRef(onClose);
  onCloseRef.current = onClose;

  React.useEffect(() => {
    openerRef.current = document.activeElement;
    restoredRef.current = false;
    const panel = panelRef.current;
    if (panel === null) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Tab") return;
      trapFocusWithin(panel, event);
    };
    panel.addEventListener("keydown", onKeyDown);
    return () => panel.removeEventListener("keydown", onKeyDown);
  }, []);

  React.useEffect(() => {
    return () => {
      if (restoredRef.current) return;
      restoredRef.current = true;
      const opener = openerRef.current;
      if (opener instanceof HTMLElement && opener.isConnected) opener.focus();
    };
  }, []);

  return (
    <Dialog open onOpenChange={(open) => { if (!open) onCloseRef.current(); }}>
      <DialogContent
        ref={panelRef}
        data-testid={`${testId}-panel`}
        className={panelClassName}
        aria-modal="true"
        aria-describedby={undefined}
        closeFirst={closeFirst}
        onInteractOutside={
          dismissOnOutsideClick ? undefined : (event) => event.preventDefault()
        }
      >
        <DialogHeader className={headerClassName}>
          <DialogTitle className={titleClassName} data-testid={`${testId}-title`}>
            {title}
          </DialogTitle>
          {subtitle !== undefined ? subtitle : null}
        </DialogHeader>
        {children}
      </DialogContent>
    </Dialog>
  );
}

/**
 * Keep Tab / Shift+Tab cycling inside `panel`: at the edges, wrap to
 * the opposite end; anywhere else, let the browser (and Radix) move
 * focus naturally. Disabled/hidden controls are excluded. No-op when
 * the panel has no focusable descendants.
 */
function trapFocusWithin(panel: HTMLElement, event: KeyboardEvent): void {
  // NOTE: no `offsetParent` visibility filter — layout-less DOMs
  // (happy-dom) report null for every element, which would empty
  // the list; `[disabled]`/`:not([tabindex="-1"])` already exclude
  // the non-tabbable, and `hidden` covers display:none subtrees the
  // browser would skip anyway.
  const focusables = Array.from(
    panel.querySelectorAll<HTMLElement>(
      'a[href]:not([hidden]), button:not([disabled]):not([hidden]), input:not([disabled]):not([hidden]), select:not([disabled]):not([hidden]), textarea:not([disabled]):not([hidden]), [tabindex]:not([tabindex="-1"]):not([hidden])',
    ),
  );
  if (focusables.length === 0) return;
  const first = focusables[0];
  const last = focusables[focusables.length - 1];
  const active = document.activeElement;
  if (event.shiftKey) {
    if (active === first || !panel.contains(active)) {
      event.preventDefault();
      last.focus();
    }
  } else if (active === last || !panel.contains(active)) {
    event.preventDefault();
    first.focus();
  }
}

export {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogFooter,
  DialogTitle,
  DialogDescription,
  DialogShell,
};
