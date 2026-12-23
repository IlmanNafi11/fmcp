import { lazy, Suspense } from "react";
import { Link, Navigate, Route, Routes, useLocation } from "react-router";
import { Login } from "./pages/Login";
import { ResetPassword } from "./pages/ResetPassword";
import { Layout } from "./pages/Layout";
// Route-level code-split: each page (+ its Radix/dialog surface) loads
// on first visit instead of bloating the initial /workspace bundle.
// Home stays eager (landing); the chunk fallback is the shared
// LoadingState so navigation never flashes blank.
const Servers = lazy(() =>
  import("./pages/Servers").then((m) => ({ default: m.Servers })),
);
const VirtualKeys = lazy(() =>
  import("./pages/VirtualKeys").then((m) => ({ default: m.VirtualKeys })),
);
const VirtualMcp = lazy(() =>
  import("./pages/VirtualMcp").then((m) => ({ default: m.VirtualMcp })),
);
const Logs = lazy(() => import("./pages/Logs").then((m) => ({ default: m.Logs })));
const ConnectGuide = lazy(() =>
  import("./pages/views/ConnectGuide").then((m) => ({ default: m.ConnectGuide })),
);
import { useMe } from "./lib/session";
import { useServers } from "./api/servers";
import { useVmcps, useVirtualKeys } from "./api/virtual";
import { EmptyState } from "@/components/EmptyState";
import { LoadingState } from "@/components/LoadingState";
import { Card, CardContent } from "@/components/ui/card";

const STAT_CARDS = [
  { to: "/servers", label: "MCP servers", testId: "dashboard-stat-servers" },
  { to: "/virtual-mcp", label: "Virtual MCPs", testId: "dashboard-stat-vmcps" },
  { to: "/virtual-keys", label: "Virtual keys", testId: "dashboard-stat-keys" },
] as const;

/**
 * Landing dashboard: live counts for the three registries (cards
 * link to their pages), an empty-install get-started state, the
 * connect guide, then nothing else — every list lives on its page.
 */
function Home() {
  const servers = useServers();
  const vmcps = useVmcps();
  const keys = useVirtualKeys();
  const counts = [servers.data?.length, vmcps.data?.length, keys.data?.length];
  const pending = servers.isPending || vmcps.isPending || keys.isPending;
  const allEmpty =
    !pending &&
    counts.every((count) => count === 0) &&
    !servers.isError &&
    !vmcps.isError &&
    !keys.isError;

  return (
    <section>
      <h1 className="text-2xl font-semibold">Dashboard</h1>

      {pending ? (
        <LoadingState variant="cards" rows={3} data-testid="dashboard-loading" className="mt-6" />
      ) : (
        <>
          <div className="mt-6 grid gap-4 sm:grid-cols-3">
            {STAT_CARDS.map((card, index) => (
              <Link
                key={card.testId}
                to={card.to}
                data-testid={card.testId}
                className="block rounded focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
              >
                <Card className="transition-colors hover:border-accent/50">
                  <CardContent className="p-5">
                    <p className="text-sm text-muted">{card.label}</p>
                    <p className="mt-1 text-3xl font-semibold" data-testid={`${card.testId}-count`}>
                      {counts[index] ?? "—"}
                    </p>
                  </CardContent>
                </Card>
              </Link>
            ))}
          </div>

          {allEmpty ? (
            <EmptyState
              data-testid="dashboard-empty"
              className="mt-6"
              title="Nothing registered yet"
              description="Add your first upstream MCP server, compose a virtual MCP from its tools, then mint a virtual key to connect clients."
              action={
                <Link
                  to="/servers"
                  data-testid="dashboard-empty-cta"
                  className="inline-flex min-h-10 items-center rounded-md bg-accent px-4 py-2 text-sm font-medium text-white hover:bg-accent/90"
                >
                  Add a server
                </Link>
              }
            />
          ) : null}

          <div className="mt-10">
            <ConnectGuide />
          </div>
        </>
      )}
    </section>
  );
}


/**
 * Route guard: everything except `/login` requires a session.
 * While `/api/me` loads we render nothing (avoids flashing the login
 * form at signed-in users); on error we redirect to login with `next`.
 */
export function App() {
  const { data: me, isPending, isError } = useMe();
  const location = useLocation();

  const publicPage =
    location.pathname === "/login" ||
    location.pathname === "/reset-password" ||
    location.pathname.startsWith("/reset-password/");
  if (publicPage) {
    return (
      <Routes>
        <Route path="/login" element={<Login />} />
        <Route path="/reset-password" element={<ResetPassword />} />
        <Route path="/reset-password/sent" element={<ResetPassword />} />
        <Route path="/reset-password/change" element={<ResetPassword />} />
        <Route path="*" element={<Navigate to="/login" replace />} />
      </Routes>
    );
  }

  if (isPending) return null;

  if (isError || !me) {
    // A stale `next` pointing back at /login (older builds bounced from
    // the login page) must not round-trip: normalize it to home.
    const here = location.pathname + location.search;
    const next =
      location.pathname === "/login" || here.startsWith("/login?")
        ? "/"
        : here;
    return <Navigate to={`/login?next=${encodeURIComponent(next)}`} replace />;
  }

  return (
    <Layout email={me.email}>
      <Suspense fallback={<LoadingState variant="table" rows={3} data-testid="route-loading" />}>
        <Routes>
          <Route path="/" element={<Home />} />
          <Route path="/servers" element={<Servers />} />
          <Route path="/virtual-mcp" element={<VirtualMcp />} />
          <Route path="/virtual-keys" element={<VirtualKeys />} />
          <Route path="/logs" element={<Logs />} />
          <Route path="*" element={<Navigate to="/" replace />} />
        </Routes>
      </Suspense>
    </Layout>
  );
}
