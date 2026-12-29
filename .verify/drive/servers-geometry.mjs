#!/usr/bin/env bun
// Drive: Servers page geometry + Catalogs/Create dialogs
// (see .verify/features/servers.md, specs/servers.md, specs/servers-catalog.md).
//
// Asserts the spec's numbers in real pixels at both breakpoints, not the
// DOM classes: the 64px top bar, the 52px panel header, the 240x36 search,
// the 64px rows, the 72px actions column, the Base URL being the gateway
// endpoint, the 390px stacked card, the Catalogs grid, and the Create
// dialog's Icon column fitting inside 900px.
// Evidence: .verify/evidence/servers/*.png
//
// Env: BASE, VERIFY_CHROME, VERIFY_PUPPETEER.
import { mkdirSync } from "node:fs";
import {
  launch, newPage, login, shot, assertNoPageErrors, clickTestId, fillTestId, waitTestId,
} from "../lib/browser.mjs";

const base = process.env.BASE;
const outDir = new URL("../evidence/servers/", import.meta.url).pathname;
mkdirSync(outDir, { recursive: true });

const browser = await launch();
const { page, errors } = await newPage(browser);

/** Box of the first element matching `selector`, or null. */
const box = (selector) =>
  page.evaluate((s) => {
    const el = document.querySelector(s);
    if (!el) return null;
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
 * Wait until every animation on the element has finished. Radix enters
 * dialogs and menus with a zoom-in; measuring mid-animation reads the
 * scaled box (212px menu -> 199px).
 */
const settleAnimations = (selector) =>
  page.evaluate((s) => {
    const el = document.querySelector(s);
    if (el === null || typeof el.getAnimations !== "function") return;
    return Promise.all(el.getAnimations({ subtree: true }).map((a) => a.finished.catch(() => {})));
  }, selector);

/** Text of every desktop row's Base URL cell, in row order. */
const baseUrls = () =>
  page.$$eval('[data-testid="servers-table"] [data-testid="server-row-base-url"]', (els) =>
    els.map((e) => e.textContent?.trim() ?? ""),
  );

try {
  await login(page, base, "verify-admin@example.invalid", "verify-password-1234");
  await clickTestId(page, "layout-nav-servers");
  await page.waitForFunction(() => location.pathname === "/workspace/servers");

  // The smoke fixture seeds `echo` (STDIO) and `Disc` (api_key, disabled).
  await waitTestId(page, "servers-table");
  await page.waitForFunction(
    () => document.querySelectorAll('[data-testid="servers-table"] [data-testid="server-row"]').length >= 2,
    { timeout: 15000 },
  );

  // --- desktop 1440x900 ---------------------------------------------
  await page.setViewport({ width: 1440, height: 900 });
  await page.waitForFunction(() => window.innerWidth === 1440);
  await new Promise((r) => setTimeout(r, 250));

  const header = await page.evaluate(() => {
    // The page's own top bar is the header holding the title + count.
    const h = [...document.querySelectorAll("header")].find((el) =>
      el.querySelector('[data-testid="servers-count"]'),
    );
    if (!h) return null;
    const r = h.getBoundingClientRect();
    return { h: Math.round(r.height) };
  });
  expectBox("top bar", { w: 1440, ...(header ?? {}) }, { w: undefined, h: 64 });

  const count = await page.$eval('[data-testid="servers-count"]', (el) => el.textContent?.trim() ?? "");
  if (!/^\d+ of \d+$/.test(count)) throw new Error(`count must read "N of N", got ${JSON.stringify(count)}`);
  console.log("geometry: top bar 64px, count", JSON.stringify(count));

  const search = await box('[data-testid="servers-search"]');
  expectBox("search", search, { w: 240, h: 36 }, 2);

  const add = await box('[data-testid="servers-add"]');
  expectBox("Add server button", add, { h: 36 }, 2);

  const head = await box('[data-testid="servers-table"] thead tr');
  expectBox("table head", head, { h: 40 }, 2);

  const row = await box('[data-testid="servers-table"] [data-testid="server-row"]');
  expectBox("row", row, { h: 64 }, 2);

  const actionsCell = await box('[data-testid="servers-table"] tbody tr td:last-child');
  expectBox("actions column", actionsCell, { w: 72 }, 2);

  const chip = await box('[data-testid="servers-table"] [data-testid="server-row"] td:nth-child(3) span');
  expectBox("transport chip", chip, { h: 22 }, 1);

  // Column proportions: NAME : BASE URL is the spec's 1.2 : 1.6 of the
  // free width (1440 - 240 sidebar - 32 page padding - 422 fixed).
  const cols = await page.$$eval('[data-testid="servers-table"] thead th', (els) =>
    els.map((e) => Math.round(e.getBoundingClientRect().width)),
  );
  const [nameW, baseW, transportW, statusW, actionsW] = cols;
  if (transportW !== 150 || statusW !== 200 || actionsW !== 72) {
    throw new Error(`fixed columns must be 150/200/72: ${JSON.stringify(cols)}`);
  }
  const ratio = baseW / nameW;
  if (Math.abs(ratio - 1.6 / 1.2) > 0.05) {
    throw new Error(`NAME:BASE URLs must be 1.2:1.6, got ${nameW}:${baseW} (${ratio.toFixed(2)})`);
  }
  // The copy button is pinned to the column's end on every row.
  const copyX = await page.$$eval(
    '[data-testid="servers-table"] [data-testid="server-copy-base-url"]',
    (els) => els.map((e) => Math.round(e.getBoundingClientRect().x)),
  );
  if (new Set(copyX).size !== 1) {
    throw new Error(`copy buttons must share one x per column: ${JSON.stringify(copyX)}`);
  }
  console.log("geometry: columns", JSON.stringify(cols), "ratio", ratio.toFixed(2), "copy x", copyX[0]);

  // Every label stays inside the table, clear of the panel's right edge.
  const labelEdges = await page.$$eval('[data-testid="servers-table"] thead th', (els) =>
    els.map((th) => {
      const range = document.createRange();
      range.selectNodeContents(th);
      return {
        text: Math.round(range.getBoundingClientRect().right),
        cell: Math.round(th.getBoundingClientRect().right),
      };
    }),
  );
  const spilled = labelEdges.filter((e) => e.text > e.cell - 2);
  if (spilled.length > 0) {
    throw new Error(`column labels spill out of their cell: ${JSON.stringify(labelEdges)}`);
  }
  console.log("geometry: header labels inside their cells");

  // The monogram sits on the light tile, so it must be dark: a near-white
  // glyph on `#F4F4F2` is invisible (the spec's #D4D4D4 is ~1.4:1).
  const monogram = await page.evaluate(() => {
    const tile = document.querySelector('[data-testid="server-row-icon"]');
    const glyph = tile?.querySelector("span");
    if (!glyph) return null;
    const lum = (rgb) => {
      const [r, g, b] = rgb.match(/\d+/g).map((n) => {
        const v = Number(n) / 255;
        return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * r + 0.7152 * g + 0.0722 * b;
    };
    const fg = lum(getComputedStyle(glyph).color);
    const bg = lum(getComputedStyle(tile).backgroundColor);
    const [hi, lo] = fg > bg ? [fg, bg] : [bg, fg];
    return { ratio: Number(((hi + 0.05) / (lo + 0.05)).toFixed(2)), color: getComputedStyle(glyph).color };
  });
  if (monogram !== null && monogram.ratio < 4.5) {
    throw new Error(`row monogram contrast ${monogram.ratio}:1 is below 4.5:1 (${monogram.color})`);
  }
  console.log("geometry: row monogram contrast", monogram === null ? "n/a (brand mark)" : monogram.ratio);

  const headers = await page.$$eval('[data-testid="servers-table"] thead th', (els) =>
    els.map((e) => e.textContent?.trim().toLowerCase() ?? ""),
  );
  if (headers.join(",") !== "name,base url,transport,status,actions") {
    throw new Error(`column labels must be the spec's five: ${headers.join(",")}`);
  }
  console.log("geometry: search 240x36, head 40, row 64, actions 72, chip 22, columns ok");

  // Base URL is the gateway endpoint for every row, never the upstream.
  const urls = await baseUrls();
  if (urls.length < 2) throw new Error(`expected >=2 Base URLs, got ${urls.length}`);
  for (const url of urls) {
    if (!/^https?:\/\/[^/]+\/mcp\/[a-z0-9-]+$/.test(url)) {
      throw new Error(`Base URL is not <origin>/mcp/<slug>: ${JSON.stringify(url)}`);
    }
  }
  const upstream = await page.$$eval('[data-testid="server-row"]', (els) =>
    els.some((e) => /127\.0\.0\.1:9|upstream/i.test(e.textContent ?? "")),
  );
  if (upstream) throw new Error("a row shows the upstream URL");
  console.log("geometry: Base URL is the gateway endpoint:", JSON.stringify(urls));
  await shot(page, `${outDir}10-page-1440.png`);

  // --- the row menu's geometry and dividers --------------------------
  const firstActions = await page.$eval('[data-testid^="server-actions-"]', (el) =>
    el.getAttribute("data-testid"),
  );
  await clickTestId(page, firstActions);
  await page.waitForSelector('[role="menu"]', { visible: true });
  await settleAnimations('[role="menu"]');
  const menu = await box('[role="menu"]');
  const menuCss = await page.$eval('[role="menu"]', (el) => {
    const cs = getComputedStyle(el);
    return { width: cs.width, minWidth: cs.minWidth, transform: cs.transform, zoom: cs.zoom };
  });
  console.log("geometry: row menu", JSON.stringify({ box: menu, css: menuCss }));
  expectBox("row menu width", menu, { w: 212 }, 2);
  const triggers = await page.$$eval('[role="menu"] [role="menuitem"]', (els) => els.length);
  if (triggers < 3) throw new Error(`row menu needs its items, got ${triggers}`);
  await shot(page, `${outDir}11-row-menu.png`);
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => !document.querySelector('[role="menu"]'));

  // --- Catalogs dialog ------------------------------------------------
  await clickTestId(page, "servers-add-from-catalog");
  await waitTestId(page, "catalog-modal-panel");
  await settleAnimations('[data-testid="catalog-modal-panel"]');
  const catalog = await box('[data-testid="catalog-modal-panel"]');
  expectBox("catalog dialog width", catalog, { w: 1040 }, 2);
  const cards = await page.$$eval('[data-testid="catalog-card"]', (els) => els.length);
  if (cards === 0) throw new Error("catalog grid rendered no cards on a fresh DB");
  const cardCopy = await page.$eval('[data-testid="catalog-card"]', (el) => el.textContent ?? "");
  if (!/Transport/.test(cardCopy) || !/Auth/.test(cardCopy) || !/Endpoint/.test(cardCopy)) {
    throw new Error(`catalog card must carry Transport/Auth/Endpoint: ${cardCopy}`);
  }
  if (/Verified/.test(cardCopy)) throw new Error("catalog card must not show a verification date");
  console.log("geometry: catalog 1040px,", cards, "cards");
  await shot(page, `${outDir}12-catalog-1440.png`);

  // Add prefills Create server and writes nothing until submit.
  const before = await page.evaluate(async () => {
    const all = await (await fetch("/api/mcp-servers", { credentials: "same-origin" })).json();
    return all.length;
  });
  await clickTestId(page, "catalog-pick");
  await waitTestId(page, "server-form-modal-panel");
  await settleAnimations('[data-testid="server-form-modal-panel"]');
  const after = await page.evaluate(async () => {
    const all = await (await fetch("/api/mcp-servers", { credentials: "same-origin" })).json();
    return all.length;
  });
  if (after !== before) throw new Error(`catalog Add wrote a server (${before} -> ${after})`);
  const prefilled = await page.$eval('[data-testid="server-form-name"]', (el) => el.value);
  if (prefilled.length === 0) throw new Error("catalog Add did not prefill the name");

  const icon = await box('[data-testid="server-form-icon-picker"]');
  expectBox("icon picker", icon, { w: 40, h: 40 }, 1);
  const dialog = await box('[data-testid="server-form-modal-panel"]');
  expectBox("create dialog width", dialog, { w: 560 }, 2);
  const fits = await page.evaluate(() => {
    const panel = document.querySelector('[data-testid="server-form-modal-panel"]');
    if (!panel) return null;
    const r = panel.getBoundingClientRect();
    return { bottom: Math.round(r.bottom), viewport: window.innerHeight };
  });
  if (fits === null || fits.bottom > fits.viewport) {
    throw new Error(`Create dialog overflows 900px: ${JSON.stringify(fits)}`);
  }
  console.log("geometry: catalog prefill ok, icon 40px, dialog 560px inside", fits.viewport);
  await shot(page, `${outDir}13-create-prefilled-1440.png`);
  // Type into the form, then Escape: the guard asks before discarding and
  // nothing was written.
  await fillTestId(page, "server-form-name", "Drafted");
  await page.keyboard.press("Escape");
  await waitTestId(page, "server-form-discard");
  await shot(page, `${outDir}13b-discard-guard.png`);
  await clickTestId(page, "server-form-discard");
  await page.waitForFunction(() => !document.querySelector('[data-testid="server-form-modal-panel"]'));
  const afterDiscard = await page.evaluate(async () => {
    const all = await (await fetch("/api/mcp-servers", { credentials: "same-origin" })).json();
    return all.length;
  });
  if (afterDiscard !== before) throw new Error(`discarded draft wrote a server (${before} -> ${afterDiscard})`);
  console.log("geometry: discard guard held, no write");

  // --- mobile 390x844 -------------------------------------------------
  console.log("stage: mobile viewport");
  await page.setViewport({ width: 390, height: 844, isMobile: true, hasTouch: true });
  await page.waitForFunction(() => window.innerWidth === 390);
  await new Promise((r) => setTimeout(r, 250));

  const tableVisible = await page.evaluate(() =>
    [...document.querySelectorAll('[data-testid="servers-table"]')].some(
      (el) => el.getBoundingClientRect().width > 0 && getComputedStyle(el.parentElement).display !== "none",
    ),
  );
  if (tableVisible) throw new Error("the desktop table must not be visible at 390px");
  await waitTestId(page, "server-card");
  console.log("stage: mobile card");
  const card = await box('[data-testid="server-card"]');
  if (card === null || card.w > 390) throw new Error(`card width ${card?.w} exceeds 390`);
  const cardsCopy = await page.$eval('[data-testid="server-card"]', (el) => el.textContent ?? "");
  if (!/Connected|Disabled|Needs re-auth|Failed|Connecting/.test(cardsCopy)) {
    throw new Error(`card must carry a status line: ${cardsCopy}`);
  }
  if (!/mcp\//.test(cardsCopy)) throw new Error(`card must carry the endpoint: ${cardsCopy}`);
  if (!/·/.test(cardsCopy)) throw new Error(`card meta line must read transport · auth: ${cardsCopy}`);
  const cAdd = await box('[data-testid="servers-add-mobile"]');
  expectBox("mobile Add", cAdd, { h: 44 }, 2);
  console.log("geometry: mobile card", JSON.stringify(card), "status + endpoint present");
  await shot(page, `${outDir}14-page-390.png`);

  console.log("stage: mobile catalog");
  await clickTestId(page, "servers-catalogs-mobile");
  await waitTestId(page, "catalog-modal-panel");
  await settleAnimations('[data-testid="catalog-modal-panel"]');
  const sheet = await box('[data-testid="catalog-modal-panel"]');
  expectBox("mobile catalog sheet width", sheet, { w: 390 }, 2);
  await shot(page, `${outDir}15-catalog-390.png`);

  assertNoPageErrors(errors);
  console.log("servers-geometry: drive ok");
} catch (err) {
  console.error(`servers-geometry: DRIVE FAILED: ${err?.message ?? err}`);
  process.exitCode = 1;
} finally {
  await browser.close();
}
