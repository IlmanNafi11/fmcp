/**
 * Pure focus-trap index math for `Modal`.
 *
 * `current` is the index of the focused element within the focusable list
 * (-1 when focus is outside the list / on the dialog). Returns the index
 * to focus next; -1 means "let the browser default happen".
 */
export function nextFocusIndex(current: number, count: number, shiftKey: boolean): number {
  if (count <= 0) return -1;
  if (current < 0) {
    // Focus is entering the dialog from outside: wrap to an end.
    return shiftKey ? count - 1 : 0;
  }
  if (shiftKey && current === 0) return count - 1;
  if (!shiftKey && current === count - 1) return 0;
  return -1;
}

/**
 * Full trap decision for one Tab keypress: whether the caller must
 * `preventDefault()` and which index to focus instead.
 *
 * The `-1` sentinel from [`nextFocusIndex`] means "let the browser default
 * happen" — the caller must NOT preventDefault and must NOT move focus
 * (middle positions tab naturally between elements). Preventing the
 * default for `-1` strands keyboard users mid-dialog: Tab does nothing.
 */
export function focusTrapDecision(
  current: number,
  count: number,
  shiftKey: boolean,
): { preventDefault: boolean; target: number } {
  if (count <= 0) return { preventDefault: true, target: -1 };
  const next = nextFocusIndex(current, count, shiftKey);
  if (next < 0) return { preventDefault: false, target: -1 };
  // next === current only happens for a single-element dialog, where the
  // browser default would tab OUT of the dialog — keep focus pinned.
  return { preventDefault: true, target: next };
}

/** Minimal focusable surface (structural subset of `HTMLElement`). */
export interface FocusableLike {
  focus: () => void;
}

/**
 * Mount half of the Modal focus contract: remember the element that
 * had focus before the dialog opened, and move focus to the dialog's
 * initial control. Returns the previously focused element (possibly
 * `null`) for [`restoreFocus`] on unmount.
 */
export function captureFocus(
  active: FocusableLike | null,
  initial: FocusableLike | null,
): FocusableLike | null {
  initial?.focus();
  return active;
}

/**
 * Unmount half: hand focus back to the element captured at mount.
 * `null` (nothing was focused, e.g. programmatic open) is a no-op —
 * the browser leaves focus where the unmounted dialog dropped it.
 */
export function restoreFocus(previouslyFocused: FocusableLike | null): void {
  previouslyFocused?.focus();
}
