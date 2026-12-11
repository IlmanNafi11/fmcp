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
