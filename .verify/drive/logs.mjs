#!/usr/bin/env bun
// Drive: Logs page (see .verify/features/logs.md).
//  1. open from the side nav; the page renders the events table (or the
//     empty state) from GET /api/events
//  2. the server filter narrows the rows to one server, and "All servers"
//     restores the list
//  3. the level filter narrows to warn/error rows
//  4. the request the page sends never includes a bogus level sentinel
// Evidence: .verify/evidence/logs/*.png
//
// Env: BASE, VERIFY_CHROME, VERIFY_PUPPETEER.
import { mkdirSync } from "node:fs";
import {
  launch, newPage, login, shot, assertNoPageErrors, clickTestId,
  textOf, waitTestId, selectOption,
} from "../lib/browser.mjs";

const base = process.env.BASE;
const outDir = new URL("../evidence/logs/", import.meta.url).pathname;
mkdirSync(outDir, { recursive: true });

const browser = await launch();
const { page, errors } = await newPage(browser);
try {
  await login(page, base, "verify-admin@example.invalid", "verify-password-1234");

  // --- 1. open Logs from the side nav --------------------------------
  await clickTestId(page, "layout-nav-logs");
  await page.waitForFunction(() => location.pathname === "/workspace/logs");
  // The route chunk is lazy-loaded: wait for one of the settled states
  // (the Suspense fallback carries no logs-* testid, so waiting for
  // logs-loading to be absent is satisfied immediately).
  const settled = await page.waitForSelector(
    '[data-testid="logs-table"], [data-testid="logs-empty"], [data-testid="logs-load-error"]',
    { timeout: 15000 },
  );
  const settledId = await settled.evaluate((el) => el.getAttribute("data-testid"));
  if (settledId === "logs-load-error") {
    throw new Error(`Logs page load failed: ${await textOf(page, "logs-load-error")}`);
  }
  const hasTable = settledId === "logs-table";
  const empty = hasTable ? null : await textOf(page, "logs-empty");
  console.log("logs: page rendered", hasTable ? "table" : `empty (${empty})`);
  await shot(page, `${outDir}01-logs-desktop.png`);

  // The supervisor records one "connected" event per successful server
  // connect, so the seeded echo server gives the page rows to filter.
  if (!hasTable) throw new Error("expected the seeded echo server to have logged a connected event");
  const rowCount = async () =>
    page.$$eval('[data-testid="logs-table"] tbody tr', (els) => els.length);
  const rows = await page.$$eval('[data-testid="logs-table"] tbody tr', (els) =>
    els.map((r) => ({
      level: r.querySelector('[data-testid="log-row-level"]')?.textContent?.trim() ?? "",
      server: r.querySelector('[data-testid="log-row-server"]')?.textContent?.trim() ?? "",
      message: r.textContent ?? "",
    })),
  );
  console.log("logs: rows", JSON.stringify(rows.map((r) => ({ level: r.level, server: r.server }))));
  if (!rows.some((r) => r.server === "Echo")) {
    throw new Error(`expected an Echo row, got servers ${JSON.stringify(rows.map((r) => r.server))}`);
  }

  // --- 2. server filter ----------------------------------------------
  await selectOption(page, "logs-filter-server", "Echo");
  await page.waitForFunction(
    (n) => document.querySelectorAll('[data-testid="logs-table"] tbody tr').length > 0 &&
      document.querySelectorAll('[data-testid="logs-table"] tbody tr').length < n,
    { timeout: 10000 },
    rows.length,
  );
  const filtered = await page.$$eval('[data-testid="logs-table"] tbody tr', (els) =>
    els.map((r) => r.querySelector('[data-testid="log-row-server"]')?.textContent?.trim() ?? ""),
  );
  if (filtered.some((s) => s !== "Echo")) {
    throw new Error(`server filter left other servers: ${JSON.stringify(filtered)}`);
  }
  console.log("logs: server filter -> Echo only", filtered.length, "rows");
  await shot(page, `${outDir}02-logs-filtered-server.png`);

  await selectOption(page, "logs-filter-server", "All servers");
  await page.waitForFunction(
    (n) => document.querySelectorAll('[data-testid="logs-table"] tbody tr').length === n,
    { timeout: 10000 },
    rows.length,
  );
  if ((await rowCount()) !== rows.length) throw new Error("All servers did not restore the list");

  // --- 3. level filter -----------------------------------------------
  // The happy-path fixture may log no warn rows at all; the filter must
  // then show the empty state, never stale unfiltered rows.
  await selectOption(page, "logs-filter-level", "warn");
  await page.waitForFunction(
    () => {
      if (document.querySelector('[data-testid="logs-empty"]')) return true;
      const levels = [...document.querySelectorAll('[data-testid="log-row-level"]')]
        .map((e) => e.textContent?.trim());
      return levels.length > 0 && levels.every((l) => l === "warn");
    },
    { timeout: 10000 },
  );
  const warnEmpty = (await page.$('[data-testid="logs-empty"]')) !== null;
  const warnCount = warnEmpty ? 0 : await rowCount();
  console.log("logs: level filter -> warn only", warnCount, "rows", warnEmpty ? "(empty state)" : "");
  await shot(page, `${outDir}03-logs-filtered-level.png`);

  // --- 4. the list endpoint shape the page uses ----------------------
  errors.expectError("level=ALL", 400); // the deliberate sentinel probe
  const probe = await page.evaluate(async () => {
    const all = await (await fetch("/api/events?limit=100", { credentials: "same-origin" })).json();
    const bad = await fetch("/api/events?limit=100&level=ALL", { credentials: "same-origin" });
    const warn = await (await fetch("/api/events?limit=100&level=warn", { credentials: "same-origin" })).json();
    return {
      allLevels: [...new Set(all.map((e) => e.level))],
      badStatus: bad.status,
      badCode: (await bad.json().catch(() => ({})))?.error?.code ?? null,
      warnLevels: [...new Set(warn.map((e) => e.level))],
    };
  });
  console.log("logs: /api/events shape", JSON.stringify(probe));
  if (probe.badStatus !== 400 || probe.badCode !== "invalid_level") {
    throw new Error(`level=ALL sentinel must be rejected as invalid_level, got ${JSON.stringify(probe)}`);
  }
  if (probe.warnLevels.some((l) => l !== "warn")) {
    throw new Error(`level=warn returned other levels: ${JSON.stringify(probe.warnLevels)}`);
  }
  if (!probe.allLevels.includes("info")) {
    throw new Error(`expected at least one info event (connected), got ${JSON.stringify(probe.allLevels)}`);
  }

  assertNoPageErrors(errors);
  console.log("logs: drive ok");
} catch (err) {
  console.error(`logs: DRIVE FAILED: ${err?.message ?? err}`);
  process.exitCode = 1;
} finally {
  await browser.close();
}
