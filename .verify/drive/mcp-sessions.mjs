#!/usr/bin/env bun
// Drive: streamable MCP session lifecycle through the admin seam
// GET /api/debug/upstreams (feature `test-fixtures`, plan K3).
//
// Proves (U11 / H1): a streamable session that calls tools on a server
// registers layer-2 tokens in the manager's session table; closing the
// session (DELETE, the same funnel a transport error uses) purges them.
// Also proves the debug route is admin-only (401 without a cookie) and
// carries the client cache size and the stdio home flag.
//
// Env: BASE (from $SCRATCH/base, as smoke.sh passes it) and DATA_DIR
// (the instance's data dir, for the managed stdio home check).
import { existsSync } from "node:fs";
import { mkdir, writeFile } from "node:fs/promises";
const base = process.env.BASE;
if (!base) {
  console.error("mcp-sessions: BASE is required");
  process.exit(2);
}
const EMAIL = "verify-admin@example.invalid";
const PASSWORD = "verify-password-1234";
const ECHO_BIN = `${process.env.ROOT ?? process.cwd()}/target/debug/fmcp-test-echo-mcp`;
const ACCEPT = "application/json, text/event-stream";

let failed = 0;
function check(what, ok, detail = "") {
  if (ok) {
    console.log(`mcp-sessions: ok  - ${what}`);
  } else {
    failed += 1;
    console.error(`mcp-sessions: FAIL - ${what}${detail ? ` (${detail})` : ""}`);
  }
}

// --- admin session -----------------------------------------------------
// The debug seam must refuse an unauthenticated caller first.
{
  const res = await fetch(`${base}/api/debug/upstreams`);
  check("GET /api/debug/upstreams without admin session is 401", res.status === 401, `status ${res.status}`);
}
const loginRes = await fetch(`${base}/api/login`, {
  method: "POST",
  headers: { "content-type": "application/json" },
  body: JSON.stringify({ email: EMAIL, password: PASSWORD }),
});
if (!loginRes.ok) {
  console.error(`mcp-sessions: admin login failed: ${loginRes.status}`);
  process.exit(1);
}
const setCookies = loginRes.headers.getSetCookie?.() ?? [loginRes.headers.get("set-cookie") ?? ""];
const cookie = setCookies.map((c) => c.split(";")[0]).filter(Boolean).join("; ");

async function api(method, path, body) {
  const res = await fetch(`${base}${path}`, {
    method,
    headers: {
      cookie,
      ...(body ? { "content-type": "application/json" } : {}),
    },
    body: body ? JSON.stringify(body) : undefined,
  });
  const text = await res.text();
  if (!res.ok) throw new Error(`${method} ${path}: ${res.status} ${text}`);
  return text ? JSON.parse(text) : null;
}
const debug = () => api("GET", "/api/debug/upstreams");

// --- own fixture (re-runnable against the same instance) ---------------
for (const srv of await api("GET", "/api/mcp-servers")) {
  if (srv.slug === "sessions-echo") await api("DELETE", `/api/mcp-servers/${srv.id}`);
}
const server = await api("POST", "/api/mcp-servers", {
  slug: "sessions-echo",
  name: "Sessions Echo",
  transport: "stdio",
  command: ECHO_BIN,
  enabled: true,
  auth_mode: "none",
});
const serverId = server.id;
let status = "";
for (let i = 0; i < 100; i += 1) {
  status = (await api("GET", `/api/mcp-servers/${serverId}`)).status.status;
  if (status === "connected") break;
  await Bun.sleep(200);
}
check("fixture server reaches connected", status === "connected", status);

const key = await api("POST", "/api/virtual-keys", {
  name: `sessions-drive-key-${Date.now()}`,
  expiry_preset: "never",
  grants: [{ target_kind: "server", target_id: serverId, mode: "all" }],
});
const token = key.token;
const keyId = key.id;

const serverRow = async (id) => (await debug()).servers.find((s) => s.id === id);
check("debug seam reports the server with 0 sessions before any MCP use", (await serverRow(serverId))?.sessions === 0);
const initialDebug = await debug();
check("debug seam carries the numeric client cache size", typeof initialDebug.clients === "number");
// A host-path stdio server (absolute fixture binary) never gets a managed
// stdio home: only managed spawns create `<data>/stdio-homes/<id>`. The
// flag must be a boolean and false here, not missing.
check("debug seam reports no stdio home for a host-path stdio server", (await serverRow(serverId))?.stdio_home === false);

// --- open a real streamable MCP session --------------------------------
const mcpHeaders = {
  authorization: `Bearer ${token}`,
  accept: ACCEPT,
  "content-type": "application/json",
};
const mcpPost = (body, sid) =>
  fetch(`${base}/mcp`, {
    method: "POST",
    headers: sid ? { ...mcpHeaders, "mcp-session-id": sid } : mcpHeaders,
    body: JSON.stringify(body),
  });
