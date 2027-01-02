#!/usr/bin/env bun
// Drive: Virtual Keys page geometry + dialogs
// (see .verify/features/virtual-keys.md, specs/virtual-keys.md).
//
// Asserts the spec's numbers in real pixels at 1440x900 and 390x844: the
// 64px top bar, 52px panel header, 240x36 search, 40px head, 64px rows,
// 96/96/104/132/150/72 fixed columns with Name:Key = 1.15:1.05, column
// starts aligned head-vs-row and the Key label over its mask, the mask
// not a control, the 212px actions menu with View grants/Rotate/Edit/rule/
// Revoke, the 560px Create dialog, the 540px Created dialog, and the
// 390x844 card at 175-181px with no table and no horizontal scroll.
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
const outDir = new URL("../evidence/virtual-keys/", import.meta.url).pathname;
mkdirSync(outDir, { recursive: true });

const browser = await launch();
const { page, errors } = await newPage(browser);
// Copy in the Created dialog writes the real clipboard; headless Chrome
// needs the grant (same CDP grant keys-and-mcp.mjs uses).
{
  const cdp = await page.createCDPSession();
  await cdp.send("Browser.grantPermissions", {
    origin: base,
    permissions: ["clipboardReadWrite", "clipboardSanitizedWrite"],
  });
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** Box of the first element matching `selector`, or null. */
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

/**
 * Wait until every animation on the element has finished: Radix enters
 * dialogs/menus with a zoom-in, and measuring mid-animation reads the
 * scaled box (212px menu -> 199px).
 */
const settleAnimations = (selector) =>
  page.evaluate((s) => {
    const el = document.querySelector(s);
    if (el === null || typeof el.getAnimations !== "function") return;
    return Promise.all(el.getAnimations({ subtree: true }).map((a) => a.finished.catch(() => {})));
  }, selector);

async function waitFor(check, label, timeout = 15000, arg = undefined) {
  const started = Date.now();
  while (Date.now() - started < timeout) {
    if (await page.evaluate(check, arg)) return;
    await sleep(100);
  }
  throw new Error(`timed out waiting for ${label}`);
}

const rowForName = (name) =>
  page.evaluate((n) => {
    const tr = [...document.querySelectorAll('[data-testid="virtual-key-row"]')].find(
      (r) => r.querySelector('[data-testid="virtual-key-row-name"]')?.textContent === n,
    );
    if (!tr) return null;
    return {
      status: tr.getAttribute("data-status"),
      mask: tr.querySelector('[data-testid="virtual-key-row-mask"]')?.textContent ?? "",
      servers: tr.querySelector('[data-testid="virtual-key-row-servers"]')?.textContent ?? "",
      vmcps: tr.querySelector('[data-testid="virtual-key-row-vmcps"]')?.textContent ?? "",
    };
  }, name);

try {
  await login(page, base, "verify-admin@example.invalid", "verify-password-1234");

  // The smoke fixture seeds `echo` before the geometry drive; wait until
  // it is connected so the grant row carries a tool count.
  let fixtures = null;
  const started = Date.now();
  while (Date.now() - started < 20000) {
    fixtures = await page.evaluate(async () => {
      const servers = await (await fetch("/api/mcp-servers", { credentials: "same-origin" })).json();
      const echo = servers.find((s) => s.slug === "echo");
      if (!echo || echo.status?.status !== "connected") return null;
      return { echoId: echo.id };
    });
    if (fixtures !== null) break;
    await sleep(200);
  }
  if (fixtures === null) throw new Error("seeded echo server did not connect");

  // Seed the geometry rows: two Active keys (one with both a server and a
  // VMCP grant so both chip cells render) and one Revoked key for the
  // status column. The VMCP is this drive's own, named in the chip.
  const vmcpSlug = `geo-vk-${runId.slice(-6)}`;
  const seeded = await page.evaluate(async ({ echoId, vmcpSlug, runId }) => {
    const vmcpRes = await fetch("/api/virtual-mcp", {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ slug: vmcpSlug, name: "Geo endpoint" }),
    });
    if (!vmcpRes.ok) throw new Error(`seed vmcp: ${vmcpRes.status} ${await vmcpRes.text()}`);
    const vmcp = await vmcpRes.json();
    const ruleRes = await fetch(`/api/virtual-mcp/${vmcp.id}/tools`, {
      method: "PUT",
      credentials: "same-origin",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ tools: [{ server_id: echoId, tool_pattern: "*", mode: "include" }] }),
    });
    if (!ruleRes.ok) throw new Error(`seed vmcp rule: ${ruleRes.status} ${await ruleRes.text()}`);
    const mk = async (name, preset, grants) => {
      const res = await fetch("/api/virtual-keys", {
        method: "POST",
        credentials: "same-origin",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ name, expiry_preset: preset, grants }),
      });
      if (!res.ok) throw new Error(`seed key ${name}: ${res.status} ${await res.text()}`);
      return (await res.json()).id;
    };
    const serverGrant = { target_kind: "server", target_id: echoId, mode: "all" };
    const vmcpGrant = { target_kind: "vmcp", target_id: vmcp.id, mode: "all" };
    const alpha = await mk(`geo-alpha-${runId}`, "90d", [serverGrant, vmcpGrant]);
    const beta = await mk(`geo-beta-${runId}`, "1y", [serverGrant]);
    const gamma = await mk(`geo-gamma-${runId}`, "30d", [serverGrant]);
    const revoked = await fetch(`/api/virtual-keys/${gamma}`, {
      method: "DELETE",
      credentials: "same-origin",
    });
    if (!revoked.ok) throw new Error(`revoke gamma: ${revoked.status}`);
    return { vmcpId: vmcp.id, alpha, beta, gamma };
  }, { echoId: fixtures.echoId, vmcpSlug, runId });
  const alphaName = `geo-alpha-${runId}`;
  const betaName = `geo-beta-${runId}`;
  const gammaName = `geo-gamma-${runId}`;
  const createdName = `geo-created-${runId}`;

  await clickTestId(page, "layout-nav-virtual-keys");
  await page.waitForFunction(() => location.pathname === "/workspace/virtual-keys");
  await waitTestId(page, "virtual-keys-table");
  await waitFor(
    (name) => [...document.querySelectorAll('[data-testid="virtual-key-row"]')].some(
      (r) => r.querySelector('[data-testid="virtual-key-row-name"]')?.textContent === name),
    "seeded alpha row",
    15000,
    alphaName,
  );

  // --- desktop 1440x900 ---------------------------------------------
  await page.setViewport({ width: 1440, height: 900 });
  await page.waitForFunction(() => window.innerWidth === 1440);
  await sleep(250);

  const header = await page.evaluate(() => {
    const h = [...document.querySelectorAll("header")].find((el) =>
      el.querySelector('[data-testid="virtual-keys-count"]'));
    if (!h) return null;
    return { h: Math.round(h.getBoundingClientRect().height) };
  });
  expectBox("top bar", header === null ? null : { w: 1440, ...header }, { h: 64 }, 1);
  expectBox("panel header", await box('[data-testid="virtual-keys-panel-header"]'), { h: 52 }, 1);
  expectBox("search", await box('[data-testid="virtual-keys-search"]'), { w: 240, h: 36 }, 2);
  expectBox("New key", await box('[data-testid="virtual-keys-add"]'), { h: 36 }, 2);
  expectBox("table head", await box('[data-testid="virtual-keys-table"] thead tr'), { h: 40 }, 2);
  expectBox("row", await box('[data-testid="virtual-key-row"]'), { h: 64 }, 1);

  // 8 columns: Name 1.15, Key 1.05, then 96/96/104/132/150/72.
  const cols = await page.$$eval('[data-testid="virtual-keys-table"] thead th', (els) =>
    els.map((e) => ({
      label: e.textContent?.trim() ?? "",
      x: Math.round(e.getBoundingClientRect().x),
      w: Math.round(e.getBoundingClientRect().width),
    })));
  if (cols.length !== 8) throw new Error(`table must have 8 columns: ${JSON.stringify(cols)}`);
  const labels = cols.map((c) => c.label);
  if (labels.join(",") !== "Name,Key,Created,Expires,Status,MCP servers,Virtual MCPs,Actions") {
    throw new Error(`column labels must be the spec's eight: ${labels.join(",")}`);
  }
  const widths = cols.map((c) => c.w);
  const fixed = widths.slice(2);
  if (fixed.join(",") !== "96,96,104,132,150,72") {
    throw new Error(`fixed columns must be 96/96/104/132/150/72: ${JSON.stringify(widths)}`);
  }
  const ratio = widths[0] / widths[1];
  const wantRatio = 1.15 / 1.05;
  if (Math.abs(ratio - wantRatio) > 0.02) {
    throw new Error(`Name:Key ratio must be ${wantRatio.toFixed(4)}: got ${ratio.toFixed(4)} (${widths[0]}/${widths[1]})`);
  }
  console.log("geometry: top bar 64, panel 52, search 240x36, head 40, row 64, columns", JSON.stringify(widths));

  // Every row starts each cell at its head's x (within 1px), and the Key
  // label sits over each row's mask.
  const align = await page.evaluate(() => {
    const ths = [...document.querySelectorAll('[data-testid="virtual-keys-table"] thead th')]
      .map((e) => Math.round(e.getBoundingClientRect().x));
    return [...document.querySelectorAll('[data-testid="virtual-key-row"]')].map((tr) => ({
      name: tr.querySelector('[data-testid="virtual-key-row-name"]')?.textContent ?? "",
      cells: [...tr.querySelectorAll("td")].map((e) => Math.round(e.getBoundingClientRect().x)),
      maskX: Math.round(tr.querySelector('[data-testid="virtual-key-row-mask"]')?.getBoundingClientRect().x ?? -1),
    }));
  });
  for (const row of align) {
    if (row.cells.length !== 8) throw new Error(`row ${row.name} must have 8 cells: ${row.cells.length}`);
    for (let i = 0; i < 8; i += 1) {
      if (Math.abs(row.cells[i] - cols[i].x) > 1) {
        throw new Error(`row ${row.name} cell ${i} starts at ${row.cells[i]}, head at ${cols[i].x}`);
      }
    }
    if (Math.abs(row.maskX - cols[1].x) > 1) {
      throw new Error(`row ${row.name} mask starts at ${row.maskX}, Key label at ${cols[1].x}`);
    }
  }
  console.log(`geometry: ${align.length} rows align with the head; Key label over mask`);

  // Rows: mask format, chips, statuses; the mask is text, not a control.
  const alpha = await rowForName(alphaName);
  if (alpha === null) throw new Error("alpha row missing");
  if (alpha.status !== "active") throw new Error(`alpha row must be active: ${alpha.status}`);
  if (!/^fmk_•{12}[0-9a-f]{4}$/.test(alpha.mask)) {
    throw new Error(`mask must be fmk_ + 12 bullets + 4 chars: ${JSON.stringify(alpha.mask)}`);
  }
  if (!alpha.servers.includes("Echo")) throw new Error(`alpha row must show the Echo chip: ${alpha.servers}`);
  if (!alpha.vmcps.includes("Geo endpoint")) {
    throw new Error(`alpha row must show the VMCP chip: ${alpha.vmcps}`);
  }
  if ((await rowForName(betaName))?.status !== "active") throw new Error("beta row must be active");
  if ((await rowForName(gammaName))?.status !== "revoked") throw new Error("gamma row must be revoked");
  const maskSafety = await page.evaluate((name) => {
    const tr = [...document.querySelectorAll('[data-testid="virtual-key-row"]')].find(
      (r) => r.querySelector('[data-testid="virtual-key-row-name"]')?.textContent === name,
    );
    const td = tr?.querySelector('[data-testid="virtual-key-row-mask"]')?.closest("td");
    const maskEl = tr?.querySelector('[data-testid="virtual-key-row-mask"]');
    return {
      maskTag: maskEl?.tagName ?? null,
      controlsInMask: td ? td.querySelectorAll('button, a, input, [role="button"]').length : -1,
      rowButtons: tr ? tr.querySelectorAll("button").length : -1,
    };
  }, alphaName);
  if (maskSafety.maskTag !== "P" || maskSafety.controlsInMask !== 0) {
    throw new Error(`the key mask must be text with no control: ${JSON.stringify(maskSafety)}`);
  }
  if (maskSafety.rowButtons !== 1) {
    throw new Error(`a row carries only its actions button (no copy control): ${JSON.stringify(maskSafety)}`);
  }
  console.log("geometry: mask not a control, no copy button in the row");
  await shot(page, `${outDir}20-page-1440.png`);

  // --- 212px actions menu on an Active row ----------------------------
  const activeActions = await page.evaluate((name) => {
    const tr = [...document.querySelectorAll('[data-testid="virtual-key-row"]')].find(
      (r) => r.querySelector('[data-testid="virtual-key-row-name"]')?.textContent === name,
    );
    return tr?.querySelector('[data-testid^="virtual-key-actions-"]')?.getAttribute("data-testid") ?? null;
  }, alphaName);
  if (activeActions === null) throw new Error("alpha actions trigger missing");
  await clickTestId(page, activeActions);
  await page.waitForSelector('[role="menu"]', { visible: true });
  await settleAnimations('[role="menu"]');
  expectBox("actions menu width", await box('[role="menu"]'), { w: 212 }, 2);
  const items = await page.$$eval('[role="menu"] [role="menuitem"]', (els) =>
    els.map((e) => e.textContent?.trim() ?? ""));
  const wantItems = ["View grants", `Rotate ${alphaName} key`, "Edit", "Revoke"];
  if (items.join("|") !== wantItems.join("|")) {
    throw new Error(`active actions menu must be ${JSON.stringify(wantItems)}: ${JSON.stringify(items)}`);
  }
  const separators = await page.$$eval('[role="menu"] [role="separator"]', (els) => els.length);
  if (separators !== 1) throw new Error(`actions menu must carry one separator above Revoke: ${separators}`);
  console.log("geometry: actions menu 212px, items", JSON.stringify(items));
  await shot(page, `${outDir}21-actions-menu-1440.png`);
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => !document.querySelector('[role="menu"]'));
  await sleep(150);

  // --- 560px Create dialog + 540px Created dialog ---------------------
  await clickTestId(page, "virtual-keys-add");
  await waitTestId(page, "key-form-modal-panel");
  await settleAnimations('[data-testid="key-form-modal-panel"]');
  const createDialog = await box('[data-testid="key-form-modal-panel"]');
  expectBox("Create dialog width", createDialog, { w: 560 }, 2);
  if (createDialog.x < 0 || createDialog.x + createDialog.w > 1440) {
    throw new Error(`Create dialog outside 1440: ${JSON.stringify(createDialog)}`);
  }
  await fillTestId(page, "key-form-name", createdName);
  await selectOption(page, "key-form-expires", "90 days");
  await clickTestId(page, `key-form-grant-server-${fixtures.echoId}`);
  await waitFor(
    () => /^1 of [1-9]\d* selected$/.test(
      document.querySelector('[data-testid="key-form-server-count"]')?.textContent ?? ""),
    "server grant count 1 of N selected",
  );
  await shot(page, `${outDir}22-create-dialog-1440.png`);
  await clickTestId(page, "key-form-submit");
  await waitTestId(page, "key-created-token");
  await waitTestId(page, "key-created-modal-panel");
  await settleAnimations('[data-testid="key-created-modal-panel"]');
  const createdDialog = await box('[data-testid="key-created-modal-panel"]');
  expectBox("Created dialog width", createdDialog, { w: 540 }, 2);
  await shot(page, `${outDir}23-created-dialog-1440.png`);
  await clickTestId(page, "key-created-copy");
  await waitFor(
    () => document.querySelector('[data-testid="key-created-live"]')?.textContent === "Key copied",
    "Created copy announces Key copied",
  );
  await clickTestId(page, "key-created-close");
  await page.waitForFunction(() => !document.querySelector('[data-testid="key-created-modal-panel"]'));
  await waitFor(
    (name) => [...document.querySelectorAll('[data-testid="virtual-key-row"]')].some(
      (r) => r.querySelector('[data-testid="virtual-key-row-name"]')?.textContent === name),
    "created row after dialog",
    15000,
    createdName,
  );
  const createdMask = (await rowForName(createdName))?.mask ?? "";
  if (!/^fmk_•{12}[0-9a-f]{4}$/.test(createdMask)) {
    throw new Error(`created row mask: ${JSON.stringify(createdMask)}`);
  }
  console.log("geometry: Create 560px, Created 540px, created row renders mask", JSON.stringify(createdMask));

  // --- mobile 390x844 -------------------------------------------------
  console.log("stage: mobile viewport");
  await page.setViewport({ width: 390, height: 844, isMobile: true, hasTouch: true });
  await page.waitForFunction(() => window.innerWidth === 390);
  await sleep(250);

  const tableVisible = await page.evaluate(() =>
    [...document.querySelectorAll('[data-testid="virtual-keys-table"]')].some(
      (el) => el.getBoundingClientRect().width > 0 && getComputedStyle(el.parentElement).display !== "none"));
  if (tableVisible) throw new Error("the desktop table must not be visible at 390px");
  await waitTestId(page, "virtual-key-card");
  const mobileHeader = await page.evaluate(() => {
    const h = [...document.querySelectorAll("header")].find((el) =>
      el.querySelector('[data-testid="virtual-keys-count"]'));
    const add = document.querySelector('[data-testid="virtual-keys-add"]');
    return {
      h: h ? Math.round(h.getBoundingClientRect().height) : null,
      addLabel: add instanceof HTMLElement ? add.innerText.trim() : null,
    };
  });
  if (mobileHeader.h !== 54) throw new Error(`mobile top bar must be 54px: ${JSON.stringify(mobileHeader)}`);
  if (mobileHeader.addLabel !== "New key") {
    throw new Error(`mobile New label must read "New key": ${JSON.stringify(mobileHeader.addLabel)}`);
  }
  expectBox("mobile panel header", await box('[data-testid="virtual-keys-panel-header"]'), { h: 48 }, 2);

  const cardInfo = await page.evaluate((name) => {
    const card = [...document.querySelectorAll('[data-testid="virtual-key-card"]')].find(
      (c) => c.querySelector('[data-testid="virtual-key-row-name"]')?.textContent === name);
    if (!card) return null;
    const r = card.getBoundingClientRect();
    return {
      x: Math.round(r.x),
      y: Math.round(r.y),
      w: Math.round(r.width),
      h: Math.round(r.height),
      status: card.getAttribute("data-status"),
      mask: card.querySelector('[data-testid="virtual-key-row-mask"]')?.textContent ?? "",
      meta: card.querySelector('[data-testid="virtual-key-row-meta"]')?.textContent ?? "",
      text: card.textContent ?? "",
      scrollWidth: document.documentElement.scrollWidth,
      innerWidth: window.innerWidth,
    };
  }, alphaName);
  if (cardInfo === null) throw new Error("mobile alpha card missing");
  if (cardInfo.w > 390) throw new Error(`card width ${cardInfo.w} exceeds 390`);
  if (cardInfo.h < 175 || cardInfo.h > 181) {
    throw new Error(`390px card must measure 175-181px: got ${cardInfo.h} (${JSON.stringify(cardInfo)})`);
  }
  if (!/^fmk_•{4}…[0-9a-f]{4}$/.test(cardInfo.mask)) {
    throw new Error(`mobile mask must shorten to fmk_••••…<last4>: ${JSON.stringify(cardInfo.mask)}`);
  }
  if (cardInfo.status !== "active") throw new Error(`mobile alpha card status: ${cardInfo.status}`);
  if (!cardInfo.meta.includes("verify-admin@example.invalid")) {
    throw new Error(`mobile card meta must carry the owner: ${cardInfo.meta}`);
  }
  for (const piece of ["Created", "Expires", "MCP servers", "Virtual MCPs", "Echo", "Geo endpoint", "Active"]) {
    if (!cardInfo.text.includes(piece)) {
      throw new Error(`mobile card missing ${JSON.stringify(piece)}: ${cardInfo.text}`);
    }
  }
  if (cardInfo.scrollWidth > cardInfo.innerWidth) {
    throw new Error(`horizontal scroll at 390px: ${cardInfo.scrollWidth} > ${cardInfo.innerWidth}`);
  }
  console.log("geometry: mobile bar 54, panel 48, card", JSON.stringify({ w: cardInfo.w, h: cardInfo.h }), "mask", JSON.stringify(cardInfo.mask));
  await shot(page, `${outDir}24-page-390.png`);

  // Revoke the geometry fixture's keys (the audit trail keeps the rows)
  // and remove its VMCP so later drives see the seeded list only.
  await page.evaluate(async ({ names, vmcpId }) => {
    const keys = await (await fetch("/api/virtual-keys", { credentials: "same-origin" })).json();
    for (const k of keys.filter((x) => names.includes(x.name))) {
      await fetch(`/api/virtual-keys/${k.id}`, { method: "DELETE", credentials: "same-origin" });
    }
    await fetch(`/api/virtual-mcp/${vmcpId}`, { method: "DELETE", credentials: "same-origin" });
  }, { names: [alphaName, betaName, gammaName, createdName], vmcpId: seeded.vmcpId });

  assertNoPageErrors(errors);
  console.log("virtual-keys-geometry: drive ok");
} catch (err) {
  console.error(`virtual-keys-geometry: DRIVE FAILED: ${err?.message ?? err}`);
  process.exitCode = 1;
} finally {
  await browser.close();
}
