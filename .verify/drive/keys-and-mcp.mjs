#!/usr/bin/env bun
// Drive: Virtual Keys page + the MCP inbound endpoint (see
// .verify/features/virtual-keys.md and .verify/features/mcp-inbound.md).
//  1. create a key in the UI (token dialog), grant it the echo server
//  2. tools/list over /mcp shows exactly the granted tool
//  3. tools/call succeeds; an ungranted tool name -> JSON-RPC -32601
//  4. revoke in the UI; the same token then gets 401 invalid_api_key
// Evidence: .verify/evidence/keys/*.png
//
// Env: BASE, VERIFY_CHROME, VERIFY_PUPPETEER.
import { mkdirSync } from "node:fs";
import {
  launch, newPage, login, shot, assertNoPageErrors, clickTestId, fillTestId,
  selectOption, textOf, waitTestId,
} from "../lib/browser.mjs";

const base = process.env.BASE;
const runId = `${Date.now()}`;
const keyName = `drive-key-${runId}`;
const outDir = new URL("../evidence/keys/", import.meta.url).pathname;
mkdirSync(outDir, { recursive: true });

async function rpc(page, token, body, session) {
  return page.evaluate(async ({ token, body, session }) => {
    const res = await fetch("/mcp", {
      method: "POST",
      headers: {
        "content-type": "application/json",
        accept: "application/json, text/event-stream",
        authorization: `Bearer ${token}`,
        ...(session ? { "mcp-session-id": session } : {}),
      },
      body: JSON.stringify(body),
    });
    const text = await res.text();
    const datas = text.split("\n").filter((l) => l.startsWith("data:")).map((l) => JSON.parse(l.slice(5)));
    return { status: res.status, sid: res.headers.get("mcp-session-id"), datas, text };
  }, { token, body, session });
}

const browser = await launch();
const { page, errors } = await newPage(browser);
try {
  await login(page, base, "verify-admin@example.invalid", "verify-password-1234");

  // --- 1. create a key in the UI -------------------------------------
  await clickTestId(page, "layout-nav-virtual-keys");
  await page.waitForFunction(() => location.pathname === "/workspace/virtual-keys");
  await clickTestId(page, "virtual-keys-add");
  await waitTestId(page, "virtual-key-create-name");
  await fillTestId(page, "virtual-key-create-name", keyName);
  await clickTestId(page, "virtual-key-create-submit");
  await waitTestId(page, "key-created-token");
  const token = await textOf(page, "key-created-token");
  if (!token.startsWith("fmk_")) throw new Error(`token dialog did not show a fmk_ token: ${token}`);
  await shot(page, `${outDir}01-key-created.png`);
  await clickTestId(page, "key-created-close");

  // --- grant it the echo server --------------------------------------
  const keyRowActions = await page.evaluate((name) => {
    const row = [...document.querySelectorAll("tr")].find((r) => r.textContent?.includes(name));
    return row?.querySelector('[data-testid^="virtual-key-actions-"]')?.getAttribute("data-testid");
  }, keyName);
  if (!keyRowActions) throw new Error(`${keyName} row missing`);
  await clickTestId(page, keyRowActions);
  await clickTestId(page, "virtual-key-grants");
  await waitTestId(page, "grants-save");
  await selectOption(page, "grant-target", "Echo");
  await shot(page, `${outDir}02-grant-editor.png`);
  await clickTestId(page, "grants-save");
  await waitTestId(page, "virtual-key-grants-saved");

  // --- 2/3. MCP list + call + hidden call -----------------------------
  const init = await rpc(page, token, {
    jsonrpc: "2.0", id: 1, method: "initialize",
    params: { protocolVersion: "2025-03-26", capabilities: {}, clientInfo: { name: "verify", version: "0" } },
  });
  if (init.status !== 200 || !init.sid) throw new Error(`initialize failed: ${init.status} ${init.text}`);
  await rpc(page, token, { jsonrpc: "2.0", method: "notifications/initialized" }, init.sid);
  const listed = await rpc(page, token, { jsonrpc: "2.0", id: 2, method: "tools/list", params: {} }, init.sid);
  const names = listed.datas.flatMap((d) => d.result?.tools?.map((t) => t.name) ?? []);
  console.log("keys: tools/list over /mcp:", JSON.stringify(names));
  if (names.length !== 1 || names[0] !== "__echo__echo") {
    throw new Error(`union must list exactly the granted tool, got ${JSON.stringify(names)}`);
  }
  const called = await rpc(page, token, {
    jsonrpc: "2.0", id: 3, method: "tools/call", params: { name: "__echo__echo", arguments: { text: "hi" } },
  }, init.sid);
  const echoed = called.datas[0]?.result?.content?.[0]?.text;
  if (echoed !== "hi") throw new Error(`granted call must echo, got ${JSON.stringify(called.datas)}`);
  const denied = await rpc(page, token, {
    jsonrpc: "2.0", id: 4, method: "tools/call", params: { name: "__nope__tool", arguments: {} },
  }, init.sid);
  const code = denied.datas[0]?.error?.code;
  console.log("keys: ungranted call error code:", code);
  if (code !== -32601) throw new Error(`ungranted call must be -32601, got ${JSON.stringify(denied.datas)}`);

  // --- 4. revoke in the UI, the token stops working --------------------
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => !document.querySelector('[data-testid="virtual-key-grants-modal-panel"]'));
  await clickTestId(page, keyRowActions);
  await clickTestId(page, "virtual-key-revoke");
  await waitTestId(page, "virtual-key-revoke-confirm");
  await shot(page, `${outDir}03-revoke-confirm.png`);
  await clickTestId(page, "virtual-key-revoke-confirm");
  await page.waitForFunction((name) => {
    const row = [...document.querySelectorAll("tr")].find((r) => r.textContent?.includes(name));
    return row?.textContent?.includes("Revoked");
  }, { timeout: 15000 }, keyName);
  await shot(page, `${outDir}04-key-revoked.png`);

  errors.expectError("/mcp", 401); // the revoked token, deliberately
  const after = await rpc(page, token, {
    jsonrpc: "2.0", id: 5, method: "initialize",
    params: { protocolVersion: "2025-03-26", capabilities: {}, clientInfo: { name: "verify", version: "0" } },
  });
  console.log("keys: revoked token initialize:", after.status, after.text.trim().slice(0, 80));
  if (after.status !== 401 || !after.text.includes("invalid_api_key")) {
    throw new Error(`revoked token must be 401 invalid_api_key, got ${after.status}`);
  }

  assertNoPageErrors(errors);
  console.log("keys: drive ok");
} catch (err) {
  console.error(`keys: DRIVE FAILED: ${err?.message ?? err}`);
  process.exitCode = 1;
} finally {
  await browser.close();
}
