#!/usr/bin/env bun
// Drive: multi-account MCP servers end to end (see
// .verify/features/multi-account.md and docs/architecture/ADR-013).
//
// One stdio server (`ui-multi`, echo fixture `--tools echo,other`) is seeded
// with api_key auth so it can hold two accounts: the primary renamed to
// `Work` and a second account `Personal` added through the Servers Accounts
// UI. Then:
//   1. Servers Accounts dialog (desktop 580px + mobile full-height sheet):
//      edit primary name, add the second account, both connect, primary
//      badge/status/handles, Account Create/Edit forms at 560px/390px.
//   2. Virtual Keys Create dialog: the multi-account server shows its account
//      checklist, requires at least one account, and a Work-only include
//      `echo` rule persists as one account-scoped grant. View grants shows
//      the account name/handle/reach at 620px desktop and 390px mobile.
//   3. Direct MCP: `/mcp/ui-multi` lists only Work's canonical
//      `__ui-multi__<workHandle>__echo`, hides Personal and legacy names,
//      calls Work's canonical name and the hidden legacy `__ui-multi__echo`
//      alias, and rejects Personal/ungranted tool names with -32601.
//   4. Virtual MCP Create dialog attaches both accounts of the server as
//      separate tool groups (both select `echo`), saves two account_id rules,
//      and View renders two account cards with counts summing to exposed.
//   5. VMCP MCP: a both-account key lists/calls both account canonical names
//      `__studio__ui-multi__<handle>__echo` plus the hidden legacy
//      `__studio__echo` alias; a Work-only key hides/rejects Personal.
//   6. Logs: gateway rows carry the account label, the fourth Account filter
//      lists Work/Personal facets, narrows rows and restores, and the mobile
//      390px rows show source · account with no horizontal scroll.
//   7. Geometry at 1440x900 and 390x844 for the new UI artboards.
//
// Evidence: .verify/evidence/multi-account/*.png
//
// Env: BASE, VERIFY_CHROME, VERIFY_PUPPETEER, ECHO_BIN.
import { mkdirSync } from "node:fs";
import {
  launch, newPage, login, shot, assertNoPageErrors, clickTestId, fillTestId,
  selectOption, textOf, waitTestId,
} from "../lib/browser.mjs";

const base = process.env.BASE;
const echoBin = process.env.ECHO_BIN;
if (!base || !echoBin) {
  console.error("multi-account: BASE and ECHO_BIN are required");
  process.exit(1);
}
const outDir = new URL("../evidence/multi-account/", import.meta.url).pathname;
mkdirSync(outDir, { recursive: true });

const runId = `${Date.now()}`;
const SERVER_SLUG = "ui-multi";
const SERVER_NAME = "Multi Echo";
const VMCP_SLUG = "studio";
const VMCP_NAME = "Studio";
const TOOLS = "echo,other";
const workKeyName = `multi-work-${runId}`;
const vmcpBothKeyName = `multi-vmcp-both-${runId}`;
const vmcpWorkKeyName = `multi-vmcp-work-${runId}`;

const browser = await launch();
const { page, errors } = await newPage(browser);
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

/**
 * Click the visible match of any selector after scrolling it into view and
 * waiting for a stable hit target. Desktop tables and mobile cards share the
 * same row testids in the DOM, so the hidden copy must not be chosen.
 */
async function clickSel(sel, timeout = 15000) {
  const rendered = (s) => {
    const els = [...document.querySelectorAll(s)];
    return els.some((el) => {
      const r = el.getBoundingClientRect();
      if (r.width === 0 || r.height === 0) return false;
      const style = getComputedStyle(el);
      return style.visibility !== "hidden" && style.display !== "none";
    });
  };
  await page.waitForFunction(rendered, { timeout, polling: 100 }, sel);
  await page.evaluate((s) => {
    const el = [...document.querySelectorAll(s)].find((e) => {
      const r = e.getBoundingClientRect();
      const style = getComputedStyle(e);
      return r.width > 0 && r.height > 0 && style.visibility !== "hidden" && style.display !== "none";
    });
    el?.scrollIntoView({ block: "center", inline: "center" });
  }, sel);
  await sleep(250);
  await page.waitForFunction((s) => {
    const els = [...document.querySelectorAll(s)];
    return els.some((el) => {
      const r = el.getBoundingClientRect();
      if (r.width === 0 || r.height === 0) return false;
      const style = getComputedStyle(el);
      if (style.visibility === "hidden" || style.display === "none") return false;
      const h = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
      return h !== null && (h === el || el.contains(h));
    });
  }, { timeout, polling: 100 }, sel);
  const handles = await page.$$(sel);
  try {
    for (const h of handles) {
      const visible = await h.evaluate((el) => {
        const r = el.getBoundingClientRect();
        const style = getComputedStyle(el);
        return r.width > 0 && r.height > 0 && style.visibility !== "hidden" && style.display !== "none";
      });
      if (visible) {
        await h.click();
        return;
      }
    }
  } finally {
    for (const h of handles) await h.dispose();
  }
  throw new Error(`clickSel: no visible element for ${sel}`);
}

const box = (selector) =>
  page.evaluate((s) => {
    const el = document.querySelector(s);
    if (el === null) return null;
    const r = el.getBoundingClientRect();
    return { x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height) };
  }, selector);

function expectBox(label, got, want, tolerance = 1) {
  if (got === null) throw new Error(`${label}: element missing`);
  for (const key of ["w", "h"]) {
    if (want[key] === undefined) continue;
    if (Math.abs(got[key] - want[key]) > tolerance) {
      throw new Error(`${label}: ${key} ${got[key]} != ${want[key]} (box ${JSON.stringify(got)})`);
    }
  }
}

const settleAnimations = (selector) =>
  page.evaluate((s) => {
    const el = document.querySelector(s);
    if (el === null || typeof el.getAnimations !== "function") return;
    return Promise.all(el.getAnimations({ subtree: true }).map((a) => a.finished.catch(() => {})));
  }, selector);

async function desktopViewport() {
  await page.setViewport({ width: 1440, height: 900 });
  await page.waitForFunction(() => window.innerWidth === 1440);
  await sleep(150);
}

async function mobileViewport() {
  await page.setViewport({ width: 390, height: 844, isMobile: true, hasTouch: true });
  await page.waitForFunction(() => window.innerWidth === 390);
  await sleep(250);
}

async function resetFixtures() {
  return page.evaluate(async ({ vmcpSlug, serverSlug }) => {
    const vmcps = await (await fetch("/api/virtual-mcp", { credentials: "same-origin" })).json();
    for (const v of vmcps.filter((x) => x.slug === vmcpSlug)) {
      await fetch(`/api/virtual-mcp/${v.id}`, { method: "DELETE", credentials: "same-origin" });
    }
    const servers = await (await fetch("/api/mcp-servers", { credentials: "same-origin" })).json();
    for (const s of servers.filter((x) => x.slug === serverSlug)) {
      await fetch(`/api/mcp-servers/${s.id}`, { method: "DELETE", credentials: "same-origin" });
    }
  }, { vmcpSlug: VMCP_SLUG, serverSlug: SERVER_SLUG });
}

