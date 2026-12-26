import { useMemo } from "react";
import { buildDashboardConfigs, resolveBaseUrl } from "../../../lib/connect";
import { useMe } from "../../../lib/session";
import { ConfigBlock } from "./ConfigBlock";

/**
 * Dashboard Connect panel (`specs/dashboard.md` → Connect panel): 52px
 * header with `Connect`, the endpoint from `resolveBaseUrl(me, origin)`
 * and `HTTP · bearer auth`, then a 14px padded 2×2 grid (one column at
 * 390px) of the four config blocks in spec order. There is no override
 * input; the endpoint is `public_base_url` or the page origin (ADR-012).
 */
export function ConnectPanel() {
  const me = useMe();
  const baseUrl = useMemo(() => {
    if (me.data === undefined) return null;
    return resolveBaseUrl(me.data, window.location.origin);
  }, [me.data]);

  const endpoint = baseUrl === null ? "" : `${baseUrl}/mcp`;
  const configs = useMemo(
    () => (baseUrl === null ? [] : buildDashboardConfigs(baseUrl)),
    [baseUrl],
  );

  return (
    <section
      data-testid="dashboard-connect"
      aria-label="Connect"
      className="flex min-h-0 flex-1 flex-col overflow-hidden rounded-xl border border-line bg-panel"
    >
      <div
        className="flex shrink-0 flex-col gap-1 border-b border-hairline px-4 py-3 md:h-[52px] md:flex-row md:items-center md:justify-between md:gap-3 md:px-5 md:py-0"
        data-testid="dashboard-connect-header"
      >
        <div className="flex min-w-0 flex-wrap items-baseline gap-x-3 gap-y-0.5">
          <h2 className="text-sm/[20px] font-semibold text-ink">Connect</h2>
          {baseUrl === null ? (
            <span
              className="h-4 w-48 animate-pulse rounded bg-glass"
              aria-hidden="true"
              data-testid="dashboard-connect-loading"
            />
          ) : (
            <span
              className="truncate font-mono text-[11px]/[16px] text-faint md:text-xs/[16px]"
              data-testid="dashboard-connect-endpoint"
              title={endpoint}
            >
              {endpoint.replace(/^https?:\/\//, "")}
            </span>
          )}
        </div>
        <span
          className="shrink-0 font-mono text-[11px]/[16px] text-faint"
          data-testid="dashboard-connect-auth"
        >
          HTTP · bearer auth
        </span>
      </div>

      {/* `min-h-0` on the grid as well as on the scroller: a grid's
          automatic minimum size is its content, so without it the 2×2
          tracks stay 264px tall and `overflow-hidden` on the panel cuts
          the bottom row instead of the blocks shrinking. */}
      <div className="min-h-0 flex-1 overflow-y-auto p-2.5 md:overflow-hidden md:p-3.5">
        <div
          className="grid min-h-0 grid-cols-1 gap-2.5 md:h-full md:grid-cols-2 md:grid-rows-2 md:gap-3.5"
          data-testid="dashboard-connect-grid"
        >
          {configs.map((config) => (
            <ConfigBlock key={config.id} config={config} />
          ))}
        </div>
      </div>
    </section>
  );
}
