#!/usr/bin/env bun
// Drive: Virtual Keys page + the MCP inbound endpoint (see
// .verify/features/virtual-keys.md and .verify/features/mcp-inbound.md).
//  1. empty DB renders the spec empty state and no table head
//  2. Create with name, 90 days and the Echo server grant → one request,
//     Created dialog with the token; Copy writes the token to the clipboard
//  3. the table row renders mask, status, Echo chip and owner meta; the
//     token appears nowhere in the DOM outside the Created dialog
//  4. tools/list over /mcp shows exactly the granted tool; granted call
//     echoes; ungranted name -> JSON-RPC -32601
//  5. View grants is read-only and names Echo with "All tools"
//  6. Edit prefilled name/preset in one save → renamed row, new preset
//  7. Rotate confirms naming the key and the immediate cutover → Created
//     with a new token → old token 401, old row Revoked, replacement
//     Active and listing the granted tool
//  8. Revoke confirms → row Revoked, replacement token 401 invalid_api_key
// Evidence: .verify/evidence/virtual-keys/*.png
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
const editedName = `${keyName} v2`;
const outDir = new URL("../evidence/virtual-keys/", import.meta.url).pathname;
mkdirSync(outDir, { recursive: true });

const browser = await launch();
const { page, errors } = await newPage(browser);
// The Created dialog's Copy button writes to the real clipboard; headless
// Chrome refuses that without an explicit grant. puppeteer's
// overridePermissions rejects browserContextId here, so grant through the
// page's own CDP session instead.
{
  const cdp = await page.createCDPSession();
  await cdp.send("Browser.grantPermissions", {
    origin: base,
    permissions: ["clipboardReadWrite", "clipboardSanitizedWrite"],
  });
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function waitFor(check, label, timeout = 15000, arg = undefined) {
  const started = Date.now();
  while (Date.now() - started < timeout) {
    if (await page.evaluate(check, arg)) return;
    await sleep(100);
  }
  throw new Error(`timed out waiting for ${label}`);
}

/** Wait until a row with this name and status exists. */
const waitForRow = (name, status, label) =>
  waitFor(
    ({ name: n, status: s }) =>
      [...document.querySelectorAll('[data-testid="virtual-key-row"]')].some(
        (r) =>
          r.getAttribute("data-status") === s &&
          r.querySelector('[data-testid="virtual-key-row-name"]')?.textContent === n,
      ),
    label,
    15000,
    { name, status },
  );

/** Label of the row menu trigger for the row whose name matches. */
const actionsIdFor = (name, status = null) =>
  page.evaluate(({ name, status }) => {
    const rows = [...document.querySelectorAll("tr")].filter(
      (r) => r.querySelector('[data-testid="virtual-key-row-name"]')?.textContent === name,
    );
    const row = status === null ? rows[0] : rows.find((r) => r.getAttribute("data-status") === status);
    return row?.querySelector('[data-testid^="virtual-key-actions-"]')?.getAttribute("data-testid") ?? null;
  }, { name, status });

const rowText = (name, status = null) =>
  page.evaluate(({ name, status }) => {
    const rows = [...document.querySelectorAll("tr")].filter(
      (r) => r.querySelector('[data-testid="virtual-key-row-name"]')?.textContent === name,
    );
    const row = status === null ? rows[0] : rows.find((r) => r.getAttribute("data-status") === status);
    return row?.textContent ?? "";
  }, { name, status });

async function rpc(token, body, session) {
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

const INIT = {
  jsonrpc: "2.0", id: 1, method: "initialize",
  params: { protocolVersion: "2025-03-26", capabilities: {}, clientInfo: { name: "verify", version: "0" } },
};

async function toolNames(token) {
  const init = await rpc(token, INIT);
  if (init.status !== 200 || !init.sid) throw new Error(`initialize failed: ${init.status} ${init.text}`);
  await rpc(token, { jsonrpc: "2.0", method: "notifications/initialized" }, init.sid);
  const listed = await rpc(token, { jsonrpc: "2.0", id: 2, method: "tools/list", params: {} }, init.sid);
  return listed.datas.flatMap((d) => d.result?.tools?.map((t) => t.name) ?? []);
}

try {
  await login(page, base, "verify-admin@example.invalid", "verify-password-1234");

  // The smoke fixture seeds `echo`; wait until it has connected and
  // published its tool snapshot so the grant row carries a tool count.
  let echoId = null;
  const started = Date.now();
  while (Date.now() - started < 30000) {
    echoId = await page.evaluate(async () => {
      const all = await (await fetch("/api/mcp-servers", { credentials: "same-origin" })).json();
      const rec = all.find((s) => s.slug === "echo");
      return rec?.status?.status === "connected" ? rec.id : null;
    });
    if (echoId !== null) break;
    await sleep(200);
  }
  if (echoId === null) throw new Error("seeded echo server did not connect");

  await clickTestId(page, "layout-nav-virtual-keys");
  await page.waitForFunction(() => location.pathname === "/workspace/virtual-keys");

  // --- 1. empty state ------------------------------------------------
  await waitTestId(page, "virtual-keys-empty");
  const emptyCopy = await page.evaluate(
    () => document.querySelector('[data-testid="virtual-keys-empty"]')?.textContent ?? "",
  );
  if (!/No virtual keys yet/.test(emptyCopy)) throw new Error(`empty state copy: ${emptyCopy}`);
  if (!/Create your first key/.test(emptyCopy)) throw new Error(`empty CTA copy: ${emptyCopy}`);
  if (!/A key is shown once, right after you create it\./.test(emptyCopy)) {
    throw new Error(`empty hint copy: ${emptyCopy}`);
  }
  if (await page.evaluate(() => document.querySelector('[data-testid="virtual-keys-table"]') !== null)) {
    throw new Error("empty DB must not render the table head");
  }
  if (await page.evaluate(() => document.querySelector("th") !== null)) {
    throw new Error("empty DB must render no table header cell");
  }
  const emptyCount = await textOf(page, "virtual-keys-count");
  if (emptyCount !== "0 of 0") throw new Error(`empty count must read "0 of 0", got ${emptyCount}`);
  await shot(page, `${outDir}01-empty.png`);

  // A fresh run of the smoke can leave revoked rows behind only if a
  // previous run failed mid-way; keys are never deleted (audit trail),
  // so the empty-state assertion above is the only guard and the run owns
  // a unique key name.

  // --- 2. Create with 90 days + Echo grant ---------------------------
  await clickTestId(page, "virtual-keys-add");
  await waitTestId(page, "key-form-modal-panel");
  await fillTestId(page, "key-form-name", keyName);
  await selectOption(page, "key-form-expires", "90 days");
  await clickTestId(page, `key-form-grant-server-${echoId}`);
  await waitFor(
    () => /^1 of [1-9]\d* selected$/.test(
      document.querySelector('[data-testid="key-form-server-count"]')?.textContent ?? "",
    ),
    "server grant count 1 of N selected",
  );
  await shot(page, `${outDir}02-create-dialog.png`);
  await page.evaluate(() => { window.__keyDriveMarker = "alive"; });
  await clickTestId(page, "key-form-submit");
  await waitTestId(page, "key-created-token");
  const token = await textOf(page, "key-created-token");
  if (!token.startsWith("fmk_")) throw new Error(`token dialog did not show a fmk_ token: ${token}`);
  const createdMeta = await textOf(page, "key-created-meta");
  if (!createdMeta.includes(keyName) || !createdMeta.includes("1 server")) {
    throw new Error(`created meta must name the key and its 1 server grant: ${createdMeta}`);
  }
  if (!/expires \d+ [A-Z][a-z]{2} \d{4}/.test(createdMeta)) {
    throw new Error(`created meta must print the expiry date: ${createdMeta}`);
  }
  await shot(page, `${outDir}03-key-created.png`);

  // Copy writes the real token and flips the label + live region.
  await clickTestId(page, "key-created-copy");
  await waitFor(
    () => document.querySelector('[data-testid="key-created-live"]')?.textContent === "Key copied",
    "Created copy announces Key copied",
  );
  const copyLabel = await textOf(page, "key-created-copy");
  if (!/Copied/.test(copyLabel)) throw new Error(`Created copy label: ${copyLabel}`);
  const clipboard = await page.evaluate(() => navigator.clipboard.readText());
  if (clipboard !== token) {
    throw new Error(`clipboard must hold the token: got ${JSON.stringify(clipboard)}`);
  }
  console.log("keys: Created dialog copy holds the token");

  // Created blocks scrim/Escape until copied; after a copy, Close leaves.
  await clickTestId(page, "key-created-close");
  await page.waitForFunction(() => !document.querySelector('[data-testid="key-created-modal-panel"]'));

  // --- 3. row renders mask/status/chip/meta, token absent ------------
  await waitForRow(keyName, "active", "row for the created key");
  if (await page.evaluate(() => window.__keyDriveMarker !== "alive")) {
    throw new Error("creating a key reloaded the page");
  }
  const row = await page.evaluate((name) => {
    const tr = [...document.querySelectorAll("tr")].find(
      (r) => r.querySelector('[data-testid="virtual-key-row-name"]')?.textContent === name);
    return {
      mask: tr?.querySelector('[data-testid="virtual-key-row-mask"]')?.textContent ?? "",
      status: tr?.querySelector('[data-testid="virtual-key-row-status"]')?.textContent ?? "",
      meta: tr?.querySelector('[data-testid="virtual-key-row-meta"]')?.textContent ?? "",
      servers: tr?.querySelector('[data-testid="virtual-key-row-servers"]')?.textContent ?? "",
      text: tr?.textContent ?? "",
    };
  }, keyName);
  if (!/^fmk_•{12}[0-9a-f]{4}$/.test(row.mask)) {
    throw new Error(`row mask must be fmk_ + 12 bullets + 4 chars: ${JSON.stringify(row.mask)}`);
  }
  if (row.status !== "Active") throw new Error(`new row status must be Active: ${row.status}`);
  if (!row.servers.includes("Echo")) throw new Error(`row must show the Echo grant chip: ${row.servers}`);
  if (!row.meta.includes("verify-admin@example.invalid") || !row.meta.includes("not rotated")) {
    throw new Error(`row meta must carry owner and rotation note: ${row.meta}`);
  }
  if (await page.evaluate((t) => document.body.innerHTML.includes(t), token)) {
    throw new Error("the plaintext token must appear nowhere in the page once the Created dialog is closed");
  }
  if (row.text.includes("••••••••••••") === false) throw new Error("row mask missing");
  const rowCount = await textOf(page, "virtual-keys-count");
  if (rowCount !== "1 of 1") throw new Error(`count after create must read "1 of 1": ${rowCount}`);
  await shot(page, `${outDir}04-list-created.png`);

  // --- 4. MCP list + call + hidden call -----------------------------
  const names = await toolNames(token);
  console.log("keys: tools/list over /mcp:", JSON.stringify(names));
  if (names.length !== 1 || names[0] !== "__echo__echo") {
    throw new Error(`union must list exactly the granted tool, got ${JSON.stringify(names)}`);
  }
  const init = await rpc(token, INIT);
  await rpc(token, { jsonrpc: "2.0", method: "notifications/initialized" }, init.sid);
  const called = await rpc(token, {
    jsonrpc: "2.0", id: 3, method: "tools/call", params: { name: "__echo__echo", arguments: { text: "hi" } },
  }, init.sid);
  const echoed = called.datas[0]?.result?.content?.[0]?.text;
  if (echoed !== "hi") throw new Error(`granted call must echo, got ${JSON.stringify(called.datas)}`);
  const denied = await rpc(token, {
    jsonrpc: "2.0", id: 4, method: "tools/call", params: { name: "__nope__tool", arguments: {} },
  }, init.sid);
  if (denied.datas[0]?.error?.code !== -32601) {
    throw new Error(`ungranted call must be -32601, got ${JSON.stringify(denied.datas)}`);
  }

  // --- 5. View grants is read-only -----------------------------------
  const createdActions = await actionsIdFor(keyName, "active");
  if (createdActions === null) throw new Error(`${keyName} actions trigger missing`);
  await clickTestId(page, createdActions);
  await page.waitForSelector('[role="menu"]', { visible: true });
  const menuItems = await page.$$eval('[role="menu"] [role="menuitem"]', (els) => els.map((e) => e.textContent?.trim()));
  if (!menuItems.some((t) => t === "View grants") || !menuItems.some((t) => t === "Edit") ||
      !menuItems.some((t) => t?.startsWith("Rotate ")) || !menuItems.includes("Revoke")) {
    throw new Error(`active row menu items: ${JSON.stringify(menuItems)}`);
  }
  await clickTestId(page, "virtual-key-grants");
  await waitTestId(page, "key-view-dialog");
  const viewIds = await page.evaluate((serverId) => {
    const names = [...document.querySelectorAll('[data-testid^="key-view-name-server-"]')].map(
      (el) => el.getAttribute("data-testid") ?? "",
    );
    const name = names.find(
      (id) => id === `key-view-name-server-${serverId}` || id.startsWith(`key-view-name-server-${serverId}-`),
    );
    if (!name) return null;
    return { name, reach: name.replace("key-view-name-", "key-view-reach-") };
  }, echoId);
  if (viewIds === null) throw new Error(`View grants must list Echo: ${echoId}`);
  const viewName = await textOf(page, viewIds.name);
  if (viewName !== "Echo") throw new Error(`View grants must name Echo: ${viewName}`);
  const viewReach = await textOf(page, viewIds.reach);
  if (viewReach !== "All tools") throw new Error(`View grants reach must read All tools: ${viewReach}`);
  await shot(page, `${outDir}05-view-grants.png`);
  await clickTestId(page, "key-view-close");
  await page.waitForFunction(() => !document.querySelector('[data-testid="key-view-modal-panel"]'));

  // --- 6. Edit prefilled name + preset in one save -------------------
  await clickTestId(page, createdActions);
  await page.waitForSelector('[role="menu"]', { visible: true });
  await clickTestId(page, "virtual-key-edit");
  await waitTestId(page, "key-form-modal-panel");
  await waitFor(
    (name) => document.querySelector('[data-testid="key-form-name"]')?.value === name,
    "edit dialog prefilled name",
    15000,
    keyName,
  );
  const editGrantState = await page.$eval(
    `[data-testid="key-form-grant-server-${echoId}"]`,
    (el) => el.getAttribute("data-state") ?? el.getAttribute("aria-checked"),
  );
  if (editGrantState !== "checked") {
    throw new Error(`edit dialog must pre-check the stored Echo grant: ${editGrantState}`);
  }
  await fillTestId(page, "key-form-name", editedName);
  await selectOption(page, "key-form-expires", "1 year");
  await shot(page, `${outDir}06-edit-dialog.png`);
  await clickTestId(page, "key-form-submit");
  await page.waitForFunction(
    () => !document.querySelector('[data-testid="key-form-modal-panel"]'),
    { timeout: 15000 },
  );
  await waitForRow(editedName, "active", "renamed row after edit");
  const editedView = await page.evaluate(async (name) => {
    const list = await (await fetch("/api/virtual-keys", { credentials: "same-origin" })).json();
    const rec = list.find((k) => k.name === name);
    if (!rec) return null;
    const res = await fetch(`/api/virtual-keys/${rec.id}`, { credentials: "same-origin" });
    const detail = await res.json();
    return { id: rec.id, preset: detail.key.expiry_preset, grants: detail.grants };
  }, editedName);
  if (editedView === null || editedView.preset !== "1y") {
    throw new Error(`edit must save the 1 year preset in one PUT: ${JSON.stringify(editedView)}`);
  }
  if (!editedView.grants.some((g) => g.target?.Server === echoId)) {
    throw new Error(`edit must keep the Echo grant: ${JSON.stringify(editedView.grants)}`);
  }
  const keyId = editedView.id;
  console.log("keys: edit saved name + preset in one PUT, id", keyId);
  await shot(page, `${outDir}07-list-edited.png`);

  // --- 7. Rotate: confirm, new token, old token dies immediately -----
  const editedActions = `virtual-key-actions-${keyId}`;
  await clickTestId(page, editedActions);
  await page.waitForSelector('[role="menu"]', { visible: true });
  const rotateLabel = await textOf(page, "virtual-key-rotate");
  if (rotateLabel !== `Rotate ${editedName} key`) {
    throw new Error(`rotate item must name its key: ${rotateLabel}`);
  }
  await clickTestId(page, "virtual-key-rotate");
  await waitTestId(page, "virtual-key-rotate-confirm");
  const rotateCopy = await page.evaluate(() => document.querySelector('[role="alertdialog"]')?.textContent ?? "");
  if (!rotateCopy.includes("Rotate " + editedName)) {
    throw new Error(`rotate confirmation title must name the key: ${rotateCopy}`);
  }
  if (!rotateCopy.includes("The old key stops working immediately.")) {
    throw new Error(`rotate confirmation must state the immediate cutover: ${rotateCopy}`);
  }
  await shot(page, `${outDir}08-rotate-confirm.png`);
  await clickTestId(page, "virtual-key-rotate-confirm-action");
  await waitTestId(page, "key-created-token");
  const replacementToken = await textOf(page, "key-created-token");
  if (!replacementToken.startsWith("fmk_") || replacementToken === token) {
    throw new Error(`rotate must show a fresh fmk_ token, got ${replacementToken}`);
  }
  await shot(page, `${outDir}09-rotated-created.png`);
  await clickTestId(page, "key-created-copy");
  await page.waitForFunction(
    () => document.querySelector('[data-testid="key-created-live"]')?.textContent === "Key copied",
  );
  await clickTestId(page, "key-created-close");
  await page.waitForFunction(() => !document.querySelector('[data-testid="key-created-modal-panel"]'));

  // Old row Revoked, replacement Active.
  await waitForRow(editedName, "active", "replacement Active row after rotate");
  const rotatedRow = await rowText(editedName, "revoked");
  if (!/Revoked/.test(rotatedRow)) {
    throw new Error(`old row must read Revoked after rotate: ${rotatedRow}`);
  }
  const replacementRow = await rowText(editedName, "active");
  if (!/rotated 1×/.test(replacementRow)) {
    throw new Error(`replacement row meta must read rotated 1×: ${replacementRow}`);
  }

  errors.expectError("/mcp", 401); // the rotated-out token, deliberately
  const oldAfter = await rpc(token, INIT);
  console.log("keys: rotated-out token initialize:", oldAfter.status, oldAfter.text.trim().slice(0, 80));
  if (oldAfter.status !== 401 || !oldAfter.text.includes("invalid_api_key")) {
    throw new Error(`rotated-out token must be 401 invalid_api_key, got ${oldAfter.status}`);
  }
  const replacementNames = await toolNames(replacementToken);
  if (replacementNames.length !== 1 || replacementNames[0] !== "__echo__echo") {
    throw new Error(`replacement key must list the granted tool, got ${JSON.stringify(replacementNames)}`);
  }
  console.log("keys: rotate cut over immediately; replacement lists", JSON.stringify(replacementNames));

  // --- 8. Revoke confirmation → Revoked row, token 401 ----------------
  const replacementActions = await actionsIdFor(editedName, "active");
  if (replacementActions === null) throw new Error("replacement actions trigger missing");
  await clickTestId(page, replacementActions);
  await page.waitForSelector('[role="menu"]', { visible: true });
  await clickTestId(page, "virtual-key-revoke");
  await waitTestId(page, "virtual-key-revoke-confirm");
  const revokeCopy = await page.evaluate(() => document.querySelector('[role="alertdialog"]')?.textContent ?? "");
  if (!revokeCopy.includes(editedName)) {
    throw new Error(`revoke confirmation must name the key: ${revokeCopy}`);
  }
  if (!revokeCopy.includes("will stop working immediately")) {
    throw new Error(`revoke confirmation must say it stops working: ${revokeCopy}`);
  }
  await shot(page, `${outDir}10-revoke-confirm.png`);
  await clickTestId(page, "virtual-key-revoke-confirm-action");
  await waitFor(
    () => [...document.querySelectorAll('[data-testid="virtual-key-row"]')].every(
      (r) => r.getAttribute("data-status") === "revoked"),
    "every row Revoked after the final revoke",
  );
  await shot(page, `${outDir}11-list-revoked.png`);

  errors.expectError("/mcp", 401); // the revoked replacement, deliberately
  const after = await rpc(replacementToken, INIT);
  console.log("keys: revoked token initialize:", after.status, after.text.trim().slice(0, 80));
  if (after.status !== 401 || !after.text.includes("invalid_api_key")) {
    throw new Error(`revoked token must be 401 invalid_api_key, got ${after.status}`);
  }

  // A revoked row's menu drops Rotate and Revoke (constraints.md deviation:
  // View grants + Edit only).
  const revokedActions = await actionsIdFor(editedName, "revoked");
  if (revokedActions === null) throw new Error("revoked row actions trigger missing");
  await clickTestId(page, revokedActions);
  await page.waitForSelector('[role="menu"]', { visible: true });
  const revokedItems = await page.$$eval('[role="menu"] [role="menuitem"]', (els) => els.map((e) => e.textContent?.trim()));
  if (revokedItems.join(",") !== "View grants,Edit") {
    throw new Error(`revoked menu must offer View grants and Edit only: ${JSON.stringify(revokedItems)}`);
  }
  await page.keyboard.press("Escape");

  assertNoPageErrors(errors);
  console.log("keys: drive ok");
} catch (err) {
  console.error(`keys: DRIVE FAILED: ${err?.message ?? err}`);
  process.exitCode = 1;
} finally {
  await browser.close();
}
