import { Navigate, Route, Routes, useLocation } from "react-router";
import { Login } from "./pages/Login";
import { Layout } from "./pages/Layout";
import { Servers } from "./pages/Servers";
import { VirtualMcp } from "./pages/VirtualMcp";
import { VirtualKeys } from "./pages/VirtualKeys";
import { useMe } from "./lib/session";

/** Landing content for the authed shell (T23: placeholder home). */
function Home() {
  return (
    <section>
      <h1 className="text-2xl font-semibold">Dashboard</h1>
      <p className="mt-2 text-sm text-muted">
        Manage upstream MCP servers, virtual MCPs, and virtual keys from the sidebar.
      </p>
    </section>
  );
}

/** Placeholder until T24+ land their pages. */
function ComingSoon({ title }: { title: string }) {
  return (
    <section>
      <h1 className="text-2xl font-semibold">{title}</h1>
      <p className="mt-2 text-sm text-muted">Coming in the next plan-04 task.</p>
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

  if (location.pathname === "/login") {
    return (
      <Routes>
        <Route path="/login" element={<Login />} />
        <Route path="*" element={<Navigate to="/login" replace />} />
      </Routes>
    );
  }

  if (isPending) return null;

  if (isError || !me) {
    const next = encodeURIComponent(location.pathname + location.search);
    return <Navigate to={`/login?next=${next}`} replace />;
  }

  return (
    <Layout email={me.email}>
      <Routes>
        <Route path="/" element={<Home />} />
        <Route path="/servers" element={<Servers />} />
        <Route path="/virtual-mcp" element={<VirtualMcp />} />
        <Route path="/virtual-keys" element={<VirtualKeys />} />
        <Route path="/logs" element={<ComingSoon title="Logs" />} />
        <Route path="*" element={<Navigate to="/" replace />} />
      </Routes>
    </Layout>
  );
}
