import { useState, type ReactNode } from "react";
import { NavLink } from "react-router";
import { useQueryClient } from "@tanstack/react-query";
import {
  Boxes,
  KeyRound,
  LayoutDashboard,
  ListTree,
  LogOut,
  Menu,
  Network,
} from "lucide-react";
import { logout } from "../lib/session";
import { Button } from "@/components/ui/button";
import {
  Sheet,
  SheetContent,
  SheetTitle,
  SheetTrigger,
} from "@/components/ui/sheet";
import { LogoMark } from "@/components/AuthChrome";
import { cn } from "@/lib/utils";

const NAV_ITEMS = [
  { to: "/", end: true, label: "Dashboard", icon: LayoutDashboard, testId: "layout-nav-home" },
  { to: "/servers", end: false, label: "Servers", icon: Boxes, testId: "layout-nav-servers" },
  { to: "/virtual-mcp", end: false, label: "Virtual MCP", icon: Network, testId: "layout-nav-virtual-mcp" },
  { to: "/virtual-keys", end: false, label: "Virtual Keys", icon: KeyRound, testId: "layout-nav-virtual-keys" },
  { to: "/logs", end: false, label: "Logs", icon: ListTree, testId: "layout-nav-logs" },
] as const;

/**
 * One destination. The selected state is not colour alone: the icon
 * fills and the label brightens to `#F0F0F0` over the
 * `rgba(255,255,255,0.06)` surface, exactly the Sidebar spec's selected
 * row (`docs/design/components.md`).
 */
function Nav({ onNavigate }: { onNavigate?: () => void }) {
  return (
    <nav aria-label="Main" className="mt-6">
      <ul className="space-y-1" data-testid="layout-nav">
        {NAV_ITEMS.map((item) => {
          const Icon = item.icon;
          return (
            <li key={item.testId}>
              <NavLink
                to={item.to}
                end={item.end}
                data-testid={item.testId}
                onClick={onNavigate}
                className={({ isActive }) =>
                  cn(
                    "flex h-10 items-center gap-3 rounded-lg px-3 text-sm transition-colors",
                    isActive
                      ? "bg-glass-strong font-medium text-ink [&_svg]:text-white"
                      : "text-muted hover:bg-glass hover:text-ink",
                  )
                }
              >
                {({ isActive }) => (
                  <>
                    <Icon
                      className="size-4 shrink-0"
                      strokeWidth={isActive ? 2.25 : 1.75}
                      aria-hidden="true"
                    />
                    <span>{item.label}</span>
                  </>
                )}
              </NavLink>
            </li>
          );
        })}
      </ul>
    </nav>
  );
}

function Brand() {
  return (
    <div className="flex items-center gap-2.5 px-3">
      <span
        aria-hidden="true"
        className="flex size-8 shrink-0 items-center justify-center rounded-lg border border-line bg-white/[0.05]"
      >
        <LogoMark size={16} />
      </span>
      <p className="text-base font-semibold tracking-tight text-ink">FMCP</p>
    </div>
  );
}

/** The rail: 256px, full height, right hairline (Sidebar spec, expanded). */
function Rail({ onNavigate }: { onNavigate?: () => void }) {
  return (
    <div className="flex h-full flex-col overflow-y-auto py-4">
      <Brand />
      <Nav onNavigate={onNavigate} />
    </div>
  );
}

/**
 * Console shell: a 256px rail on `md+`, a Sheet drawer below that
 * (Radix Dialog underneath, so focus trap / Escape / restore-focus are
 * the primitive's, not hand-rolled), header with the signed-in email
 * and Sign out. The header is 64px with the spec's 32px inline padding
 * so each screen's own top bar sits in the same rhythm.
 *
 * All legacy `layout-*` test ids are preserved.
 */
export function Layout({ email, children }: { email: string; children: ReactNode }) {
  const queryClient = useQueryClient();
  const [menuOpen, setMenuOpen] = useState(false);

  return (
    <div className="flex min-h-screen bg-surface">
      <aside className="sticky top-0 hidden h-screen w-64 shrink-0 border-r border-line bg-surface px-4 md:block">
        <Rail />
      </aside>

      <div className="flex min-w-0 flex-1 flex-col">
        <header className="flex h-16 shrink-0 items-center justify-between gap-3 border-b border-line px-4 md:px-8">
          <div className="flex min-w-0 items-center gap-2">
            <Sheet open={menuOpen} onOpenChange={setMenuOpen}>
              <SheetTrigger asChild>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  className="size-10 px-0 md:hidden"
                  data-testid="layout-menu-button"
                  aria-label="Open navigation menu"
                >
                  <Menu className="size-5" />
                </Button>
              </SheetTrigger>
              <SheetContent side="left" className="px-4 py-4">
                <SheetTitle className="sr-only">Navigation</SheetTitle>
                <Rail onNavigate={() => setMenuOpen(false)} />
              </SheetContent>
            </Sheet>
            <span
              className="truncate text-xs text-faint"
              data-testid="layout-header-email"
            >
              {email}
            </span>
          </div>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            data-testid="layout-logout-button"
            onClick={() => void logout(queryClient)}
          >
            <LogOut className="size-4" aria-hidden="true" />
            Sign out
          </Button>
        </header>
        <main className="min-w-0 flex-1">{children}</main>
      </div>
    </div>
  );
}
