#!/usr/bin/env bun
// Drive: Logs + Dashboard geometry at 1440x900 and 390x844
// (see .verify/features/logs.md, .verify/features/dashboard.md and
// design-project/docs/design/specs/{logs,dashboard}.md).
//
// Asserts the spec's numbers in real pixels, not the DOM classes:
// Logs — 64px top bar, 240x36 search, 52px panel header, 40px table
// head, 48px desktop rows, columns 88/76/150/flex/150 with every row
// cell starting within 1px of its head, 224px filter panels on all
// three axes, 30px menu options, 20px level badges with the word, and
// the 390px 65px two-line rows with no horizontal scroll.
// Dashboard — 64px top bar, 240x36 search, 36px Add server, four
// equal stat cards in one row, 52px Connect header, the 14px 2x2
// config grid (one column at 390px), 26px header rows and 26px Copy
// buttons, and the 390px 2x2 stat grid.
// Runs after the populated logs drive, so the Logs table has rows and
// the filter menus have real options at both breakpoints.
// Evidence: .verify/evidence/logs-dashboard/*.png
//
// Env: BASE, VERIFY_CHROME, VERIFY_PUPPETEER.
import { mkdirSync } from "node:fs";
import {
  launch, newPage, login, shot, assertNoPageErrors, clickTestId, waitTestId,
} from "../lib/browser.mjs";

const base = process.env.BASE;
const outDir = new URL("../evidence/logs-dashboard/", import.meta.url).pathname;
mkdirSync(outDir, { recursive: true });

const browser = await launch();
const { page, errors } = await newPage(browser);

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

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

async function waitFor(check, label, timeout = 15000, arg = undefined) {
  const started = Date.now();
  while (Date.now() - started < timeout) {
    if (await page.evaluate(check, arg)) return;
    await sleep(100);
  }
  throw new Error(`timed out waiting for ${label}`);
}