async function waitConnectedAccounts(serverId, expectedCount) {
  const started = Date.now();
  let last = null;
  while (Date.now() - started < 30000) {
    last = await page.evaluate(async (id) => {
      const accountsRes = await fetch(`/api/mcp-servers/${id}/accounts`, { credentials: "same-origin" });
      if (!accountsRes.ok) return null;
      const accounts = await accountsRes.json();
      const all = await (await fetch("/api/mcp-servers", { credentials: "same-origin" })).json();
      const rec = all.find((s) => s.id === id);
      return { accounts, status: rec?.status ?? null };
    }, serverId);
    if (
      last !== null &&
      last.accounts.length === expectedCount &&
      last.accounts.every((a) => a.status === "connected") &&
      last.status?.status === "connected" &&
      last.status.tools === 2
    ) {
      break;
    }
    await sleep(150);
  }
  if (
    last === null ||
    last.accounts.length !== expectedCount ||
    !last.accounts.every((a) => a.status === "connected") ||
    last.status?.status !== "connected" ||
    last.status.tools !== 2
  ) {
    throw new Error(`server ${serverId} accounts did not all connect: ${JSON.stringify(last)}`);
  }
  let snapshotReady = false;
  for (let attempt = 0; attempt < 50 && !snapshotReady; attempt += 1) {
    errors.expectError(`/api/mcp-servers/${serverId}/tools`, 404);
    snapshotReady = await page.evaluate(async (id) => {
      const res = await fetch(`/api/mcp-servers/${id}/tools`, { credentials: "same-origin" });
      return res.ok;
    }, serverId);
    if (!snapshotReady) await sleep(100);
  }
  if (!snapshotReady) throw new Error(`server ${serverId} tool snapshot never became readable`);
  return last.accounts;
}

async function rpc(path, token, body, session) {
  return page.evaluate(async ({ path: p, token: t, body: b, session: s }) => {
    const res = await fetch(p, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        accept: "application/json, text/event-stream",
        authorization: `Bearer ${t}`,
        ...(s ? { "mcp-session-id": s } : {}),
      },
      body: JSON.stringify(b),
    });
    const text = await res.text();
    const datas = text
      .split("\n")
      .filter((l) => l.startsWith("data:"))
      .map((l) => JSON.parse(l.slice(5).trim()));
    return { status: res.status, sid: res.headers.get("mcp-session-id"), datas, text };
  }, { path, token, body, session });
}

const INIT = {
  jsonrpc: "2.0", id: 1, method: "initialize",
  params: { protocolVersion: "2025-03-26", capabilities: {}, clientInfo: { name: "multi-account-drive", version: "0" } },
};

async function openSession(path, token) {
  const init = await rpc(path, token, INIT);
  if (init.status !== 200 || !init.sid) {
    throw new Error(`initialize ${path} failed: ${init.status} ${init.text}`);
  }
  await rpc(path, token, { jsonrpc: "2.0", method: "notifications/initialized" }, init.sid);
  return init.sid;
}

async function listTools(path, token, sid) {
  const listed = await rpc(path, token, { jsonrpc: "2.0", id: 2, method: "tools/list", params: {} }, sid);
  if (listed.status !== 200) throw new Error(`tools/list ${path} failed: ${listed.status} ${listed.text}`);
  const error = listed.datas.find((d) => d.error);
  if (error) throw new Error(`tools/list ${path} error: ${JSON.stringify(error.error)}`);
  return listed.datas.flatMap((d) => d.result?.tools?.map((t) => t.name) ?? []);
}

async function toolCall(path, token, sid, name, text) {
  const out = await rpc(path, token, {
    jsonrpc: "2.0", id: 3, method: "tools/call", params: { name, arguments: { text } },
  }, sid);
  if (out.status !== 200) throw new Error(`tools/call ${path} failed: ${out.status} ${out.text}`);
  const msg = out.datas.find((d) => d.id === 3) ?? out.datas[0];
  if (!msg) throw new Error(`tools/call ${path} returned no JSON-RPC payload: ${out.text}`);
  if (msg.error) return { error: msg.error };
  return { text: msg.result?.content?.[0]?.text ?? null };
}

async function cleanup(serverId, vmcpId, keyIds) {
  await page.evaluate(async ({ serverId: sid, vmcpId: vid, keyIds: ids }) => {
    if (vid) await fetch(`/api/virtual-mcp/${vid}`, { method: "DELETE", credentials: "same-origin" });
    if (sid) await fetch(`/api/mcp-servers/${sid}`, { method: "DELETE", credentials: "same-origin" });
    for (const id of ids) {
      await fetch(`/api/virtual-keys/${id}`, { method: "DELETE", credentials: "same-origin" });
    }
  }, { serverId, vmcpId, keyIds });
}

let serverId = null;
let vmcpId = null;
let workAccount = null;
let personalAccount = null;
const keyIds = [];

