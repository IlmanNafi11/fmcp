import { lazy, Suspense } from "react";
import { Navigate, Route, Routes, useLocation } from "react-router";
import { Login } from "./pages/Login";
import { ResetPassword } from "./pages/ResetPassword";
import { Layout } from "./pages/Layout";
// Route-level code-split: each page (+ its Radix/dialog surface) loads
// on first visit instead of bloating the initial /workspace bundle; the
// chunk fallback is the shared LoadingState so navigation never flashes
// blank.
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
const Dashboard = lazy(() =>
  import("./pages/Dashboard").then((m) => ({ default: m.Dashboard })),
);
import { useMe } from "./lib/session";
import { LoadingState } from "@/components/LoadingState";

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
          <Route path="/" element={<Dashboard />} />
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
