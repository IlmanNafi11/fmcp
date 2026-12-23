#!/usr/bin/env node
// Minimal MCP Streamable-HTTP client for the harness: one request per
// process. Usage:
//   node .verify/lib/mcp_rpc.mjs <base> <token> list [slug]
//   node .verify/lib/mcp_rpc.mjs <base> <token> call <name> '<json args>' [slug]
// `slug` targets `/mcp/<slug>` (a server or virtual MCP); omitted, `/mcp`.
// Prints the JSON-RPC result payloads (one JSON per line) and exits
// non-zero on a non-200 status or a JSON-RPC error.
const [base, token, action, ...rest] = process.argv.slice(2);
if (!base || !token || !action) {
  console.error("usage: mcp_rpc.mjs <base> <token> list|call <name> [argsJson] [slug]");
  process.exit(2);
}
let name, argsJson, slug;
if (action === "list") {
  [slug] = rest;
} else {
  [name, argsJson, slug] = rest;
}
const url = slug ? `${base}/mcp/${encodeURIComponent(slug)}` : `${base}/mcp`;
const accept = "application/json, text/event-stream";
const headers = {
  "content-type": "application/json",
  accept,
  authorization: `Bearer ${token}`,
};

async function post(body, session) {
  const h = { ...headers };
  if (session) h["mcp-session-id"] = session;
  const res = await fetch(url, { method: "POST", headers: h, body: JSON.stringify(body) });
  const text = await res.text();
  const sid = res.headers.get("mcp-session-id") ?? session;
  const datas = text
    .split("\n")
    .filter((l) => l.startsWith("data:"))
    .map((l) => JSON.parse(l.slice(5).trim()));
  return { status: res.status, sid, datas, text };
}

const init = await post({
  jsonrpc: "2.0", id: 1, method: "initialize",
  params: {
    protocolVersion: "2025-03-26", capabilities: {},
    clientInfo: { name: "verify-harness", version: "0" },
  },
});
if (init.status !== 200) {
  console.error(`initialize failed: ${init.status} ${init.text}`);
  process.exit(1);
}
const sid = init.sid;
await post({ jsonrpc: "2.0", method: "notifications/initialized" }, sid);

const req = action === "list"
  ? { jsonrpc: "2.0", id: 2, method: "tools/list", params: {} }
  : { jsonrpc: "2.0", id: 3, method: "tools/call", params: { name, arguments: argsJson ? JSON.parse(argsJson) : {} } };
const out = await post(req, sid);
if (out.status !== 200) {
  console.error(`request failed: ${out.status} ${out.text}`);
  process.exit(1);
}
const errors = out.datas.filter((d) => d.error);
for (const d of out.datas) console.log(JSON.stringify(d));
if (errors.length) {
  console.error(`JSON-RPC error: ${JSON.stringify(errors[0].error)}`);
  process.exit(1);
}