try {
  await login(page, base, "verify-admin@example.invalid", "verify-password-1234");
  await desktopViewport();
  await resetFixtures();

  // --- 0. seed one api_key stdio server (primary account auto-created) ---
  const seeded = await page.evaluate(async ({ echoBin: bin, slug, name, tools }) => {
    const res = await fetch("/api/mcp-servers", {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        slug, name, transport: "stdio", command: bin, args: ["--tools", tools],
        enabled: true, auth_mode: "api_key",
        auth: { api_key: { location: "header", name: "Authorization", value: "key-one" } },
      }),
    });
    if (!res.ok) throw new Error(`seed ${slug}: ${res.status} ${await res.text()}`);
    const server = await res.json();
    const primary = server.accounts?.[0];
    if (!primary) throw new Error("server create did not return its primary account");
    return { id: server.id, primaryId: primary.id, primaryHandle: primary.handle };
  }, { echoBin, slug: SERVER_SLUG, name: SERVER_NAME, tools: TOOLS });
  serverId = seeded.id;
  const primaryId = seeded.primaryId;
  let accounts = await waitConnectedAccounts(serverId, 1);
  if (accounts[0].id !== primaryId || accounts[0].handle !== seeded.primaryHandle) {
    throw new Error(`primary account mismatch: ${JSON.stringify(accounts)}`);
  }

  // --- 1. Servers Accounts dialog: rename primary, add second account ---
  await clickTestId(page, "layout-nav-servers");
  await page.waitForFunction(() => location.pathname === "/workspace/servers");
  await waitTestId(page, "servers-table");
  await waitFor((name) => [...document.querySelectorAll("tr")].some(
    (r) => r.querySelector('[data-testid="server-row-name"]')?.textContent === name,
  ), "Multi Echo row", 15000, SERVER_NAME);

  await clickSel(`[data-testid="server-actions-${serverId}"]`);
  await page.waitForSelector('[role="menu"]', { visible: true });
  await clickTestId(page, "server-accounts");
  await waitTestId(page, "accounts-dialog-panel");
  await waitFor((id) => document.querySelector(`[data-testid="account-row-${id}"]`) !== null,
    "primary account row", 15000, primaryId);

  if ((await textOf(page, "accounts-dialog-title")) !== `Accounts — ${SERVER_NAME}`) {
    throw new Error(`accounts dialog title: ${await textOf(page, "accounts-dialog-title")}`);
  }
  if (!(await textOf(page, `account-meta-${primaryId}`)).includes(`handle ${seeded.primaryHandle}`)) {
    throw new Error(`primary account meta: ${await textOf(page, `account-meta-${primaryId}`)}`);
  }
  if ((await textOf(page, `account-primary-${primaryId}`)) !== "Primary") {
    throw new Error("primary account must carry the Primary badge");
  }

  // Edit primary: rename to Work.
  await clickTestId(page, `account-edit-${primaryId}`);
  await waitTestId(page, "account-form-modal-panel");
  if ((await textOf(page, "account-form-modal-title")) !== "Edit account") {
    throw new Error("Edit account title missing");
  }
  const prefillName = await page.$eval('[data-testid="account-form-name"]', (el) => el.value);
  if (prefillName !== SERVER_NAME) throw new Error(`edit prefill name: ${prefillName}`);
  await fillTestId(page, "account-form-name", "Work");
  await fillTestId(page, "account-form-email", "work@example.com");
  await settleAnimations('[data-testid="account-form-modal-panel"]');
  expectBox("account edit dialog", await box('[data-testid="account-form-modal-panel"]'), { w: 560 }, 2);
  await clickTestId(page, "account-form-submit");
  await page.waitForFunction(() => !document.querySelector('[data-testid="account-form-modal-panel"]'), { timeout: 15000 });
  await waitFor((id) => document.querySelector(`[data-testid="account-name-${id}"]`)?.textContent === "Work",
    "primary renamed to Work", 15000, primaryId);

  // Add Personal through the Account Create form.
  await clickTestId(page, "accounts-add");
  await waitTestId(page, "account-form-modal-panel");
  if ((await textOf(page, "account-form-modal-title")) !== "Add account") {
    throw new Error("Add account title missing");
  }
  await fillTestId(page, "account-form-name", "Personal");
  await fillTestId(page, "account-form-email", "personal@example.com");
  await fillTestId(page, "account-form-api-key", "key-two");
  await settleAnimations('[data-testid="account-form-modal-panel"]');
  expectBox("account create dialog", await box('[data-testid="account-form-modal-panel"]'), { w: 560 }, 2);
  await shot(page, `${outDir}02-account-form-1440.png`);
  await clickTestId(page, "account-form-submit");
  await page.waitForFunction(() => !document.querySelector('[data-testid="account-form-modal-panel"]'), { timeout: 15000 });
  await waitFor(() => [...document.querySelectorAll('[data-testid^="account-name-"]')].some(
    (el) => el.textContent === "Personal",
  ), "Personal account row", 15000);

  accounts = await waitConnectedAccounts(serverId, 2);
  workAccount = accounts.find((a) => a.name === "Work");
  personalAccount = accounts.find((a) => a.name === "Personal");
  if (!workAccount || !personalAccount || workAccount.id !== primaryId) {
    throw new Error(`expected Work primary + Personal accounts: ${JSON.stringify(accounts)}`);
  }
  await waitFor(({ workId, personalId }) =>
    document.querySelector(`[data-testid="account-status-${workId}"]`)?.textContent?.includes("Connected") &&
    document.querySelector(`[data-testid="account-status-${personalId}"]`)?.textContent?.includes("Connected"),
    "both account statuses Connected", 20000, { workId: workAccount.id, personalId: personalAccount.id });

  const listState = await page.evaluate(() => ({
    rows: [...document.querySelectorAll('[data-testid^="account-row-"]')].map((r) => r.textContent ?? ""),
    primaryBadge: document.querySelectorAll('[data-testid^="account-primary-"]').length,
    deleteButtons: document.querySelectorAll('[data-testid^="account-delete-"]').length,
  }));
  if (listState.rows.length !== 2 || listState.primaryBadge !== 1 || listState.deleteButtons !== 1) {
    throw new Error(`accounts list state: ${JSON.stringify(listState)}`);
  }
  if (!listState.rows.some((t) => t.includes("Work") && t.includes(`handle ${workAccount.handle}`) && t.includes("work@example.com") && t.includes("Primary") && t.includes("Connected"))) {
    throw new Error(`Work row content: ${JSON.stringify(listState.rows)}`);
  }
  if (!listState.rows.some((t) => t.includes("Personal") && t.includes(`handle ${personalAccount.handle}`) && t.includes("personal@example.com") && t.includes("Connected"))) {
    throw new Error(`Personal row content: ${JSON.stringify(listState.rows)}`);
  }
  if (await page.evaluate((id) => document.querySelector(`[data-testid="account-delete-${id}"]`) !== null, primaryId)) {
    throw new Error("primary account must not offer Delete");
  }

  await settleAnimations('[data-testid="accounts-dialog-panel"]');
  const accountsPanel = await box('[data-testid="accounts-dialog-panel"]');
  expectBox("accounts dialog width", accountsPanel, { w: 580 }, 2);
  if (accountsPanel.y < 16 || accountsPanel.y + accountsPanel.h > 884 || accountsPanel.h > 760) {
    throw new Error(`accounts dialog must fit 900px within 760px cap: ${JSON.stringify(accountsPanel)}`);
  }
  await shot(page, `${outDir}01-accounts-dialog-1440.png`);
  console.log("multi-account: desktop accounts dialog", JSON.stringify(accountsPanel), "Work + Personal connected");

  await clickTestId(page, "accounts-close");
  await page.waitForFunction(() => !document.querySelector('[data-testid="accounts-dialog-panel"]'), { timeout: 10000 });

  // Mobile accounts sheet + Account Create form.
  await mobileViewport();
  await waitFor((name) => [...document.querySelectorAll('[data-testid="server-card"]')].some(
    (c) => c.querySelector('[data-testid="server-row-name"]')?.textContent === name,
  ), "mobile Multi Echo card", 15000, SERVER_NAME);
  await clickSel(`[data-testid="server-actions-${serverId}"]`);
  await page.waitForSelector('[role="menu"]', { visible: true });
  await clickTestId(page, "server-accounts");
  await waitTestId(page, "accounts-dialog-panel");
  await waitFor((id) => document.querySelector(`[data-testid="account-row-${id}"]`) !== null,
    "mobile primary account row", 15000, primaryId);
  await settleAnimations('[data-testid="accounts-dialog-panel"]');
  const mobileAccountsPanel = await box('[data-testid="accounts-dialog-panel"]');
  expectBox("mobile accounts dialog", mobileAccountsPanel, { w: 390, h: 844 }, 2);
  const mobileAccountsState = await page.evaluate(() => ({
    flex: [...document.querySelectorAll('[data-testid^="account-row-"]')].map((r) => getComputedStyle(r).flexDirection),
    scrollWidth: document.documentElement.scrollWidth,
    innerWidth: window.innerWidth,
  }));
  if (!mobileAccountsState.flex.every((f) => f === "column")) {
    throw new Error(`mobile account rows must stack: ${JSON.stringify(mobileAccountsState)}`);
  }
  if (mobileAccountsState.scrollWidth > mobileAccountsState.innerWidth) {
    throw new Error(`accounts mobile horizontal scroll: ${JSON.stringify(mobileAccountsState)}`);
  }
  await shot(page, `${outDir}03-accounts-dialog-390.png`);
  await clickTestId(page, "accounts-add");
  await waitTestId(page, "account-form-modal-panel");
  await settleAnimations('[data-testid="account-form-modal-panel"]');
  const mobileAccountForm = await box('[data-testid="account-form-modal-panel"]');
  expectBox("mobile account form", mobileAccountForm, { w: 390, h: 844 }, 2);
  if (await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)) {
    throw new Error("account form mobile horizontal scroll");
  }
  await shot(page, `${outDir}04-account-form-390.png`);
  await clickTestId(page, "account-form-cancel");
  await waitFor(() => document.querySelector('[data-testid="accounts-dialog-panel"]') !== null &&
    document.querySelector('[data-testid="account-form-modal-panel"]') === null, "back to mobile accounts list", 10000);
  await clickTestId(page, "accounts-close");
  await page.waitForFunction(() => !document.querySelector('[data-testid="accounts-dialog-panel"]'), { timeout: 10000 });
  await desktopViewport();

  // --- 2. Virtual Keys: Work-only account grant through the UI ---
  await clickTestId(page, "layout-nav-virtual-keys");
  await page.waitForFunction(() => location.pathname === "/workspace/virtual-keys");
  await waitFor(() => document.querySelector('[data-testid="virtual-keys-table"], [data-testid="virtual-keys-empty"]') !== null,
    "Virtual Keys page loaded");
  await clickTestId(page, "virtual-keys-add");
  await waitTestId(page, "key-form-modal-panel");
  await fillTestId(page, "key-form-name", workKeyName);
  await selectOption(page, "key-form-expires", "90 days");
  await page.waitForFunction(() => document.querySelector('[role="option"]') === null, { timeout: 5000 });
  await clickSel(`[data-testid="key-form-grant-server-${serverId}"]`);
  await waitTestId(page, `key-form-accounts-${serverId}`);
  await waitFor(({ sid, wid, pid }) =>
    document.querySelector(`[data-testid="key-form-account-${sid}-${wid}"]`) !== null &&
    document.querySelector(`[data-testid="key-form-account-${sid}-${pid}"]`) !== null,
    "multi-account checklist rows", 15000, { sid: serverId, wid: workAccount.id, pid: personalAccount.id });

  const beforeSelect = await page.evaluate(({ sid, wid, pid }) => ({
    count: document.querySelector(`[data-testid="key-form-accounts-count-${sid}"]`)?.textContent?.trim() ?? "",
    error: document.querySelector('[data-testid="key-form-accounts-error"]')?.textContent?.trim() ?? null,
    submitDisabled: document.querySelector('[data-testid="key-form-submit"]')?.hasAttribute("disabled") ?? false,
    work: document.querySelector(`[data-testid="key-form-account-row-${wid}"]`)?.textContent ?? "",
    personal: document.querySelector(`[data-testid="key-form-account-row-${pid}"]`)?.textContent ?? "",
  }), { sid: serverId, wid: workAccount.id, pid: personalAccount.id });
  if (beforeSelect.count !== "0 of 2 accounts") throw new Error(`account count before select: ${beforeSelect.count}`);
  if (!beforeSelect.error?.includes(`Select at least one account for ${SERVER_NAME}.`)) {
    throw new Error(`missing accounts validation message: ${JSON.stringify(beforeSelect)}`);
  }
  if (!beforeSelect.submitDisabled) throw new Error("Save must be disabled until one account is selected");
  if (!beforeSelect.work.includes("Work") || !beforeSelect.work.includes(workAccount.handle) || !beforeSelect.work.includes("Primary")) {
    throw new Error(`Work checklist row: ${beforeSelect.work}`);
  }
  if (!beforeSelect.personal.includes("Personal") || !beforeSelect.personal.includes(personalAccount.handle)) {
    throw new Error(`Personal checklist row: ${beforeSelect.personal}`);
  }

  await clickSel(`[data-testid="key-form-account-${serverId}-${workAccount.id}"]`);
  await waitFor((sid) => document.querySelector(`[data-testid="key-form-accounts-count-${sid}"]`)?.textContent?.trim() === "1 of 2 accounts",
    "1 of 2 accounts selected", 10000, serverId);
  await fillTestId(page, `key-form-account-include-${workAccount.id}`, "echo");
  const afterSelect = await page.evaluate(() => ({
    error: document.querySelector('[data-testid="key-form-accounts-error"]'),
    submitDisabled: document.querySelector('[data-testid="key-form-submit"]')?.hasAttribute("disabled") ?? false,
  }));
  if (afterSelect.error !== null) throw new Error("accounts validation message must clear after selecting Work");
  if (afterSelect.submitDisabled) throw new Error("Save must enable once an account is selected");

  await settleAnimations('[data-testid="key-form-modal-panel"]');
  const keyFormPanel = await box('[data-testid="key-form-modal-panel"]');
  expectBox("key form dialog", keyFormPanel, { w: 560 }, 2);
  if (keyFormPanel.y < 16 || keyFormPanel.y + keyFormPanel.h > 884) {
    throw new Error(`key form dialog must fit 900px: ${JSON.stringify(keyFormPanel)}`);
  }
  await shot(page, `${outDir}05-key-form-accounts-1440.png`);
  await clickTestId(page, "key-form-submit");
  await waitTestId(page, "key-created-token");
  const directToken = await textOf(page, "key-created-token");
  if (!directToken.startsWith("fmk_")) throw new Error("Created dialog did not show an fmk_ token");
  await clickTestId(page, "key-created-copy");
  await waitFor(() => document.querySelector('[data-testid="key-created-live"]')?.textContent === "Key copied",
    "Created copy announces Key copied", 10000);
  await clickTestId(page, "key-created-close");
  await page.waitForFunction(() => !document.querySelector('[data-testid="key-created-modal-panel"]'), { timeout: 10000 });
  await waitFor((name) => [...document.querySelectorAll('[data-testid="virtual-key-row"]')].some(
    (r) => r.querySelector('[data-testid="virtual-key-row-name"]')?.textContent === name,
  ), "created key row", 15000, workKeyName);

  const directKey = await page.evaluate(async (name) => {
    const keys = await (await fetch("/api/virtual-keys", { credentials: "same-origin" })).json();
    const key = keys.find((k) => k.name === name);
    if (!key) throw new Error(`key ${name} not found`);
    const detail = await (await fetch(`/api/virtual-keys/${key.id}`, { credentials: "same-origin" })).json();
    return { id: key.id, grants: detail.grants, summary: detail.key.grants_summary };
  }, workKeyName);
  keyIds.push(directKey.id);
  if (directKey.grants.length !== 1) throw new Error(`expected one Work grant: ${JSON.stringify(directKey.grants)}`);
  const directGrant = directKey.grants[0];
  if (directGrant.target?.Server !== serverId || directGrant.account_id !== workAccount.id ||
      directGrant.tool_pattern !== "echo" || directGrant.mode !== "include") {
    throw new Error(`stored Work grant mismatch: ${JSON.stringify(directGrant)}`);
  }
  if (JSON.stringify(directKey.summary.account_ids) !== JSON.stringify([workAccount.id])) {
    throw new Error(`grants summary account_ids: ${JSON.stringify(directKey.summary)}`);
  }
  console.log("multi-account: UI key stored account-scoped grant", JSON.stringify(directGrant));

  // Direct MCP: Work canonical + legacy alias callable, Personal hidden.
  const directPath = `/mcp/${SERVER_SLUG}`;
  const directSid = await openSession(directPath, directToken);
  const directWorkName = `__${SERVER_SLUG}__${workAccount.handle}__echo`;
  const directPersonalName = `__${SERVER_SLUG}__${personalAccount.handle}__echo`;
  const directWorkOther = `__${SERVER_SLUG}__${workAccount.handle}__other`;
  const directLegacy = `__${SERVER_SLUG}__echo`;
  const directNames = await listTools(directPath, directToken, directSid);
  if (directNames.length !== 1 || directNames[0] !== directWorkName) {
    throw new Error(`direct tools/list must list only ${directWorkName}: ${JSON.stringify(directNames)}`);
  }
  for (const hidden of [directPersonalName, directWorkOther, directLegacy]) {
    if (directNames.includes(hidden)) throw new Error(`direct tools/list must hide ${hidden}`);
  }
  let call = await toolCall(directPath, directToken, directSid, directWorkName, "work-canonical");
  if (call.error || call.text !== "work-canonical") {
    throw new Error(`Work canonical call failed: ${JSON.stringify(call)}`);
  }
  call = await toolCall(directPath, directToken, directSid, directLegacy, "work-legacy-alias");
  if (call.error || call.text !== "work-legacy-alias") {
    throw new Error(`legacy direct alias call failed: ${JSON.stringify(call)}`);
  }
  call = await toolCall(directPath, directToken, directSid, directPersonalName, "nope");
  if (call.error?.code !== -32601) throw new Error(`ungranted Personal call must be -32601: ${JSON.stringify(call)}`);
  call = await toolCall(directPath, directToken, directSid, directWorkOther, "nope");
  if (call.error?.code !== -32601) throw new Error(`ungranted Work tool call must be -32601: ${JSON.stringify(call)}`);
  console.log("multi-account: direct MCP Work canonical + legacy alias ok; Personal hidden/-32601");

  // View grants desktop: account name/handle/reach + 620px dialog.
  await clickSel(`[data-testid="virtual-key-actions-${directKey.id}"]`);
  await page.waitForSelector('[role="menu"]', { visible: true });
  await clickTestId(page, "virtual-key-grants");
  await waitTestId(page, "key-view-dialog");
  const viewNameId = `key-view-name-server-${serverId}-${workAccount.id}`;
  const viewAccountId = `key-view-account-server-${serverId}-${workAccount.id}`;
  const viewReachId = `key-view-reach-server-${serverId}-${workAccount.id}`;
  await waitTestId(page, viewNameId);
  if ((await textOf(page, viewNameId)) !== SERVER_NAME) throw new Error("View grants must name the server");
  const accountLine = await textOf(page, viewAccountId);
  if (!accountLine.includes("Work") || !accountLine.includes(workAccount.handle)) {
    throw new Error(`View grants account line: ${accountLine}`);
  }
  if ((await textOf(page, viewReachId)) !== "include echo") {
    throw new Error(`View grants reach: ${await textOf(page, viewReachId)}`);
  }
  if ((await textOf(page, "key-view-server-count")) !== "1 target") {
    throw new Error(`View grants server count: ${await textOf(page, "key-view-server-count")}`);
  }
  await settleAnimations('[data-testid="key-view-modal-panel"]');
  const keyViewPanel = await box('[data-testid="key-view-modal-panel"]');
  expectBox("key view dialog", keyViewPanel, { w: 620 }, 2);
  if (keyViewPanel.y < 16 || keyViewPanel.y + keyViewPanel.h > 884) {
    throw new Error(`key view dialog must fit 900px: ${JSON.stringify(keyViewPanel)}`);
  }
  await shot(page, `${outDir}06-key-view-grants-1440.png`);
  await clickTestId(page, "key-view-close");
  await page.waitForFunction(() => !document.querySelector('[data-testid="key-view-modal-panel"]'), { timeout: 10000 });

  // Mobile Key View + Key Create account checklist.
  await mobileViewport();
  await waitFor(() => document.querySelector('[data-testid="virtual-key-card"]') !== null, "mobile key card", 15000);
  await clickSel(`[data-testid="virtual-key-actions-${directKey.id}"]`);
  await page.waitForSelector('[role="menu"]', { visible: true });
  await clickTestId(page, "virtual-key-grants");
  await waitTestId(page, "key-view-dialog");
  await waitTestId(page, viewNameId);
  await settleAnimations('[data-testid="key-view-modal-panel"]');
  const mobileKeyView = await box('[data-testid="key-view-modal-panel"]');
  if (!mobileKeyView || mobileKeyView.w > 390 || mobileKeyView.h > 812) {
    throw new Error(`mobile key view dialog: ${JSON.stringify(mobileKeyView)}`);
  }
  if (await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)) {
    throw new Error("mobile key view horizontal scroll");
  }
  await shot(page, `${outDir}07-key-view-grants-390.png`);
  await clickTestId(page, "key-view-close");
  await page.waitForFunction(() => !document.querySelector('[data-testid="key-view-modal-panel"]'), { timeout: 10000 });

  await clickTestId(page, "virtual-keys-add");
  await waitTestId(page, "key-form-modal-panel");
  await fillTestId(page, "key-form-name", `mobile-preview-${runId}`);
  await clickSel(`[data-testid="key-form-grant-server-${serverId}"]`);
  await waitTestId(page, `key-form-accounts-${serverId}`);
  await waitTestId(page, `key-form-account-${serverId}-${workAccount.id}`);
  await page.$eval(`[data-testid="key-form-accounts-${serverId}"]`, (el) => el.scrollIntoView({ block: "center" }));
  await sleep(150);
  await settleAnimations('[data-testid="key-form-modal-panel"]');
  const mobileKeyForm = await box('[data-testid="key-form-modal-panel"]');
  if (!mobileKeyForm || mobileKeyForm.w > 390 || mobileKeyForm.h > 812) {
    throw new Error(`mobile key form dialog: ${JSON.stringify(mobileKeyForm)}`);
  }
  if ((await textOf(page, `key-form-accounts-count-${serverId}`)) !== "0 of 2 accounts") {
    throw new Error("mobile key form account count");
  }
  if (await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)) {
    throw new Error("mobile key form horizontal scroll");
  }
  await shot(page, `${outDir}08-key-form-accounts-390.png`);
  await clickTestId(page, "key-form-cancel");
  await page.waitForFunction(() => !document.querySelector('[data-testid="key-form-modal-panel"]'), { timeout: 10000 });
  await desktopViewport();

  // --- 3. Virtual MCP: attach both accounts in the Create dialog ---
  await clickTestId(page, "layout-nav-virtual-mcp");
  await page.waitForFunction(() => location.pathname === "/workspace/virtual-mcp");
  await waitFor(() => document.querySelector('[data-testid="vmcps-table"], [data-testid="vmcps-empty"]') !== null,
    "Virtual MCP page loaded");
  await clickTestId(page, "vmcps-add");
  await waitTestId(page, "vmcp-form-modal-panel");
  await fillTestId(page, "vmcp-form-name", VMCP_NAME);
  await fillTestId(page, "vmcp-form-description", "Both accounts");
  const derivedSlug = await page.$eval('[data-testid="vmcp-form-slug"]', (el) => el.value);
  if (derivedSlug !== VMCP_SLUG) throw new Error(`vmcp slug derivation: ${derivedSlug}`);

  async function attachAccount(label) {
    await selectOption(page, "vmcp-form-add-server", label);
    await page.waitForFunction(() => document.querySelector('[role="option"]') === null, { timeout: 5000 });
  }
  await attachAccount("Work");
  await waitFor((gid) => document.querySelector(`[data-testid="vmcp-attached-${gid}"]`) !== null,
    "Work attached row", 15000, `${serverId}-${workAccount.id}`);
  await attachAccount("Personal");
  await waitFor(({ sid, wid, pid }) =>
    document.querySelector(`[data-testid="vmcp-attached-${sid}-${wid}"]`) !== null &&
    document.querySelector(`[data-testid="vmcp-attached-${sid}-${pid}"]`) !== null,
    "both attached account rows", 15000, { sid: serverId, wid: workAccount.id, pid: personalAccount.id });
  await waitFor(({ sid, wid, pid }) => {
    const workGroup = document.querySelector(`[data-testid="vmcp-tool-group-${sid}-${wid}"]`);
    const personalGroup = document.querySelector(`[data-testid="vmcp-tool-group-${sid}-${pid}"]`);
    const totals = [...document.querySelectorAll('[data-testid="vmcp-group-total"]')].map((e) => e.textContent?.trim());
    const summary = document.querySelector('[data-testid="vmcp-form-summary"]')?.textContent?.trim();
    return workGroup !== null && personalGroup !== null && totals.length === 2 &&
      totals.every((t) => t === "2 tools") && summary === "4 of 4 selected";
  }, "two account tool groups loaded", 15000, { sid: serverId, wid: workAccount.id, pid: personalAccount.id });

  const groupTexts = await page.evaluate(() =>
    [...document.querySelectorAll('[data-testid^="vmcp-tool-group-"]')].map((g) => g.textContent ?? ""));
  if (!groupTexts.some((t) => t.includes(SERVER_NAME) && t.includes("Work")) ||
      !groupTexts.some((t) => t.includes(SERVER_NAME) && t.includes("Personal"))) {
    throw new Error(`account tool group labels: ${JSON.stringify(groupTexts)}`);
  }
  await clickSel(`[data-testid="vmcp-tool-group-${serverId}-${workAccount.id}"] button[role="checkbox"][aria-label="echo"]`);
  await waitFor(() => document.querySelector('[data-testid="vmcp-form-summary"]')?.textContent?.trim() === "3 of 4 selected",
    "summary 3 of 4 selected", 10000);
  await clickSel(`[data-testid="vmcp-tool-group-${serverId}-${personalAccount.id}"] button[role="checkbox"][aria-label="echo"]`);
  await waitFor(() => document.querySelector('[data-testid="vmcp-form-summary"]')?.textContent?.trim() === "2 of 4 selected",
    "summary 2 of 4 selected", 10000);

  await page.$eval('[data-testid="vmcp-form-groups"]', (el) => el.scrollIntoView({ block: "center" }));
  await sleep(150);
  await settleAnimations('[data-testid="vmcp-form-modal-panel"]');
  const vmcpFormPanel = await box('[data-testid="vmcp-form-modal-panel"]');
  expectBox("vmcp form dialog", vmcpFormPanel, { w: 600 }, 2);
  if (vmcpFormPanel.y < 16 || vmcpFormPanel.y + vmcpFormPanel.h > 884) {
    throw new Error(`vmcp form dialog must fit 900px: ${JSON.stringify(vmcpFormPanel)}`);
  }
  await shot(page, `${outDir}09-vmcp-form-accounts-1440.png`);
  await clickTestId(page, "vmcp-form-submit");
  await page.waitForFunction(() => !document.querySelector('[data-testid="vmcp-form-modal-panel"]'), { timeout: 15000 });
  await waitFor((name) => [...document.querySelectorAll('[data-testid="vmcp-row"]')].some(
    (r) => r.querySelector('[data-testid="vmcp-row-name"]')?.textContent === name,
  ), "Studio row", 15000, VMCP_NAME);

  const vmcp = await page.evaluate(async (slug) => {
    const all = await (await fetch("/api/virtual-mcp", { credentials: "same-origin" })).json();
    const found = all.find((v) => v.slug === slug);
    if (!found) throw new Error(`vmcp ${slug} missing`);
    const detail = await (await fetch(`/api/virtual-mcp/${found.id}`, { credentials: "same-origin" })).json();
    return detail;
  }, VMCP_SLUG);
  vmcpId = vmcp.id;
  const ruleAccountIds = (vmcp.tools ?? []).map((t) => t.account_id);
  if ((vmcp.tools ?? []).length !== 2 || !ruleAccountIds.includes(workAccount.id) || !ruleAccountIds.includes(personalAccount.id)) {
    throw new Error(`VMCP rules must carry both accounts: ${JSON.stringify(vmcp.tools)}`);
  }
  if (!vmcp.tools.every((t) => t.tool_pattern === "echo" && t.mode === "include")) {
    throw new Error(`VMCP rules must be account-scoped echo includes: ${JSON.stringify(vmcp.tools)}`);
  }
  console.log("multi-account: VMCP saved account-scoped rules", JSON.stringify(vmcp.tools));

  // View dialog: two account cards, subtitle adds accounts.
  await clickSel(`[data-testid="vmcp-actions-${vmcpId}"]`);
  await page.waitForSelector('[role="menu"]', { visible: true });
  await clickTestId(page, "vmcp-view");
  await waitTestId(page, "vmcp-view-cards");
  await waitFor(({ sid, wid, pid }) =>
    document.querySelector(`[data-testid="vmcp-view-card-${sid}-${wid}"]`) !== null &&
    document.querySelector(`[data-testid="vmcp-view-card-${sid}-${pid}"]`) !== null,
    "two account view cards", 15000, { sid: serverId, wid: workAccount.id, pid: personalAccount.id });
  if ((await textOf(page, "vmcp-view-subtitle")) !== "Read-only view · 1 server · 2 accounts · 2 of 4 tools exposed") {
    throw new Error(`vmcp view subtitle: ${await textOf(page, "vmcp-view-subtitle")}`);
  }
  const viewCards = await page.evaluate(() =>
    [...document.querySelectorAll('[data-testid="vmcp-view-cards"] > [data-testid^="vmcp-view-card-"]')].map((c) => ({
      id: c.getAttribute("data-testid"),
      name: c.querySelector('[data-testid="vmcp-view-card-name"]')?.textContent ?? "",
      included: [...c.querySelectorAll('[data-testid="vmcp-view-included-chip"]')].map((e) => e.textContent),
      excluded: [...c.querySelectorAll('[data-testid="vmcp-view-excluded-row"]')].map((e) => e.textContent),
      text: c.textContent ?? "",
    })));
  if (viewCards.length !== 2) throw new Error(`expected two account cards: ${JSON.stringify(viewCards)}`);
  if (viewCards[0].id !== `vmcp-view-card-${serverId}-${workAccount.id}` ||
      viewCards[1].id !== `vmcp-view-card-${serverId}-${personalAccount.id}`) {
    throw new Error(`view cards must be in attach order: ${viewCards.map((c) => c.id).join(",")}`);
  }
  if (!viewCards[0].name.includes("Work") || !viewCards[1].name.includes("Personal")) {
    throw new Error(`view card names: ${JSON.stringify(viewCards.map((c) => c.name))}`);
  }
  for (const card of viewCards) {
    if (JSON.stringify(card.included) !== JSON.stringify(["echo"]) ||
        JSON.stringify(card.excluded) !== JSON.stringify(["other"])) {
      throw new Error(`view card tools: ${JSON.stringify(card)}`);
    }
    if (!card.text.includes("2 tools") || !card.text.includes("1 included") || !card.text.includes("1 excluded")) {
      throw new Error(`view card counts: ${card.text}`);
    }
  }
  await settleAnimations('[data-testid="vmcp-view-modal-panel"]');
  const vmcpViewPanel = await box('[data-testid="vmcp-view-modal-panel"]');
  expectBox("vmcp view dialog", vmcpViewPanel, { w: 720, h: 558 }, 2);
  if (vmcpViewPanel.y < 16 || vmcpViewPanel.y + vmcpViewPanel.h > 884) {
    throw new Error(`vmcp view dialog must fit 900px: ${JSON.stringify(vmcpViewPanel)}`);
  }
  await shot(page, `${outDir}10-vmcp-view-accounts-1440.png`);
  await clickTestId(page, "vmcp-view-close");
  await page.waitForFunction(() => !document.querySelector('[data-testid="vmcp-view-modal-panel"]'), { timeout: 10000 });

  // Mobile VMCP view + Update form with both account groups.
  await mobileViewport();
  await waitFor((name) => [...document.querySelectorAll('[data-testid="vmcp-card"]')].some(
    (c) => c.querySelector('[data-testid="vmcp-row-name"]')?.textContent === name,
  ), "mobile Studio card", 15000, VMCP_NAME);
  await clickSel(`[data-testid="vmcp-actions-${vmcpId}"]`);
  await page.waitForSelector('[role="menu"]', { visible: true });
  await clickTestId(page, "vmcp-view");
  await waitTestId(page, "vmcp-view-cards");
  await waitFor(({ sid, wid, pid }) =>
    document.querySelector(`[data-testid="vmcp-view-card-${sid}-${wid}"]`) !== null &&
    document.querySelector(`[data-testid="vmcp-view-card-${sid}-${pid}"]`) !== null,
    "mobile two account view cards", 15000, { sid: serverId, wid: workAccount.id, pid: personalAccount.id });
  await settleAnimations('[data-testid="vmcp-view-modal-panel"]');
  const mobileVmcpView = await box('[data-testid="vmcp-view-modal-panel"]');
  if (!mobileVmcpView || mobileVmcpView.w > 390 || mobileVmcpView.h > 812) {
    throw new Error(`mobile vmcp view dialog: ${JSON.stringify(mobileVmcpView)}`);
  }
  if (await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)) {
    throw new Error("mobile vmcp view horizontal scroll");
  }
  await shot(page, `${outDir}11-vmcp-view-accounts-390.png`);
  await clickTestId(page, "vmcp-view-update");
  await waitTestId(page, "vmcp-form-modal-panel");
  await waitFor(({ sid, wid, pid }) =>
    document.querySelector(`[data-testid="vmcp-tool-group-${sid}-${wid}"]`) !== null &&
    document.querySelector(`[data-testid="vmcp-tool-group-${sid}-${pid}"]`) !== null,
    "mobile update account groups", 15000, { sid: serverId, wid: workAccount.id, pid: personalAccount.id });
  await page.$eval('[data-testid="vmcp-form-groups"]', (el) => el.scrollIntoView({ block: "center" }));
  await sleep(150);
  await settleAnimations('[data-testid="vmcp-form-modal-panel"]');
  const mobileVmcpForm = await box('[data-testid="vmcp-form-modal-panel"]');
  if (!mobileVmcpForm || mobileVmcpForm.w > 390 || mobileVmcpForm.h > 812) {
    throw new Error(`mobile vmcp form dialog: ${JSON.stringify(mobileVmcpForm)}`);
  }
  if (await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)) {
    throw new Error("mobile vmcp form horizontal scroll");
  }
  await shot(page, `${outDir}12-vmcp-form-accounts-390.png`);
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => !document.querySelector('[data-testid="vmcp-form-modal-panel"]'), { timeout: 10000 });
  await desktopViewport();

  // --- 4. VMCP MCP with both-account and Work-only keys ---
  const vmcpBothKey = await page.evaluate(async ({ name, vmcpId: vid, workId, personalId }) => {
    const res = await fetch("/api/virtual-keys", {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        name, expiry_preset: "90d",
        grants: [
          { target_kind: "vmcp", target_id: vid, account_id: workId, tool_pattern: "echo", mode: "include" },
          { target_kind: "vmcp", target_id: vid, account_id: personalId, tool_pattern: "echo", mode: "include" },
        ],
      }),
    });
    if (!res.ok) throw new Error(`create both-account VMCP key: ${res.status} ${await res.text()}`);
    const j = await res.json();
    return { id: j.id, token: j.token };
  }, { name: vmcpBothKeyName, vmcpId, workId: workAccount.id, personalId: personalAccount.id });
  keyIds.push(vmcpBothKey.id);

  const vmcpWorkKey = await page.evaluate(async ({ name, vmcpId: vid, workId }) => {
    const res = await fetch("/api/virtual-keys", {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        name, expiry_preset: "90d",
        grants: [{ target_kind: "vmcp", target_id: vid, account_id: workId, mode: "all" }],
      }),
    });
    if (!res.ok) throw new Error(`create Work-only VMCP key: ${res.status} ${await res.text()}`);
    const j = await res.json();
    return { id: j.id, token: j.token };
  }, { name: vmcpWorkKeyName, vmcpId, workId: workAccount.id });
  keyIds.push(vmcpWorkKey.id);

  const vmcpPath = `/mcp/${VMCP_SLUG}`;
  const vmWorkName = `__${VMCP_SLUG}__${SERVER_SLUG}__${workAccount.handle}__echo`;
  const vmPersonalName = `__${VMCP_SLUG}__${SERVER_SLUG}__${personalAccount.handle}__echo`;
  const vmWorkOther = `__${VMCP_SLUG}__${SERVER_SLUG}__${workAccount.handle}__other`;
  const vmLegacy = `__${VMCP_SLUG}__echo`;

  const bothSid = await openSession(vmcpPath, vmcpBothKey.token);
  const bothNames = await listTools(vmcpPath, vmcpBothKey.token, bothSid);
  if (bothNames.length !== 2 || !bothNames.includes(vmWorkName) || !bothNames.includes(vmPersonalName)) {
    throw new Error(`VMCP both-account tools/list: ${JSON.stringify(bothNames)}`);
  }
  if (bothNames.includes(vmLegacy)) throw new Error("VMCP legacy alias must never be listed");
  call = await toolCall(vmcpPath, vmcpBothKey.token, bothSid, vmWorkName, "vmcp-work");
  if (call.error || call.text !== "vmcp-work") throw new Error(`VMCP Work call failed: ${JSON.stringify(call)}`);
  call = await toolCall(vmcpPath, vmcpBothKey.token, bothSid, vmPersonalName, "vmcp-personal");
  if (call.error || call.text !== "vmcp-personal") throw new Error(`VMCP Personal call failed: ${JSON.stringify(call)}`);
  call = await toolCall(vmcpPath, vmcpBothKey.token, bothSid, vmLegacy, "vmcp-legacy-alias");
  if (call.error || call.text !== "vmcp-legacy-alias") throw new Error(`VMCP legacy alias call failed: ${JSON.stringify(call)}`);
  call = await toolCall(vmcpPath, vmcpBothKey.token, bothSid, vmWorkOther, "nope");
  if (call.error?.code !== -32601) throw new Error(`VMCP ungranted tool call must be -32601: ${JSON.stringify(call)}`);
  console.log("multi-account: VMCP both accounts listed/called + legacy alias ok");

  const workSid = await openSession(vmcpPath, vmcpWorkKey.token);
  const workNames = await listTools(vmcpPath, vmcpWorkKey.token, workSid);
  if (workNames.length !== 1 || workNames[0] !== vmWorkName) {
    throw new Error(`VMCP Work-only tools/list must hide Personal: ${JSON.stringify(workNames)}`);
  }
  call = await toolCall(vmcpPath, vmcpWorkKey.token, workSid, vmPersonalName, "nope");
  if (call.error?.code !== -32601) throw new Error(`VMCP ungranted Personal call must be -32601: ${JSON.stringify(call)}`);
  call = await toolCall(vmcpPath, vmcpWorkKey.token, workSid, vmWorkName, "vmcp-work-only");
  if (call.error || call.text !== "vmcp-work-only") throw new Error(`VMCP Work-only call failed: ${JSON.stringify(call)}`);
  call = await toolCall(vmcpPath, vmcpWorkKey.token, workSid, vmLegacy, "vmcp-work-only-alias");
  if (call.error || call.text !== "vmcp-work-only-alias") {
    throw new Error(`VMCP Work-only legacy alias call failed: ${JSON.stringify(call)}`);
  }
  console.log("multi-account: VMCP Work-only key hides/rejects Personal");

  // --- 5. Logs: account identity rows + fourth Account filter ---
  await clickTestId(page, "layout-nav-logs");
  await page.waitForFunction(() => location.pathname === "/workspace/logs");
  await waitTestId(page, "logs-table");
  await waitFor(() => {
    const labels = [...document.querySelectorAll('[data-testid="logs-table"] [data-testid="log-row-account"]')]
      .map((e) => e.textContent?.trim());
    return labels.includes("Work") && labels.includes("Personal");
  }, "logs rows with Work and Personal accounts", 20000);

  const accountRows = await page.evaluate(() =>
    [...document.querySelectorAll('[data-testid="logs-table"] [data-testid="log-row"]')].map((r) => ({
      account: r.querySelector('[data-testid="log-row-account"]')?.textContent?.trim() ?? "",
      server: r.querySelector('[data-testid="log-row-server"]')?.textContent?.replace(/\s+/g, " ").trim() ?? "",
      aria: r.getAttribute("aria-label") ?? "",
    })).filter((r) => r.account.length > 0));
  if (!accountRows.some((r) => r.account === "Work" && r.server.includes(`/mcp/${SERVER_SLUG} · Work`))) {
    throw new Error(`logs Work row must show /mcp/${SERVER_SLUG} · Work: ${JSON.stringify(accountRows)}`);
  }
  if (!accountRows.some((r) => r.account === "Personal" && r.server.includes(`/mcp/${SERVER_SLUG} · Personal`))) {
    throw new Error(`logs Personal row must show /mcp/${SERVER_SLUG} · Personal: ${JSON.stringify(accountRows)}`);
  }
  if (!accountRows.some((r) => r.aria.includes("Work") || r.aria.includes("Personal"))) {
    throw new Error(`logs accessible row name must carry the account: ${JSON.stringify(accountRows.slice(0, 6))}`);
  }
  const env = await page.evaluate(async () =>
    await (await fetch("/api/events?limit=1000", { credentials: "same-origin" })).json());
  await shot(page, `${outDir}13-logs-accounts-1440.png`);

  await clickTestId(page, "logs-filter-account-trigger");
  await waitTestId(page, "logs-filter-account-panel");
  const accountMenu = await page.evaluate(() =>
    [...document.querySelectorAll('[data-testid^="logs-filter-option-account-"]')].map((e) => ({
      id: e.getAttribute("data-testid"),
      aria: e.getAttribute("aria-label") ?? "",
    })));
  if (!accountMenu.some((o) => o.id === `logs-filter-option-account-${workAccount.id}` && o.aria.includes("Work")) ||
      !accountMenu.some((o) => o.id === `logs-filter-option-account-${personalAccount.id}` && o.aria.includes("Personal"))) {
    throw new Error(`account filter options must come from facets: ${JSON.stringify(accountMenu)}`);
  }
  await shot(page, `${outDir}14-logs-account-menu-1440.png`);
  await clickSel(`[data-testid="logs-filter-option-account-${workAccount.id}"]`);
  await clickSel('[data-testid="logs-filter-account-apply"]');
  await waitFor(() => {
    const rows = [...document.querySelectorAll('[data-testid="logs-table"] [data-testid="log-row"]')];
    if (rows.length === 0) return false;
    return rows.every((r) => r.querySelector('[data-testid="log-row-account"]')?.textContent?.trim() === "Work") &&
      document.querySelector('[data-testid="logs-filter-account-trigger"]')?.textContent?.includes("Work");
  }, "Work-only logs rows after account filter", 15000);
  const workEnv = await page.evaluate(async (id) =>
    await (await fetch(`/api/events?account_id=${id}&limit=1000`, { credentials: "same-origin" })).json(),
    workAccount.id);
  if ((await textOf(page, "logs-count")) !== `${workEnv.filtered_total} of ${env.total}`) {
    throw new Error(`account filter count: ${await textOf(page, "logs-count")} != ${workEnv.filtered_total} of ${env.total}`);
  }
  await shot(page, `${outDir}15-logs-account-filtered-1440.png`);
  await clickTestId(page, "logs-filter-account-clear");
  await waitFor((n) => document.querySelector('[data-testid="logs-count"]')?.textContent?.trim() === `${n} of ${n}`,
    "logs count restored after clearing account filter", 15000, env.total);
  console.log("multi-account: logs account labels, fourth filter, clear ok");

  // Mobile logs rows carry source · account.
  await mobileViewport();
  await waitFor(() => {
    const rows = [...document.querySelectorAll('[data-testid="log-row"]')]
      .filter((r) => r.getBoundingClientRect().width > 0);
    const labels = rows.map((r) => r.querySelector('[data-testid="log-row-account"]')?.textContent?.trim() ?? "");
    return labels.includes("· Work") || (labels.includes("Work") && labels.includes("Personal"));
  }, "mobile log rows with accounts", 20000);
  const mobileLogs = await page.evaluate(() => {
    const rows = [...document.querySelectorAll('[data-testid="log-row"]')]
      .filter((r) => r.getBoundingClientRect().width > 0);
    return {
      rows: rows.map((r) => ({
        h: Math.round(r.getBoundingClientRect().height),
        account: r.querySelector('[data-testid="log-row-account"]')?.textContent?.trim() ?? "",
        source: r.querySelector('[data-testid="log-row-server"]')?.textContent?.replace(/\s+/g, " ").trim() ?? "",
      })),
      scrollWidth: document.documentElement.scrollWidth,
      innerWidth: window.innerWidth,
    };
  });
  if (mobileLogs.rows.length === 0) throw new Error("mobile logs rows missing");
  if (!mobileLogs.rows.every((r) => r.h === 65)) {
    throw new Error(`mobile log rows must be 65px: ${JSON.stringify(mobileLogs.rows.slice(0, 4))}`);
  }
  if (!mobileLogs.rows.some((r) => r.account.includes("Work")) ||
      !mobileLogs.rows.some((r) => r.account.includes("Personal"))) {
    throw new Error(`mobile logs must show Work and Personal accounts: ${JSON.stringify(mobileLogs.rows.slice(0, 8))}`);
  }
  if (mobileLogs.scrollWidth > mobileLogs.innerWidth) {
    throw new Error(`mobile logs horizontal scroll: ${JSON.stringify({ sw: mobileLogs.scrollWidth, iw: mobileLogs.innerWidth })}`);
  }
  await clickTestId(page, "logs-filter-account-trigger");
  await waitTestId(page, "logs-filter-account-panel");
  await waitTestId(page, `logs-filter-option-account-${workAccount.id}`);
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => !document.querySelector('[data-testid="logs-filter-account-panel"]'), { timeout: 5000 });
  await shot(page, `${outDir}16-logs-accounts-390.png`);
  console.log("multi-account: mobile logs rows 65px with source · account, no horizontal scroll");

  await cleanup(serverId, vmcpId, keyIds);
  assertNoPageErrors(errors);
  console.log("multi-account: drive ok");
} catch (err) {
  console.error(`multi-account: DRIVE FAILED: ${err?.stack ?? err}`);
  process.exitCode = 1;
} finally {
  await browser.close();
}
