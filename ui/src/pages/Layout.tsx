import type { ReactNode } from "react";
import { NavLink } from "react-router";
import { useQueryClient } from "@tanstack/react-query";
import { logout } from "../lib/session";

/**
 * App shell: sidebar navigation + header with the signed-in email and
 * Logout. Pages for Servers / Virtual MCP / Virtual Keys / Logs land
 * in later T23+ tasks; the nav entries are reserved now so the shell
 * shape is stable.
 */
export function Layout({ email, children }: { email: string; children: ReactNode }) {
  const queryClient = useQueryClient();
  const linkClass = ({ isActive }: { isActive: boolean }) =>
    `block rounded-md px-3 py-2 text-sm ${isActive ? "bg-accent/10 font-medium text-accent" : "text-ink hover:bg-black/5"}`;

  return (
    <div className="flex min-h-screen">
      <aside className="flex w-56 shrink-0 flex-col border-r border-line bg-white px-3 py-4">
        <p className="px-3 text-lg font-semibold">fmcp</p>
        <nav className="mt-6 space-y-1" data-testid="layout-nav">
          <NavLink to="/" end className={linkClass} data-testid="layout-nav-home">
            Home
          </NavLink>
          <NavLink to="/servers" className={linkClass} data-testid="layout-nav-servers">
            Servers
          </NavLink>
          <NavLink to="/virtual-mcp" className={linkClass} data-testid="layout-nav-virtual-mcp">
            Virtual MCP
          </NavLink>
          <NavLink to="/virtual-keys" className={linkClass} data-testid="layout-nav-virtual-keys">
            Virtual Keys
          </NavLink>
          <NavLink to="/logs" className={linkClass} data-testid="layout-nav-logs">
            Logs
          </NavLink>
        </nav>
      </aside>

      <div className="flex min-w-0 flex-1 flex-col">
        <header className="flex items-center justify-between border-b border-line bg-white px-6 py-3">
          <span className="text-sm text-muted" data-testid="layout-header-email">
            {email}
          </span>
          <button
            type="button"
            data-testid="layout-logout-button"
            onClick={() => void logout(queryClient)}
            className="rounded-md border border-line px-3 py-1.5 text-sm hover:bg-black/5"
          >
            Logout
          </button>
        </header>
        <main className="min-w-0 flex-1 px-6 py-6">{children}</main>
      </div>
    </div>
  );
}
