#!/usr/bin/env bun
// Drive: Logs page (see .verify/features/logs.md).
//  0. LOGS_EMPTY=1 (runs on the fresh install, before any server seeds
//     lifecycle rows): the empty state renders with the three filter
//     inputs usable, `0 of 0`, no table head
//  1. populated: the 5-column table shows gateway rows (mask, source
//     cells, level badge words) and the seeded lifecycle rows
//  2. the Level menu: four level options whose counts sum to the day
//     total; Apply narrows to one level; clear restores
//  3. a combination that matches nothing renders the no-match state
//     with Clear filters; Clear filters restores the table
//  4. client-side search narrows within the filters and the count reads
//     `<shown> of <filtered>`
//  5. the §23 envelope the page consumes: invalid params rejected, no
//     token material in the response
//  6. 390x844: two-line rows (65px), mask on line one, no horizontal
//     scroll
// The populated phase seeds its own gateway traffic: it creates a key
// granted to the seeded Echo server, drives initialize (debug),
// tools/list (debug), a tools/call (info) and an unknown-slug 403
// (warn), so the level/source/key facets all have real rows.
// Evidence: .verify/evidence/logs/*.png
//
// Env: BASE, VERIFY_CHROME, VERIFY_PUPPETEER, LOGS_EMPTY=1 for step 0.
import { mkdirSync } from "node:fs";
import {
  launch, newPage, login, shot, assertNoPageErrors, clickTestId,
  textOf, waitTestId,
} from "../lib/browser.mjs";

const base = process.env.BASE;
const emptyOnly = process.env.LOGS_EMPTY === "1";
const outDir = new URL("../evidence/logs/", import.meta.url).pathname;
mkdirSync(outDir, { recursive: true });

const browser = await launch();
const { page, errors } = await newPage(browser);

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function waitFor(check, label, timeout = 15000, arg = undefined) {
  const started = Date.now();
  while (Date.now() - started < timeout) {
    if (await page.evaluate(check, arg)) return;
    await sleep(100);
  }
  throw new Error(`timed out waiting for ${label}`);
}

async function openLogs() {
  await page.waitForFunction(() => location.pathname === "/workspace/logs");
  await page.waitForSelector(
    '[data-testid="logs-table"], [data-testid="logs-empty"], [data-testid="logs-no-match"], [data-testid="logs-load-error"]',
    { timeout: 15000 },
  );
}

const envelope = () =>
  page.evaluate(async () =>
    (await (await fetch("/api/events?limit=100", { credentials: "same-origin" })).json()));

const count = () => textOf(page, "logs-count");

