import { useMemo } from "react";

import { useVmcps } from "../../api/virtual";
import { useMe } from "../../lib/session";
import { buildConnectSnippets, resolveBaseUrl } from "../../lib/connect";
import { CodeBlock } from "@/components/CodeBlock";

/**
 * "Connect your client" section: copy-paste snippets for the union
 * endpoint and each virtual MCP. The base URL resolves
 * `public_base_url` (`/api/me`) → page origin, so behind a TLS proxy
 * the guide never advertises the internal origin.
 * Snippets carry only the `fmk_<your-virtual-key>` placeholder.
 */
export function ConnectGuide() {
  const me = useMe();
  const vmcps = useVmcps();

  const baseUrl = useMemo(() => {
    if (!me.data) return null;
    return resolveBaseUrl(me.data, window.location.origin);
  }, [me.data]);

  const slugs = useMemo(
    () => (vmcps.data ?? []).map((vmcp) => vmcp.slug),
    [vmcps.data],
  );

  const snippets = useMemo(
    () => (baseUrl === null ? [] : buildConnectSnippets(baseUrl, slugs)),
    [baseUrl, slugs],
  );

  return (
    <section data-testid="dashboard-connect">
      <h2 className="text-lg font-semibold">Connect your client</h2>
      <p className="mt-1 max-w-2xl text-sm text-muted">
        Point any MCP client at fmcp with a virtual key. Create a key under{" "}
        <span className="font-medium text-ink">Virtual Keys</span>, then replace the
        placeholder token in the snippet.
      </p>

      {baseUrl === null ? (
        <p className="mt-4 text-sm text-muted" data-testid="connect-loading">
          Loading connection details…
        </p>
      ) : (
        <div className="mt-4 grid gap-4 lg:grid-cols-2">
          {snippets.map((snippet) => (
            <div key={snippet.id}>
              <h3 className="mb-1.5 text-sm font-medium">{snippet.title}</h3>
              <CodeBlock
                code={snippet.code}
                language={snippet.id.startsWith("claude") ? "shell" : snippet.id.startsWith("codex") ? "toml" : "json"}
                testId={`connect-${snippet.id}`}
              />
            </div>
          ))}
        </div>
      )}
    </section>
  );
}
