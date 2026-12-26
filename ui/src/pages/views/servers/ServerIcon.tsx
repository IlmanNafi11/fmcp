import { BRAND_MARKS } from "./brand";

/**
 * One server's mark, drawn into the spec's light tile (28×28, radius 7,
 * `#F4F4F2`, hairline): an uploaded icon when the record has one, else
 * the platform's official mark when the slug matches a known platform,
 * else a monogram of the first letter. The tile, not the mark, carries
 * the alignment (`docs/design/assets.md`); `size` only scales the pair.
 */
export function ServerIcon({
  name,
  slug,
  iconUrl,
  size = 28,
  testId,
}: {
  name: string;
  slug: string;
  iconUrl?: string | null;
  size?: number;
  testId?: string;
}) {
  const mark = BRAND_MARKS[slug] ?? null;
  const radius = Math.round(size * 0.25);
  const glyph = Math.round(size * 0.571);
  const letter = (name.trim()[0] ?? "?").toUpperCase();
  // The tile is light so brand marks read on the dark surface
  // (`docs/design/assets.md`); the monogram therefore takes the dark ink
  // rather than the spec's `#D4D4D4`, which sits at ~1.4:1 on it.
  return (
    <span
      aria-hidden="true"
      data-testid={testId}
      className="flex shrink-0 items-center justify-center overflow-hidden border border-white/10 bg-tile"
      style={{ width: size, height: size, borderRadius: radius }}
    >
      {iconUrl ? (
        <img src={iconUrl} alt="" width={glyph} height={glyph} className="object-contain" />
      ) : mark ? (
        <svg
          viewBox="0 0 24 24"
          width={glyph}
          height={glyph}
          fill={mark.color}
          focusable="false"
        >
          <path d={mark.path} />
        </svg>
      ) : (
        <span
          className="font-semibold text-[#1A1A1A]"
          style={{ fontSize: Math.round(size * 0.393) }}
        >
          {letter}
        </span>
      )}
    </span>
  );
}
