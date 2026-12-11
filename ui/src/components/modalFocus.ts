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