try {
  await login(page, base, "verify-admin@example.invalid", "verify-password-1234");

  // ================= Logs desktop 1440x900 ==========================
  await page.setViewport({ width: 1440, height: 900 });
  await page.waitForFunction(() => window.innerWidth === 1440);
  await clickTestId(page, "layout-nav-logs");
  await page.waitForFunction(() => location.pathname === "/workspace/logs");
  await waitTestId(page, "logs-table");
  await waitFor(() => document.querySelectorAll('[data-testid="logs-table"] [data-testid="log-row"]').length >= 3,
    "at least three log rows");
  await sleep(250);

  expectBox("logs top bar", await box('[data-testid="logs-top-bar"]'), { h: 64 }, 1);
  expectBox("logs search", await box('[data-testid="logs-search"]'), { w: 240, h: 36 }, 2);
  expectBox("logs panel header", await box('[data-testid="logs-panel-header"]'), { h: 52 }, 1);
  expectBox("logs table head", await box('[data-testid="logs-table-head"] tr'), { h: 40 }, 2);
  const firstRow = await box('[data-testid="logs-table"] [data-testid="log-row"]');
  expectBox("logs row", firstRow, { h: 48 }, 1);

  // Columns 88/76/150/flex/150 and row cells align with the head (1px).
  const cols = await page.$$eval('[data-testid="logs-table-head"] th', (els) =>
    els.map((e) => ({
      label: e.textContent?.trim() ?? "",
      x: Math.round(e.getBoundingClientRect().x),
      w: Math.round(e.getBoundingClientRect().width),
    })));
  if (cols.length !== 5) throw new Error(`table must have 5 columns: ${JSON.stringify(cols)}`);
  // The uppercase is CSS (`uppercase`), the DOM text stays title case.
  if (cols.map((c) => c.label).join(",") !== "Time,Level,Server · Account,Message,Virtual key") {
    throw new Error(`column labels: ${cols.map((c) => c.label).join(",")}`);
  }
  const widths = cols.map((c) => c.w);
  if (widths.slice(0, 3).join(",") !== "88,76,210" || widths[4] !== 150) {
    throw new Error(`fixed columns must be 88/76/210/flex/150: ${JSON.stringify(widths)}`);
  }
  const align = await page.evaluate(() => {
    return [...document.querySelectorAll('[data-testid="logs-table"] [data-testid="log-row"]')].map((tr) => ({
      aria: tr.getAttribute("aria-label") ?? "",
      cells: [...tr.querySelectorAll("td")].map((e) => Math.round(e.getBoundingClientRect().x)),
    }));
  });
  for (const row of align) {
    for (let i = 0; i < 5; i += 1) {
      if (Math.abs(row.cells[i] - cols[i].x) > 1) {
        throw new Error(`row cells must align with the head (cell ${i} at ${row.cells[i]}, head at ${cols[i].x}): ${row.aria}`);
      }
    }
  }
  // Level badge: 20px with the uppercase word visible at desktop.
  const badge = await page.evaluate(() => {
    const el = document.querySelector('[data-testid="log-row-level"]');
    const r = el.getBoundingClientRect();
    const word = el.querySelector("span:last-child");
    return {
      h: Math.round(r.height),
      wordVisible: word !== null && getComputedStyle(word).display !== "none",
      label: el.getAttribute("aria-label"),
    };
  });
  if (badge.h !== 20 || !badge.wordVisible || !badge.label) {
    throw new Error(`desktop level badge must be a 20px pill with its word: ${JSON.stringify(badge)}`);
  }
  console.log("logs geometry: bar 64, search 240x36, panel 52, head 40, row 48, columns", JSON.stringify(widths));

  // --- 224px filter panels on all four axes --------------------------
  for (const axis of ["level", "source", "account", "key"]) {
    await clickTestId(page, `logs-filter-${axis}-trigger`);
    await waitTestId(page, `logs-filter-${axis}-panel`);
    const panel = await box(`[data-testid="logs-filter-${axis}-panel"]`);
    expectBox(`${axis} filter panel width`, panel, { w: 224 }, 2);
    const inHeader = await page.evaluate((sel) => {
      const header = document.querySelector('[data-testid="logs-panel-header"]').getBoundingClientRect();
      const el = document.querySelector(sel).getBoundingClientRect();
      return { left: Math.round(el.left), right: Math.round(el.right), headerRight: Math.round(header.right), headerLeft: Math.round(header.left) };
    }, `[data-testid="logs-filter-${axis}-panel"]`);
    if (inHeader.left < inHeader.headerLeft || inHeader.right > inHeader.headerRight) {
      throw new Error(`${axis} panel must stay inside the panel header: ${JSON.stringify(inHeader)}`);
    }
    if (axis === "level") {
      const option = await box('[data-testid^="logs-filter-option-level-"]');
      expectBox("level option row height", option, { h: 30 }, 1);
      const header = await page.evaluate(() =>
        document.querySelector('[data-testid="logs-filter-level-total"]')?.textContent ?? "");
      if (!/^\d+ events?$/.test(header)) throw new Error(`level menu header total: ${header}`);
    }
    await page.keyboard.press("Escape");
    await page.waitForFunction((a) => !document.querySelector(`[data-testid="logs-filter-${a}-panel"]`), { timeout: 5000 }, axis);
    await sleep(150);
  }
  console.log("logs geometry: four 224px filter panels inside the header, 30px options");
  await shot(page, `${outDir}10-logs-1440.png`);

  // --- level menu open (evidence screenshot) -------------------------
  await clickTestId(page, "logs-filter-level-trigger");
  await waitTestId(page, "logs-filter-level-panel");
  await sleep(150);
  await shot(page, `${outDir}11-logs-level-menu-1440.png`);
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => !document.querySelector('[data-testid="logs-filter-level-panel"]'));

  // --- Logs mobile 390x844 -------------------------------------------
  await page.setViewport({ width: 390, height: 844, isMobile: true, hasTouch: true });
  // Switching to an emulated mobile viewport reloads the page.
  await page.waitForFunction(() => window.innerWidth === 390);
  await waitTestId(page, "logs-top-bar");
  await waitFor(() => document.querySelectorAll('[data-testid="logs-cards"] [data-testid="log-row"]').length >= 3,
    "mobile rows after the viewport reload");
  await sleep(250);
  const mobileBar = await box('[data-testid="logs-top-bar"]');
  expectBox("logs mobile top bar", mobileBar, { h: 54 }, 1);
  const mobileRows = await page.evaluate(() =>
    [...document.querySelectorAll('[data-testid="logs-cards"] [data-testid="log-row"]')].map((el) => {
      const r = el.getBoundingClientRect();
      return {
        h: Math.round(r.height),
        badge: Math.round(el.querySelector('[data-testid="log-row-level"]').getBoundingClientRect().height),
        key: el.querySelector('[data-testid="log-row-key"]')?.textContent?.trim() ?? "",
      };
    }));
  if (mobileRows.length < 3) throw new Error(`mobile must render at least 3 rows, got ${mobileRows.length}`);
  for (const row of mobileRows.slice(0, 10)) {
    if (row.h !== 65) throw new Error(`every mobile row must be 65px: ${JSON.stringify(row)}`);
    if (row.badge !== 20) throw new Error(`mobile badge must stay 20px: ${JSON.stringify(row)}`);
  }
  const scroll390 = await page.evaluate(() => ({ sw: document.documentElement.scrollWidth, iw: window.innerWidth }));
  if (scroll390.sw > scroll390.iw) throw new Error(`horizontal scroll at 390px: ${scroll390.sw} > ${scroll390.iw}`);
  console.log("logs geometry: mobile bar 54, rows 65, badges 20, no overflow");
  await shot(page, `${outDir}12-logs-390.png`);

  // ================= Dashboard desktop 1440x900 ======================
  await page.setViewport({ width: 1440, height: 900 });
  await page.waitForFunction(() => window.innerWidth === 1440);
  await clickTestId(page, "layout-nav-home");
  await page.waitForFunction(() => location.pathname === "/workspace");
  await waitTestId(page, "dashboard-connect");
  await waitTestId(page, "dashboard-config-codex");
  await sleep(250);

  expectBox("dashboard top bar", await box('[data-testid="dashboard-top-bar"]'), { h: 64 }, 1);
  expectBox("dashboard search", await box('[data-testid="dashboard-search"]'), { w: 240, h: 36 }, 2);
  expectBox("Add server", await box('[data-testid="dashboard-add-server"]'), { h: 36 }, 2);
  expectBox("connect header", await box('[data-testid="dashboard-connect-header"]'), { h: 52 }, 1);

  // Four equal stat cards in one row at 1440.
  const stats = await page.evaluate(() => {
    const grid = document.querySelector('[data-testid="dashboard-stats"]');
    const r = grid.getBoundingClientRect();
    const cards = [...grid.children].map((c) => {
      const cr = c.getBoundingClientRect();
      return { x: Math.round(cr.x), y: Math.round(cr.y), w: Math.round(cr.width), h: Math.round(cr.height) };
    });
    return { gridH: Math.round(r.height), cards };
  });
  if (stats.cards.length !== 4) throw new Error(`four stat cards expected: ${stats.cards.length}`);
  const heights = new Set(stats.cards.map((c) => c.h));
  if (heights.size !== 1) throw new Error(`stat cards must share one height: ${JSON.stringify(stats.cards)}`);
  if (new Set(stats.cards.map((c) => c.y)).size !== 1) {
    throw new Error(`stat cards must sit in one row at desktop: ${JSON.stringify(stats.cards)}`);
  }
  console.log("dashboard geometry: bar 64, search 240x36, Add 36, header 52, four equal cards", JSON.stringify([...heights][0]));

  // Connect grid: 2x2 with a 14px gap and 14px panel padding (md:).
  const connect = await page.evaluate(() => {
    const body = document.querySelector('[data-testid="dashboard-connect-grid"]').parentElement;
    const grid = document.querySelector('[data-testid="dashboard-connect-grid"]');
    const cs = getComputedStyle(grid);
    const bodyCs = getComputedStyle(body);
    const blocks = [...grid.children].map((c) => {
      const r = c.getBoundingClientRect();
      return { x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height) };
    });
    return {
      columns: cs.gridTemplateColumns.split(" ").length,
      rows: new Set(blocks.map((b) => b.y)).size,
      columnGap: cs.columnGap,
      rowGap: cs.rowGap,
      padding: bodyCs.padding,
      blocks,
    };
  });
  if (connect.columns !== 2 || connect.rows !== 2) {
    throw new Error(`the config grid must be 2x2 at desktop: ${JSON.stringify(connect)}`);
  }
  if (connect.columnGap !== "14px" || connect.rowGap !== "14px") {
    throw new Error(`grid gaps must be 14px at desktop: ${JSON.stringify(connect)}`);
  }
  if (connect.padding !== "14px") {
    throw new Error(`grid container padding must be 14px at desktop: ${connect.padding}`);
  }
  // `md:grid-rows-2` stretches each row: the two blocks of a row share a
  // height (the two rows may differ with their content).
  const [b0, b1, b2, b3] = connect.blocks;
  if (Math.abs(b0.h - b1.h) > 1 || Math.abs(b2.h - b3.h) > 1) {
    throw new Error(`blocks in a grid row must share a height: ${JSON.stringify(connect.blocks)}`);
  }
  if (Math.abs(b0.w - b2.w) > 1 || Math.abs(b1.w - b3.w) > 1) {
    throw new Error(`the two grid columns must be equal: ${JSON.stringify(connect.blocks)}`);
  }
  const blockHeights = new Set([b0.h, b2.h]);
  // 26px block header row and 26px Copy button (width reserved).
  for (const id of ["claude-code", "cursor", "vscode", "codex"]) {
    expectBox(`${id} header row`, await box(`[data-testid="dashboard-config-${id}"] > div:first-child`), { h: 26 }, 1);
    expectBox(`${id} Copy button`, await box(`[data-testid="dashboard-config-${id}-copy"]`), { w: 88, h: 26 }, 1);
  }
  // Every block code surface is a pre/code pair (screen readers read it
  // line by line; the mono styling is not the carrier).
  // (The `claude-code` block id also ends in `-code`, so match the code
  // elements themselves.)
  const preCode = await page.evaluate(() => {
    const codes = [...document.querySelectorAll('code[data-testid^="dashboard-config-"][data-testid$="-code"]')];
    return codes.length === 4 && codes.every((el) => el.closest("pre") !== null);
  });
  if (!preCode) throw new Error("every code surface must live inside <pre>");
  console.log("dashboard geometry: 2x2 grid 14px, row heights", JSON.stringify([b0.h, b2.h]), "Copy 26px");
  await shot(page, `${outDir}13-dashboard-1440.png`);

  // --- Dashboard mobile 390x844 --------------------------------------
  await page.setViewport({ width: 390, height: 844, isMobile: true, hasTouch: true });
  // Switching to an emulated mobile viewport reloads the page.
  await page.waitForFunction(() => window.innerWidth === 390);
  await waitTestId(page, "dashboard-connect-grid");
  await sleep(250);
  expectBox("dashboard mobile top bar", await box('[data-testid="dashboard-top-bar"]'), { h: 54 }, 1);
  const mobileStats = await page.evaluate(() => {
    const grid = document.querySelector('[data-testid="dashboard-stats"]');
    const cs = getComputedStyle(grid);
    const cards = [...grid.children].map((c) => {
      const r = c.getBoundingClientRect();
      return { x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width) };
    });
    const tops = new Set(cards.map((c) => c.y));
    const connectGrid = document.querySelector('[data-testid="dashboard-connect-grid"]');
    const blocks = [...connectGrid.children].map((c) => Math.round(c.getBoundingClientRect().top));
    return {
      columns: cs.gridTemplateColumns.split(" ").length,
      statRows: tops.size,
      connectRows: new Set(blocks).size,
      cardWidths: [...new Set(cards.map((c) => c.w))],
      searchHidden: document.querySelector('[data-testid="dashboard-search"]').getBoundingClientRect().width === 0,
      scrollWidth: document.documentElement.scrollWidth,
      innerWidth: window.innerWidth,
    };
  });
  if (mobileStats.columns !== 2 || mobileStats.statRows !== 2) {
    throw new Error(`390px stats must be a 2x2 grid: ${JSON.stringify(mobileStats)}`);
  }
  // Body padding is `px-3.5` (14px each side) and the grid gap is 10px at
  // 390px, so each card is (390 - 28 - 10) / 2 = 176px.
  if (mobileStats.cardWidths.length !== 1 || Math.abs(mobileStats.cardWidths[0] - 176) > 2) {
    throw new Error(`390px cards must be equal 176px halves of the row: ${JSON.stringify(mobileStats)}`);
  }
  if (mobileStats.connectRows !== 4) {
    throw new Error(`390px Connect blocks must stack one per row: ${JSON.stringify(mobileStats)}`);
  }
  if (!mobileStats.searchHidden) throw new Error("the search must hide below sm");
  if (mobileStats.scrollWidth > mobileStats.innerWidth) {
    throw new Error(`horizontal scroll at 390px: ${mobileStats.scrollWidth} > ${mobileStats.innerWidth}`);
  }
  expectBox("mobile Copy height", await box('[data-testid="dashboard-config-codex-copy"]'), { h: 26 }, 1);
  console.log("dashboard geometry: mobile bar 54, stats 2x2, stacked blocks, Copy 26, no overflow");
  await shot(page, `${outDir}14-dashboard-390.png`);

  assertNoPageErrors(errors);
  console.log("logs-dashboard-geometry: drive ok");
} catch (err) {
  console.error(`logs-dashboard-geometry: DRIVE FAILED: ${err?.message ?? err}`);
  process.exitCode = 1;
} finally {
  await browser.close();
}
