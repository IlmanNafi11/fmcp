/**
 * Grant-chip budget for the Virtual Keys table (`specs/virtual-keys.md` →
 * MCP servers / Virtual MCPs cells). Kept in a `.ts` module so the
 * `bun test` harness can import it without pulling Radix/React in before
 * the DOM harness exists — same convention as `servers/display.ts`.
 */

/**
 * Chip geometry measured in Chrome at the console's type scale: a chip is
 * 14px of padding + 2px of border around its label, and the 10px Inter
 * label advances 5.33px per character (`Shadcn-UI` renders 62px =
 * 14 + 9 × 5.33, `GitHub` 47px = 14 + 6 × 5.33). The dashed `+<n>` chip is
 * the same box around 2 characters (25px for `+1`), so a two-digit `+12`
 * is budgeted 4px wider.
 */
export const CHIP_GAP = 4;
export const CHIP_PADDING = 14;
export const CHIP_CHAR = 5.33;

const chipWidth = (label: string) => Math.round(label.length * CHIP_CHAR + CHIP_PADDING);

/**
 * How many of `labels` fit in `width`, with a dashed `+<n>` chip for the
 * rest. Every candidate count is measured with its own badge width: a
 * shorter badge can free the room a third chip needs (`Canva Notion
 * Slack` in 132px shows two chips and `+1`, not one chip and `+2`).
 */
export function chipFit(labels: string[], width: number): { shown: string[]; extra: number } {
  const total = labels.reduce((sum, label) => sum + chipWidth(label) + CHIP_GAP, -CHIP_GAP);
  if (total <= width) return { shown: labels, extra: 0 };
  // At least one chip always shows, so a row never reads as a bare badge.
  let count = 1;
  for (let shown = labels.length - 1; shown > 1; shown -= 1) {
    let used = 0;
    for (let i = 0; i < shown; i += 1) used += chipWidth(labels[i]) + CHIP_GAP;
    const badge = chipWidth(`+${labels.length - shown}`);
    if (used + badge + CHIP_GAP <= width) {
      count = shown;
      break;
    }
  }
  const shown = labels.slice(0, count);
  return { shown, extra: labels.length - shown.length };
}