try {
  await login(page, base, "verify-admin@example.invalid", "verify-password-1234");
  await page.setViewport({ width: 1440, height: 900 });
  await page.waitForFunction(() => window.innerWidth === 1440);
  await clickTestId(page, "layout-nav-logs");
  await openLogs();

  // --- 0. empty state on the fresh install ---------------------------
  const settledId = await page.evaluate(() =>
    document.querySelector('[data-testid="logs-empty"], [data-testid="logs-table"], [data-testid="logs-no-match"]')
      ?.getAttribute("data-testid") ?? null);
  if (emptyOnly) {
    if (settledId !== "logs-empty") {
      throw new Error(`the fresh install must render the empty state, got ${settledId}`);
    }
    const emptyCopy = await textOf(page, "logs-empty");
    for (const piece of [
      "No events yet",
      "Time, level, server, account, message and virtual key",
      "Logs are kept for 30 days, then dropped.",
    ]) {
      if (!emptyCopy.includes(piece)) {
        throw new Error(`empty copy missing ${JSON.stringify(piece)}: ${emptyCopy}`);
      }
    }
    if (await page.evaluate(() => document.querySelector("th") !== null)) {
      throw new Error("empty DB must render no table head");
    }
    if ((await count()) !== "0 of 0") throw new Error(`empty count must read "0 of 0": ${await count()}`);
    const emptyInputs = await page.evaluate(() =>
      ["level", "source", "account", "key"].map((axis) => ({
        axis,
        present: document.querySelector(`[data-testid="logs-filter-${axis}-trigger"]`) !== null,
        label: document.querySelector(`[data-testid="logs-filter-${axis}-trigger"]`)?.textContent?.trim() ?? "",
      })));
    if (emptyInputs.some((i) => !i.present) || emptyInputs.map((i) => i.label).join(",") !== "Level,Server,Account,Virtual key") {
      throw new Error(`the empty state keeps four filter inputs reading Level/Server/Account/Virtual key: ${JSON.stringify(emptyInputs)}`);
    }
    await shot(page, `${outDir}00-empty-1440.png`);
    assertNoPageErrors(errors);
    console.log("logs: empty drive ok");
    await browser.close();
    process.exit(0);
  }
  if (settledId === "logs-empty") {
    throw new Error("the populated run needs events: the empty state is the LOGS_EMPTY=1 proof");
  }

  // --- 1. seed gateway rows through the real endpoint -----------------
  // The smoke already seeded + connected Echo (lifecycle info rows) and
  // earlier drives wrote gateway traffic. Create a key granted to Echo
  // and drive the four request shapes through /mcp with it.
  const seeded = await page.evaluate(async () => {
    const servers = await (await fetch("/api/mcp-servers", { credentials: "same-origin" })).json();
    const echo = servers.find((s) => s.slug === "echo");
    if (!echo) throw new Error("the smoke must have seeded the echo server before the logs drive");
    const res = await fetch("/api/virtual-keys", {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        name: `logs-drive-${Date.now()}`,
        expiry_preset: "90d",
        grants: [{ target_kind: "server", target_id: echo.id, mode: "all" }],
      }),
    });
    if (!res.ok) throw new Error(`create logs key: ${res.status} ${await res.text()}`);
    const created = await res.json();
    return { echoId: echo.id, token: created.token, displayId: created.display_id };
  });
  const mcp = (body, session) =>
    page.evaluate(async ({ body, session, token }) => {
      const r = await fetch("/mcp", {
        method: "POST",
        headers: {
          "content-type": "application/json",
          accept: "application/json, text/event-stream",
          authorization: `Bearer ${token}`,
          ...(session ? { "mcp-session-id": session } : {}),
        },
        body: JSON.stringify(body),
      });
      return { status: r.status, sid: r.headers.get("mcp-session-id") };
    }, { body, session, token: seeded.token });

  const INIT = {
    jsonrpc: "2.0", id: 1, method: "initialize",
    params: { protocolVersion: "2025-03-26", capabilities: {}, clientInfo: { name: "logs-drive", version: "0" } },
  };
  const init = await mcp(INIT);
  if (init.status !== 200 || !init.sid) throw new Error(`initialize failed: ${init.status}`);
  await mcp({ jsonrpc: "2.0", method: "notifications/initialized" }, init.sid);
  const listed = await mcp({ jsonrpc: "2.0", id: 2, method: "tools/list", params: {} }, init.sid);
  if (listed.status !== 200) throw new Error(`tools/list failed: ${listed.status}`);
  const called = await mcp({
    jsonrpc: "2.0", id: 3, method: "tools/call",
    params: { name: "__echo__echo", arguments: { text: "hi" } },
  }, init.sid);
  if (called.status !== 200) throw new Error(`tools/call failed: ${called.status}`);
  // warn: an unknown slug is a post-auth 403.
  errors.expectError("/mcp/no-such-slug", 403);
  const rejected = await page.evaluate(async (token) => {
    const r = await fetch("/mcp/no-such-slug", {
      method: "POST",
      headers: {
        "content-type": "application/json",
        accept: "application/json, text/event-stream",
        authorization: `Bearer ${token}`,
      },
      body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2025-03-26", capabilities: {}, clientInfo: { name: "x", version: "0" } } }),
    });
    return r.status;
  }, seeded.token);
  if (rejected !== 403) throw new Error(`unknown slug must be 403, got ${rejected}`);

  // Fresh fetch of the page so the table shows the seeded rows now.
  await page.goto(`${base}/workspace/logs`, { waitUntil: "networkidle0" });
  await openLogs();
  await waitTestId(page, "logs-table");
  await waitFor(
    () => [...document.querySelectorAll('[data-testid="logs-table"] [data-testid="log-row"]')]
      .some((r) => /completed/.test(r.querySelector('[data-testid="log-row-message"]')?.textContent ?? "")),
    "the tools/call gateway row",
  );

  // The desktop key cell carries the full mask from `lg` up and the tail
  // below it; only one span has a box, so pick the rendered one instead
  // of joining both with textContent.
  const rows = await page.evaluate(() =>
    [...document.querySelectorAll('[data-testid="logs-table"] [data-testid="log-row"]')].map((r) => {
      const cell = r.querySelector('[data-testid="log-row-key"]');
      const spans = cell === null
        ? []
        : [...cell.querySelectorAll("span")].filter((s) => s.getBoundingClientRect().width > 0);
      return {
        level: r.querySelector('[data-testid="log-row-level"]')?.textContent?.trim() ?? "",
        server: r.querySelector('[data-testid="log-row-server"] span')?.textContent?.trim() ?? "",
        key: (spans[0] ?? cell)?.textContent?.trim() ?? "",
        message: r.querySelector('[data-testid="log-row-message"]')?.textContent?.trim() ?? "",
        aria: r.getAttribute("aria-label") ?? "",
      };
    }));
  for (const want of [
    { level: "INFO", message: /tools\/call .*completed/, file: "info" },
    { level: "DEBUG", message: /^tools\/list|^initialize/, file: "debug" },
    { level: "WARN", message: /request rejected: forbidden/, file: "warn" },
  ]) {
    if (!rows.some((r) => r.level === want.level && want.message.test(r.message))) {
      throw new Error(`missing a ${want.level} row (${want.message}): ${JSON.stringify(rows.slice(0, 12))}`);
    }
  }
  if (!rows.some((r) => r.aria.includes("key ending"))) {
    throw new Error("a gateway row must carry the masked key in its accessible name");
  }
  // Lifecycle rows carry an em dash for the key; gateway rows the mask.
  const masked = rows.filter((r) => r.key !== "—");
  if (masked.length === 0) throw new Error("expected at least one gateway row with a masked key");
  for (const row of masked) {
    if (!/^fmk_•{12}[0-9a-f]{4}$/.test(row.key)) {
      throw new Error(`key cell must be the 12-bullet mask: ${JSON.stringify(row)}`);
    }
  }
  if (await page.evaluate((t) => document.body.textContent.includes(t), seeded.token)) {
    throw new Error("the token must never appear in the DOM");
  }
  const env = await envelope();
  if (env.total < 5) throw new Error(`expected at least 5 events today, got ${env.total}`);
  if ((await count()) !== `${env.total} of ${env.total}`) {
    throw new Error(`count must read "${env.total} of ${env.total}": ${await count()}`);
  }
  console.log("logs: table rows", rows.length, "envelope total", env.total,
    "levels", JSON.stringify(env.facets.level));
  await shot(page, `${outDir}01-populated-1440.png`);

  // --- 2. Level menu counts + Apply -----------------------------------
  await clickTestId(page, "logs-filter-level-trigger");
  await waitTestId(page, "logs-filter-level-panel");
  const levelMenu = await page.evaluate(() => ({
    total: document.querySelector('[data-testid="logs-filter-level-total"]')?.textContent ?? "",
    options: [...document.querySelectorAll('[data-testid^="logs-filter-option-level-"]')].map((e) => ({
      value: e.getAttribute("data-testid").replace("logs-filter-option-level-", ""),
      aria: e.getAttribute("aria-label") ?? "",
    })),
  }));
  const fourCounts = levelMenu.options
    .filter((o) => o.value !== "all")
    .map((o) => {
      const m = /^(.+), (\d+) events?(?:, selected)?$/.exec(o.aria);
      if (m === null) throw new Error(`level option aria label off-spec: ${o.aria}`);
      return { level: m[1], count: Number(m[2]) };
    });
  if (fourCounts.length !== 4 || !levelMenu.total.endsWith("events")) {
    throw new Error(`Level menu must list four level options and the day total: ${JSON.stringify(levelMenu)}`);
  }
  const sum = fourCounts.reduce((acc, o) => acc + o.count, 0);
  if (sum !== env.total) {
    throw new Error(`level counts must sum to the day total: ${sum} != ${env.total} (${JSON.stringify(fourCounts)})`);
  }
  console.log("logs: level menu counts", JSON.stringify(fourCounts), "sum", sum);
  await shot(page, `${outDir}02-level-menu.png`);
  await clickTestId(page, "logs-filter-option-level-info");
  await clickTestId(page, "logs-filter-level-apply");
  await waitFor(() => {
    if (document.querySelector('[data-testid="logs-no-match"], [data-testid="logs-empty"]')) return true;
    const badges = [...document.querySelectorAll('[data-testid="log-row-level"]')];
    return badges.length > 0 && badges.every((b) => b.textContent?.trim() === "INFO");
  }, "only INFO rows after Apply");
  const infoCount = await page.evaluate(() =>
    document.querySelectorAll('[data-testid="logs-table"] [data-testid="log-row"]').length);
  if (infoCount !== env.facets.level.info) {
    throw new Error(`info rows on screen (${infoCount}) must equal the facet count (${env.facets.level.info})`);
  }
  if ((await count()) !== `${env.facets.level.info} of ${env.total}`) {
    throw new Error(`count after Level=Info must read "${env.facets.level.info} of ${env.total}": ${await count()}`);
  }
  console.log("logs: Level=Info ->", infoCount, "rows, count", await count());
  await clickTestId(page, "logs-filter-level-clear");
  await waitFor((n) =>
    document.querySelector('[data-testid="logs-table"]') !== null &&
    document.querySelector('[data-testid="logs-count"]')?.textContent?.trim() === `${n} of ${n}`,
    "count restored after clearing Level", 15000, env.total);
  console.log("logs: clear restored the count to", await count());
  await shot(page, `${outDir}03-filtered-clear.png`);

  // --- 3. no-match state ----------------------------------------------
  // Server = Echo plus a level Echo never emits: no row can match.
  const echoBucket = await page.evaluate(async (echoId) =>
    (await (await fetch(`/api/events?source=server:${echoId}&limit=100`, { credentials: "same-origin" })).json()),
    seeded.echoId);
  const deadLevel = ["error", "warn", "info", "debug"].find((l) => echoBucket.facets.level[l] === 0);
  if (deadLevel === undefined) throw new Error("Echo rows cover every level; pick another no-match pair");
  const LEVEL_WORD = { error: "Error", warn: "Warn", info: "Info", debug: "Debug" };

  await clickTestId(page, "logs-filter-source-trigger");
  await waitTestId(page, "logs-filter-source-panel");
  await clickTestId(page, `logs-filter-option-source-server:${seeded.echoId}`);
  await clickTestId(page, "logs-filter-source-apply");
  await waitFor(() => {
    // The desktop server cell stacks the name over the slug; the first
    // span is the name the filter matches.
    const rowsEl = [...document.querySelectorAll('[data-testid="logs-table"] [data-testid="log-row"]')];
    return rowsEl.length > 0 && rowsEl.every((r) =>
      r.querySelector('[data-testid="log-row-server"] span')?.textContent?.trim() === "Echo");
  }, "Echo-only rows");
  await clickTestId(page, "logs-filter-level-trigger");
  await waitTestId(page, "logs-filter-level-panel");
  await clickTestId(page, `logs-filter-option-level-${deadLevel}`);
  await clickTestId(page, "logs-filter-level-apply");
  await waitTestId(page, "logs-no-match");
  if (await page.evaluate(() => document.querySelector('[data-testid="logs-table-head"]') !== null)) {
    throw new Error("the no-match state must not show a table head");
  }
  const noMatchText = await textOf(page, "logs-no-match-description");
  if (!noMatchText.includes("Echo") || !noMatchText.includes(LEVEL_WORD[deadLevel]) ||
      !noMatchText.includes(`${env.total} events today`)) {
    throw new Error(`no-match body must repeat both filters and the total: ${noMatchText}`);
  }
  await shot(page, `${outDir}04-no-match.png`);
  await clickTestId(page, "logs-no-match-clear");
  await waitFor((n) =>
    document.querySelector('[data-testid="logs-table"]') !== null &&
    document.querySelector('[data-testid="logs-count"]')?.textContent?.trim() === `${n} of ${n}`,
    "table restored after Clear filters", 15000, env.total);
  console.log("logs: no-match state + Clear filters restored the table");

  // --- 4. client-side search within filters ---------------------------
  await clickTestId(page, "logs-filter-level-trigger");
  await waitTestId(page, "logs-filter-level-panel");
  await clickTestId(page, "logs-filter-option-level-info");
  await clickTestId(page, "logs-filter-level-apply");
  await waitFor(() => {
    const badges = [...document.querySelectorAll('[data-testid="log-row-level"]')];
    return badges.length > 0 && badges.every((b) => b.textContent?.trim() === "INFO");
  }, "info rows for search");
  await page.type('[data-testid="logs-search"]', "tools/call");
  await waitFor((filtered) => {
    const [shown] = (document.querySelector('[data-testid="logs-count"]')?.textContent?.trim() ?? "").split(" of ");
    return Number(shown) > 0 && Number(shown) < filtered;
  }, "search narrowed the shown count", 15000, env.facets.level.info);
  const searchCount = await count();
  if (searchCount !== `${await page.evaluate(() =>
    document.querySelectorAll('[data-testid="logs-table"] [data-testid="log-row"]').length)} of ${env.facets.level.info}`) {
    throw new Error(`search count must read "<shown> of <filtered>": ${searchCount}`);
  }
  console.log("logs: search within Level=Info ->", searchCount);
  await page.evaluate(() => {
    const input = document.querySelector('[data-testid="logs-search"]');
    const proto = HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(proto, "value").set.call(input, "");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await sleep(200);
  await clickTestId(page, "logs-filter-level-clear");

  // --- 5. the §23 envelope the page consumes --------------------------
  errors.expectError("level=ALL", 400);
  errors.expectError("day=not-a-day", 400);
  errors.expectError("source=wat", 400);
  errors.expectError("limit=0", 400);
  const probe = await page.evaluate(async () => {
    const grab = async (path) => {
      const res = await fetch(path, { credentials: "same-origin" });
      return { status: res.status, code: (await res.json().catch(() => ({})))?.error?.code ?? null };
    };
    return {
      badLevel: await grab("/api/events?level=ALL"),
      badDay: await grab("/api/events?day=not-a-day"),
      badSource: await grab("/api/events?source=wat"),
      badLimit: await grab("/api/events?limit=0"),
    };
  });
  const wantCodes = [
    [probe.badLevel, "invalid_level"], [probe.badDay, "invalid_day"],
    [probe.badSource, "invalid_source"], [probe.badLimit, "invalid_limit"],
  ];
  for (const [got, code] of wantCodes) {
    if (got.status !== 400 || got.code !== code) {
      throw new Error(`§23 rejection ${code}: got ${JSON.stringify(got)}`);
    }
  }
  const envText = await page.evaluate(async () =>
    (await (await fetch("/api/events?limit=1000", { credentials: "same-origin" })).text()));
  if (envText.includes(seeded.token)) {
    throw new Error("the envelope must never carry the token");
  }
  console.log("logs: §23 rejections", JSON.stringify(probe));

  // --- 6. 390x844 ------------------------------------------------------
  console.log("stage: mobile viewport");
  await page.setViewport({ width: 390, height: 844, isMobile: true, hasTouch: true });
  // Switching to an emulated mobile viewport reloads the page; wait for
  // the app and its first envelope before measuring.
  await page.waitForFunction(() => window.innerWidth === 390);
  await waitTestId(page, "logs-page");
  await waitFor(() => document.querySelectorAll('[data-testid="logs-cards"] [data-testid="log-row"]').length > 0,
    "mobile rows after the viewport reload");
  await sleep(250);
  const tableVisible = await page.evaluate(() =>
    [...document.querySelectorAll('[data-testid="logs-table"]')].some(
      (el) => el.getBoundingClientRect().width > 0 && getComputedStyle(el.parentElement).display !== "none"));
  if (tableVisible) throw new Error("the desktop table must not render at 390px");
  // The first `log-row` in DOM order belongs to the hidden desktop table,
  // so wait on the mobile card's row.
  await page.waitForSelector('[data-testid="logs-cards"] [data-testid="log-row"]', { visible: true, timeout: 15000 });
  const mobile = await page.evaluate(() => {
    const rowsEl = [...document.querySelectorAll('[data-testid="logs-cards"] [data-testid="log-row"]')];
    const row = rowsEl[0];
    const r = row.getBoundingClientRect();
    return {
      rows: rowsEl.length,
      h: Math.round(r.height),
      key: row.querySelector('[data-testid="log-row-key"]')?.textContent?.trim() ?? "",
      levelBadgeH: Math.round(row.querySelector('[data-testid="log-row-level"]').getBoundingClientRect().height),
      barH: Math.round(document.querySelector('[data-testid="logs-top-bar"]').getBoundingClientRect().height),
      scrollWidth: document.documentElement.scrollWidth,
      innerWidth: window.innerWidth,
    };
  });
  if (mobile.h !== 65) throw new Error(`mobile rows must be 65px: ${JSON.stringify(mobile)}`);
  if (mobile.barH !== 54) throw new Error(`mobile top bar must be 54px: ${mobile.barH}`);
  if (mobile.levelBadgeH !== 20) throw new Error(`mobile level badge must be 20px: ${mobile.levelBadgeH}`);
  if (mobile.scrollWidth > mobile.innerWidth) {
    throw new Error(`horizontal scroll at 390px: ${mobile.scrollWidth} > ${mobile.innerWidth}`);
  }
  for (const row of await page.evaluate(() =>
    [...document.querySelectorAll('[data-testid="logs-cards"] [data-testid="log-row"]')].map((el) => ({
      key: el.querySelector('[data-testid="log-row-key"]')?.textContent?.trim() ?? "",
      h: Math.round(el.getBoundingClientRect().height),
    })))) {
    if (row.h !== 65) throw new Error(`every mobile row must be 65px: ${JSON.stringify(row)}`);
    if (row.key !== "—" && !/^fmk_•{12}[0-9a-f]{4}$/.test(row.key)) {
      throw new Error(`mobile mask must stay the 12-bullet mask: ${JSON.stringify(row)}`);
    }
  }
  console.log("logs: 390px rows 65px, bar 54, badges 20, no overflow");
  await shot(page, `${outDir}05-390.png`);

  assertNoPageErrors(errors);
  console.log("logs: drive ok");
} catch (err) {
  console.error(`logs: DRIVE FAILED: ${err?.message ?? err}`);
  process.exitCode = 1;
} finally {
  if (!emptyOnly) await browser.close();
}