const sseData = (text) =>
  text
    .split("\n")
    .filter((l) => l.startsWith("data:"))
    .map((l) => JSON.parse(l.slice(5).trim()));

const init = await mcpPost({
  jsonrpc: "2.0",
  id: 1,
  method: "initialize",
  params: {
    protocolVersion: "2025-03-26",
    capabilities: {},
    clientInfo: { name: "mcp-sessions-drive", version: "0" },
  },
});
const sid = init.headers.get("mcp-session-id");
check("streamable initialize returns an mcp-session-id", init.status === 200 && Boolean(sid), `status ${init.status}`);
await init.text();

const inited = await mcpPost({ jsonrpc: "2.0", method: "notifications/initialized" }, sid);
check("initialized notification accepted", inited.status === 202, `status ${inited.status}`);

const call = await mcpPost(
  {
    jsonrpc: "2.0",
    id: 2,
    method: "tools/call",
    params: { name: "__sessions-echo__echo", arguments: { text: "lifecycle" } },
  },
  sid,
);
const callText = await call.text();
const [callResult] = sseData(callText);
const echoed = callResult?.result?.content?.[0]?.text;
check("tools/call through the streamable session echoes", echoed === "lifecycle", callText);
check(
  "the call registered exactly one layer-2 session on the server",
  (await serverRow(serverId))?.sessions === 1,
  JSON.stringify(await serverRow(serverId)),
);

// --- close the session the way an MCP client does ----------------------
const del = await fetch(`${base}/mcp`, {
  method: "DELETE",
  headers: {
    authorization: `Bearer ${token}`,
    accept: ACCEPT,
    "mcp-session-id": sid,
  },
});
check("DELETE ends the streamable session", del.status === 202, `status ${del.status}`);

let left = (await serverRow(serverId))?.sessions;
const deadline = Date.now() + 5000;
while (left !== 0 && Date.now() < deadline) {
  await Bun.sleep(100);
  left = (await serverRow(serverId))?.sessions;
}
check("closing the streamable session purged its layer-2 sessions", left === 0, `left ${left}`);

// A closed session id is rejected: the owner guard answers 403 once the
// reaper unbound the row, or rmcp answers 401 if the request wins the
// race against the unbind. Either way it is not 200 and not served.
const after = await mcpPost({ jsonrpc: "2.0", id: 3, method: "tools/list", params: {} }, sid);
check(
  "the closed session id is rejected",
  after.status === 401 || after.status === 403,
  `status ${after.status}`,
);

// --- M1: removing a server purges its pooled secret-bearing client ---
// The supervisor caches a reqwest client baked with the record's
// decrypted api key. Removing the server must drop it, or the secret
// lives on in the manager after the record is gone.
{
  const priorClients = (await debug()).clients;
  const keyed = await api("POST", "/api/mcp-servers", {
    slug: "sessions-keyed",
    name: "Sessions Keyed",
    transport: "streamable_http",
    url: "http://127.0.0.1:1/mcp",
    enabled: true,
    auth_mode: "api_key",
    auth: { api_key: { location: "header", name: "X-Api-Key", value: "sk-sessions" } },
  });
  const afterCreate = (await debug()).clients;
  check(
    "an api_key server caches one secret-bearing client",
    afterCreate === priorClients + 1,
    `prior ${priorClients}, after create ${afterCreate}`,
  );
  await api("DELETE", `/api/mcp-servers/${keyed.id}`);
  const afterDelete = (await debug()).clients;
  check(
    "DELETE purges the pooled client (no secret left behind)",
    afterDelete === priorClients,
    `prior ${priorClients}, after delete ${afterDelete}`,
  );
}

// --- M4: removing a server reclaims its managed stdio home ----------
// The home is planted where a managed spawn creates it
// (`<data>/stdio-homes/<id>`): this drive's server is host-path, so
// nothing else creates the tree. Removing the server must delete it.
{
  const dataDir = process.env.DATA_DIR;
  const home = dataDir ? `${dataDir}/stdio-homes/${serverId}` : null;
  if (!home) {
    check("smoke passes DATA_DIR so the stdio home can be located", false, "DATA_DIR unset");
  } else {
    await mkdir(`${home}/tmp`, { recursive: true });
    await writeFile(`${home}/tmp/cache-entry`, "managed home payload");
    check("a planted managed stdio home is reported by the debug seam", (await serverRow(serverId))?.stdio_home === true, JSON.stringify(await serverRow(serverId)));
    await api("DELETE", `/api/mcp-servers/${serverId}`);
    check("removing the server leaves no home path on disk", !existsSync(home), home);
    const gone = (await debug()).servers.find((s) => s.id === serverId);
    check("the removed server is absent from the debug seam", gone === undefined, JSON.stringify(gone));
  }
}

await api("DELETE", `/api/virtual-keys/${keyId}`);
if (failed > 0) {
  console.error(`mcp-sessions: ${failed} check(s) failed`);
  process.exit(1);
}
console.log("mcp-sessions: drive ok");
