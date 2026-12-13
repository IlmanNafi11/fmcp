import { useState, type ReactNode } from "react";
import { NavLink } from "react-router";
import { useQueryClient } from "@tanstack/react-query";
import { Menu } from "lucide-react";
import { logout } from "../lib/session";
import { Button } from "@/components/ui/button";
import {
  Sheet,
  SheetContent,
  SheetTitle,
  SheetTrigger,
} from "@/components/ui/sheet";
import logoUrl from "@/assets/logo.webp";

const NAV_ITEMS = [
  { to: "/", end: true, label: "Home", testId: "layout-nav-home" },
  { to: "/servers", end: false, label: "Servers", testId: "layout-nav-servers" },
  { to: "/virtual-mcp", end: false, label: "Virtual MCP", testId: "layout-nav-virtual-mcp" },
  { to: "/virtual-keys", end: false, label: "Virtual Keys", testId: "layout-nav-virtual-keys" },
  { to: "/logs", end: false, label: "Logs", testId: "layout-nav-logs" },
] as const;

function linkClass({ isActive }: { isActive: boolean }): string {
  return `block rounded-md px-3 py-2 text-sm ${
    isActive ? "bg-accent/10 font-medium text-accent" : "text-ink hover:bg-black/5"
  }`;
}

function Nav({ onNavigate }: { onNavigate?: () => void }) {
  return (
    <nav className="mt-6 space-y-1" data-testid="layout-nav">
      {NAV_ITEMS.map((item) => (
        <NavLink
          key={item.testId}
          to={item.to}
          end={item.end}
          className={linkClass}
          data-testid={item.testId}
          onClick={onNavigate}
        >
          {item.label}
        </NavLink>
      ))}
    </nav>
  );
}

function Brand() {
  return (
    <div className="flex items-center gap-2 px-3">
      <img src={logoUrl} alt="" className="h-8 w-8 rounded-md object-cover" />
      <p className="text-lg font-semibold">fmcp</p>
    </div>
  );
}

/**
 * App shell: sidebar navigation on `md+`, a Sheet drawer below
 * that (Radix Dialog underneath, so focus trap / Escape /
 * restore-focus are the primitive's, not hand-rolled), header with
 * the signed-in email and Logout. All legacy `layout-*` testids are
 * preserved; the mobile menu button is `layout-menu-button`.
 */
export function Layout({ email, children }: { email: string; children: ReactNode }) {
  const queryClient = useQueryClient();
  const [menuOpen, setMenuOpen] = useState(false);

  return (
    <div className="flex min-h-screen">
      <aside className="sticky top-0 hidden h-screen w-56 shrink-0 flex-col overflow-y-auto border-r border-line bg-white px-3 py-4 md:flex">
        <Brand />
        <Nav />
      </aside>

      <div className="flex min-w-0 flex-1 flex-col">
        <header className="flex items-center justify-between border-b border-line bg-white px-4 py-3 md:px-6">
          <div className="flex min-w-0 items-center gap-2">
            <Sheet open={menuOpen} onOpenChange={setMenuOpen}>
              <SheetTrigger asChild>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  className="h-10 w-10 px-0 md:hidden"
                  data-testid="layout-menu-button"
                  aria-label="Open navigation menu"
                >
                  <Menu className="h-5 w-5" />
                </Button>
              </SheetTrigger>
              <SheetContent side="left">
                <SheetTitle className="sr-only">Navigation</SheetTitle>
                <Brand />
                <Nav onNavigate={() => setMenuOpen(false)} />
              </SheetContent>
            </Sheet>
            <span
              className="truncate text-sm text-muted"
              data-testid="layout-header-email"
            >
              {email}
            </span>
          </div>
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="layout-logout-button"
            onClick={() => void logout(queryClient)}
          >
            Logout
          </Button>
        </header>
        <main className="min-w-0 flex-1 px-4 py-6 md:px-6">{children}</main>
      </div>
    </div>
  );
}
