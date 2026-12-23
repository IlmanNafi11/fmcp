import { useMemo, useState } from "react";
import { Grid2x2, Plus, Search } from "lucide-react";
import type { CatalogEntry } from "../../../api/servers";
import { ServerIcon } from "./ServerIcon";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

const CATEGORY_ORDER = ["all", "code", "docs", "design", "issues", "search"] as const;

const CATEGORY_LABELS: Record<string, string> = {
  all: "All",
  code: "Code",
  docs: "Docs",
  design: "Design",
  issues: "Issues",
  search: "Search",
};

/** Chip label for a transport inside a catalog card. */
function cardTransport(entry: CatalogEntry): string {
  return entry.transport === "stdio" ? "STDIO" : "HTTP";
}

/** The one auth word the card shows, before its verified detail. */
function cardAuth(entry: CatalogEntry): string {
  switch (entry.auth_mode) {
    case "none":
      return "None";
    case "api_key":
      return "API key";
    case "oauth2_client_credentials":
    case "oauth2_code":
      return "OAuth";
  }
}

/**
 * Search covers name, category, transport and auth method — a URL or a
 * category the operator can see is a result they must be able to find
 * (spec, "Edge cases").
 */
function matches(entry: CatalogEntry, query: string): boolean {
  if (query.length === 0) return true;
  const haystack = [
    entry.name,
    entry.slug,
    entry.description,
    entry.category,
    cardTransport(entry),
    cardAuth(entry),
    entry.auth_detail,
    entry.endpoint,
  ]
    .join(" ")
    .toLowerCase();
  return haystack.includes(query.toLowerCase());
}

/** One card: identity, blurb, transport, auth, endpoint, Add. */
function CatalogCard({ entry, onAdd }: { entry: CatalogEntry; onAdd: () => void }) {
  return (
    <article
      className="flex flex-col gap-2.5 rounded-xl border border-white/[0.08] bg-panel p-3.5"
      data-testid="catalog-card"
      data-slug={entry.slug}
    >
      <div className="flex items-center gap-2">
        <ServerIcon name={entry.name} slug={entry.slug} />
        <div className="min-w-0">
          <p className="truncate text-[13px]/[18px] font-semibold text-ink">{entry.name}</p>
          <p className="truncate text-[10px]/[14px] text-faint">
            {CATEGORY_LABELS[entry.category] ?? entry.category}
            {entry.configured ? " · configured" : ""}
          </p>
        </div>
      </div>
      <p className="line-clamp-2 text-[11px]/[16px] text-muted">{entry.description}</p>
      <dl className="flex flex-col gap-1.5">
        <div className="flex items-center gap-2">
          <dt className="w-14 shrink-0 text-[10px] uppercase tracking-[0.06em] text-faint">
            Transport
          </dt>
          <dd>
            <span className="inline-flex h-5 items-center rounded-[5px] border border-line bg-glass px-1.5 text-[10px] font-medium text-label">
              {cardTransport(entry)}
            </span>
          </dd>
        </div>
        <div className="flex items-center gap-2">
          <dt className="w-14 shrink-0 text-[10px] uppercase tracking-[0.06em] text-faint">Auth</dt>
          <dd className="flex min-w-0 items-baseline gap-1.5">
            <span className="shrink-0 text-xs font-medium text-label">{cardAuth(entry)}</span>
            <span className="truncate text-[10px]/[14px] text-faint">{entry.auth_detail}</span>
          </dd>
        </div>
        <div className="flex items-center gap-2">
          <dt className="w-14 shrink-0 text-[10px] uppercase tracking-[0.06em] text-faint">
            Endpoint
          </dt>
          <dd className="min-w-0">
            <code
              className="block truncate font-mono text-[10px]/[14px] text-muted"
              title={entry.endpoint}
            >
              {entry.endpoint}
            </code>
          </dd>
        </div>
      </dl>
      <Button
        type="button"
        variant="outline"
        data-testid="catalog-pick"
        onClick={onAdd}
        className="h-7 w-full rounded-[7px] text-[11px] font-medium"
      >
        <Plus className="size-2.5" aria-hidden="true" />
        Add
      </Button>
    </article>
  );
}

/**
 * Catalog body: search, desktop category pills with live counts, 4-column
 * grid, and the "No servers match" reset. The whole card is not clickable
 * — only Add is, so the endpoint text never reads as a control. Picking a
 * card prefills the Create server dialog and writes nothing.
 */
export function CatalogBody({
  catalog,
  onAdd,
  className,
}: {
  catalog: CatalogEntry[];
  onAdd: (entry: CatalogEntry) => void;
  className?: string;
}) {
  const [query, setQuery] = useState("");
  const [category, setCategory] = useState<(typeof CATEGORY_ORDER)[number]>("all");

  const searched = useMemo(
    () => catalog.filter((entry) => matches(entry, query.trim())),
    [catalog, query],
  );
  const shown = useMemo(
    () => searched.filter((entry) => category === "all" || entry.category === category),
    [searched, category],
  );
  const counts = useMemo(() => {
    const out: Record<string, number> = { all: searched.length };
    for (const entry of searched) out[entry.category] = (out[entry.category] ?? 0) + 1;
    return out;
  }, [searched]);

  return (
    <div className={cn("flex min-h-0 flex-1 flex-col", className)}>
      <div className="relative shrink-0">
        <Search
          className="pointer-events-none absolute left-3 top-1/2 size-3.5 -translate-y-1/2 text-faint"
          aria-hidden="true"
        />
        <input
          type="search"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          data-testid="catalog-search"
          aria-label="Search catalog"
          placeholder={`Search ${catalog.length} servers`}
          className="h-10 w-full rounded-lg border border-line bg-glass pl-9 pr-3 text-[13px] text-ink placeholder:text-faint focus-visible:border-white/24 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40 sm:h-9"
        />
      </div>

      <div className="mt-3 hidden flex-wrap gap-1.5 sm:flex" role="group" aria-label="Category">
        {CATEGORY_ORDER.filter((key) => key === "all" || (counts[key] ?? 0) > 0).map((key) => {
          const active = category === key;
          return (
            <button
              key={key}
              type="button"
              data-testid={`catalog-category-${key}`}
              aria-pressed={active}
              onClick={() => setCategory(key)}
              className={cn(
                "inline-flex h-[26px] items-center gap-1.5 rounded-full px-2.5 text-[11px] font-medium transition-colors",
                active
                  ? "border border-white/10 bg-glass-strong text-ink"
                  : "border border-transparent text-muted hover:bg-glass hover:text-ink",
              )}
            >
              {CATEGORY_LABELS[key]}
              <span className={cn("text-[10px]", active ? "text-muted" : "text-faint")}>
                {counts[key] ?? 0}
              </span>
            </button>
          );
        })}
      </div>

      <div className="mt-3 min-h-0 flex-1 overflow-y-auto pr-1">
        {shown.length === 0 ? (
          <div className="flex flex-col items-center justify-center gap-3 py-16 text-center" data-testid="catalog-no-match">
            <Grid2x2 className="size-6 text-faint" aria-hidden="true" />
            <p className="text-sm text-ink">No servers match</p>
            <button
              type="button"
              className="text-xs text-muted underline underline-offset-4 hover:text-ink"
              data-testid="catalog-clear-search"
              onClick={() => {
                setQuery("");
                setCategory("all");
              }}
            >
              Clear search
            </button>
          </div>
        ) : (
          <div
            className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4"
            data-testid="catalog-list"
          >
            {shown.map((entry) => (
              <CatalogCard key={entry.slug} entry={entry} onAdd={() => onAdd(entry)} />
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
