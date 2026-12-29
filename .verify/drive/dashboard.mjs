#!/usr/bin/env bun
// Drive: Dashboard page (see .verify/features/dashboard.md).
//  1. empty install: four stat cards read 0 / the empty meta lines, no
//     legacy empty CTA, and `p95 — · 0.00% errors`
//  2. Connect panel: endpoint from the page origin (`public_base_url` is
//     unset in the harness), `HTTP · bearer auth`, four blocks in spec
//     order (Claude Code, Cursor, VS Code, Codex) with the placeholder
//     token only
//  3. every Copy writes the exact displayed string to the real clipboard
//     (CDP grant) and flips the label + live region; the label returns
//     after 1.5s
//  4. no Base URL override input exists anywhere on the page
//  5. 390x844: the stats grid is 2x2, the Connect blocks stack one per
//     row, the search is hidden and the top bar is 54px
// Runs FIRST on the fresh install (right after auth), before any drive
// seeds a server, key or event, because the zero values are the point.
// Evidence: .verify/evidence/dashboard/*.png
//
// Env: BASE, VERIFY_CHROME, VERIFY_PUPPETEER.
import { mkdirSync } from "node:fs";
import {
  launch, newPage, login, shot, assertNoPageErrors, clickTestId, waitTestId,
} from "../lib/browser.mjs";

const base = process.env.BASE;
const outDir = new URL("../evidence/dashboard/", import.meta.url).pathname;
mkdirSync(outDir, { recursive: true });

const browser = await launch();
const { page, errors } = await newPage(browser);
// Copy writes to the real clipboard; headless Chrome refuses that
// without an explicit grant (same as the Virtual Keys Created dialog).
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

try {
  await login(page, base, "verify-admin@example.invalid", "verify-password-1234");
  // Login lands on "/" — the Dashboard itself.
  await waitTestId(page, "dashboard-page");
  await waitFor(
    () => document.querySelector('[data-testid="dashboard-stat-servers-value"]')?.textContent?.trim() === "0",
    "stat cards settled on the empty install",
  );

  // --- 1. empty install stat cards -----------------------------------
  const cards = await page.evaluate(() =>
    [...document.querySelectorAll('[data-testid^="dashboard-stat-"]')]
      .filter((el) => el.hasAttribute("data-testid") && el.getAttribute("data-testid").startsWith("dashboard-stat-") && !el.getAttribute("data-testid").includes("-value") && !el.getAttribute("data-testid").includes("-meta"))
      .map((el) => ({
        id: el.getAttribute("data-testid"),
        label: el.querySelector("p")?.textContent ?? "",
        value: el.querySelector('[data-testid$="-value"]')?.textContent ?? "",
        meta: el.querySelector('[data-testid$="-meta"]')?.textContent ?? "",
      })));
  const wantCards = [
    { id: "dashboard-stat-servers", label: "Servers", value: "0", meta: "0 healthy · 0 degraded" },
    { id: "dashboard-stat-virtual-mcp", label: "Virtual MCP", value: "0", meta: "tools across 0 upstreams" },
    { id: "dashboard-stat-virtual-keys", label: "Virtual Keys", value: "0", meta: "0 expiring this week" },
    { id: "dashboard-stat-requests-today", label: "Requests today", value: "0", meta: "p95 — · 0.00% errors" },
  ];
  if (JSON.stringify(cards) !== JSON.stringify(wantCards)) {
    throw new Error(`empty install cards must read exactly:\n${JSON.stringify(cards)}`);
  }
  if (await page.evaluate(() => document.querySelector('[data-testid="dashboard-empty"], [data-testid="dashboard-empty-cta"]') !== null)) {
    throw new Error("the legacy empty state/CTA must not render");
  }
  // The zero values come from the real endpoint, not a client fallback.
  const summary = await page.evaluate(async () =>
    (await (await fetch("/api/dashboard/summary", { credentials: "same-origin" })).json()));
  if (JSON.stringify(summary) !== JSON.stringify({
    servers: { total: 0, healthy: 0, degraded: 0 },
    virtual_mcp: { total: 0, tools: 0, upstreams: 0 },
    virtual_keys: { total: 0, expiring_this_week: 0 },
    requests_today: { total: 0, p95_ms: null, errors: 0, error_rate: 0 },
  })) {
    throw new Error(`empty install summary must be the §24 zero object: ${JSON.stringify(summary)}`);
  }
  console.log("dashboard: empty install cards", JSON.stringify(cards.map((c) => c.meta)));
  await shot(page, `${outDir}01-empty-1440.png`);

  // --- 2. top bar + Connect panel -------------------------------------
  const title = await page.evaluate(() => document.querySelector("h1")?.textContent?.trim() ?? "");
  if (title !== "Dashboard") throw new Error(`page title: ${title}`);
  const addHref = await page.evaluate(() =>
    document.querySelector('[data-testid="dashboard-add-server"]')?.getAttribute("href") ?? null);
  // The SPA mounts under /workspace, so the router renders the absolute
  // href; the route is /servers.
  if (addHref !== "/workspace/servers") throw new Error(`Add server must link to /servers: ${addHref}`);
  await waitTestId(page, "dashboard-connect");
  await waitTestId(page, "dashboard-config-codex");
  const endpoint = await page.evaluate(() =>
    document.querySelector('[data-testid="dashboard-connect-endpoint"]')?.textContent?.trim() ?? "");
  const origin = new URL(base).host;
  if (endpoint !== `${origin}/mcp`) {
    throw new Error(`endpoint must be the page origin + /mcp (no public_base_url in the harness): ${endpoint}`);
  }
  const auth = await page.evaluate(() =>
    document.querySelector('[data-testid="dashboard-connect-auth"]')?.textContent?.trim() ?? "");
  if (auth !== "HTTP · bearer auth") throw new Error(`connect auth meta: ${auth}`);
  const blocks = await page.evaluate(() =>
    [...document.querySelectorAll('[data-testid="dashboard-connect-grid"] > [data-testid^="dashboard-config-"]')]
      .map((el) => ({
        id: el.getAttribute("data-testid"),
        language: el.getAttribute("data-language"),
        client: el.querySelector("h3")?.textContent ?? "",
        path: el.querySelector("h3 + span")?.textContent ?? "",
        code: el.querySelector("code")?.textContent ?? "",
      })));
  const wantBlocks = [
    { id: "dashboard-config-claude-code", language: "shell", client: "Claude Code", path: "shell" },
    { id: "dashboard-config-cursor", language: "json", client: "Cursor", path: "~/.cursor/mcp.json" },
    { id: "dashboard-config-vscode", language: "json", client: "VS Code", path: ".vscode/mcp.json" },
    { id: "dashboard-config-codex", language: "toml", client: "Codex", path: "~/.codex/config.toml" },
  ];
  if (blocks.length !== 4) throw new Error(`four config blocks expected, got ${blocks.length}`);
  for (let i = 0; i < 4; i += 1) {
    const got = blocks[i];
    const want = wantBlocks[i];
    if (got.id !== want.id || got.language !== want.language ||
        got.client !== want.client || got.path !== want.path) {
      throw new Error(`block ${i} must be ${JSON.stringify(want)}, got ${JSON.stringify(got)}`);
    }
    if (!got.code.includes("fmk_<your-virtual-key>")) {
      throw new Error(`block ${want.id} must carry the placeholder token: ${got.code}`);
    }
    if (!got.code.includes(`http://${origin}/mcp`)) {
      throw new Error(`block ${want.id} must embed the endpoint: ${got.code}`);
    }
  }
  // Codex comments are part of the copied text (spec) and the token
  // travels via env var only.
  if (!/FMCP_TOKEN/.test(blocks[3].code) || !/^# /m.test(blocks[3].code)) {
    throw new Error(`Codex block must keep the export comments + env var: ${blocks[3].code}`);
  }
  console.log("dashboard: Connect panel endpoint + four blocks in spec order");
  await shot(page, `${outDir}02-connect-1440.png`);

  // --- 3. Copy writes the exact displayed string ----------------------
  for (const block of blocks) {
    const code = await page.evaluate((id) =>
      document.querySelector(`[data-testid="${id}-code"]`)?.textContent ?? "", block.id);
    await clickTestId(page, `${block.id}-copy`);
    await waitFor((id) => document.querySelector(`[data-testid="${id}-copy"]`)?.textContent?.trim() === "Copied",
      `${block.client} copy label Copied`, 5000, block.id);
    const clipboard = await page.evaluate(() => navigator.clipboard.readText());
    if (clipboard !== code) {
      throw new Error(`${block.client} clipboard must equal the displayed code:\nclipboard: ${JSON.stringify(clipboard)}\ncode:      ${JSON.stringify(code)}`);
    }
    const live = await page.evaluate((id) =>
      document.querySelector(`[data-testid="${id}-status"]`)?.textContent?.trim() ?? "", block.id);
    if (live !== `${block.client} config copied`) {
      throw new Error(`${block.client} live region: ${live}`);
    }
  }
  console.log("dashboard: every Copy wrote its exact displayed string + live announcement");
  await shot(page, `${outDir}03-copied.png`);
  // The label returns to Copy after 1.5s (width stays reserved — the
  // geometry drive pins the 88px width).
  await sleep(1700);
  const relapsed = await page.evaluate(() =>
    document.querySelector('[data-testid="dashboard-config-claude-code-copy"]')?.textContent?.trim() ?? "");
  if (relapsed !== "Copy") throw new Error(`copy label must return to Copy after 1.5s: ${relapsed}`);

  // --- 4. no override input -------------------------------------------
  const overrideProbe = await page.evaluate(() => {
    const inputs = [...document.querySelectorAll("input")];
    const offending = inputs.filter((el) =>
      /override|base\s*url/i.test([
        el.id, el.getAttribute("data-testid"), el.getAttribute("aria-label"),
        el.getAttribute("placeholder"),
      ].filter(Boolean).join(" ")));
    return { offending: offending.length, total: inputs.length };
  });
  if (overrideProbe.offending !== 0) {
    throw new Error(`no Base URL override input may exist: ${JSON.stringify(overrideProbe)}`);
  }
  console.log("dashboard: no override input,", overrideProbe.total, "inputs on the page");

  // --- 5. 390x844 ------------------------------------------------------
  console.log("stage: mobile viewport");
  await page.setViewport({ width: 390, height: 844, isMobile: true, hasTouch: true });
  // Switching to an emulated mobile viewport reloads the page.
  await page.waitForFunction(() => window.innerWidth === 390);
  await waitTestId(page, "dashboard-page");
  await waitFor(
    () => document.querySelector('[data-testid="dashboard-stat-servers-value"]')?.textContent?.trim() === "0",
    "stat cards settled after the viewport reload",
  );
  await sleep(250);
  const mobile = await page.evaluate(() => {
    const stats = document.querySelector('[data-testid="dashboard-stats"]');
    const grid = document.querySelector('[data-testid="dashboard-connect-grid"]');
    const cs = getComputedStyle(stats);
    const cardTops = [...stats.children].map((c) => Math.round(c.getBoundingClientRect().top));
    const blockTops = [...grid.children].map((c) => Math.round(c.getBoundingClientRect().top));
    const bar = document.querySelector('[data-testid="dashboard-top-bar"]');
    return {
      statsColumns: cs.gridTemplateColumns.split(" ").length,
      statsRows: new Set(cardTops).size,
      connectRows: new Set(blockTops).size,
      barHeight: Math.round(bar.getBoundingClientRect().height),
      // The input lives in a `hidden sm:block` wrapper: the input itself
      // still has `display: block`, so visibility is the rendered box.
      searchHidden: document.querySelector('[data-testid="dashboard-search"]').getBoundingClientRect().width === 0,
      // Both "Add server" and "Add" spans are in the DOM; read the one
      // whose box is rendered.
      addLabel: Array.from(
        document.querySelector('[data-testid="dashboard-add-server"]').querySelectorAll("span"),
      ).find((s) => s.getBoundingClientRect().width > 0)?.textContent?.trim() ?? "",
      scrollWidth: document.documentElement.scrollWidth,
      innerWidth: window.innerWidth,
    };
  });
  if (mobile.statsColumns !== 2 || mobile.statsRows !== 2) {
    throw new Error(`390px stats must be a 2x2 grid: ${JSON.stringify(mobile)}`);
  }
  if (mobile.connectRows !== 4) {
    throw new Error(`390px Connect blocks must stack one per row: ${JSON.stringify(mobile)}`);
  }
  if (mobile.barHeight !== 54) throw new Error(`390px top bar must be 54px: ${mobile.barHeight}`);
  if (!mobile.searchHidden) throw new Error("the 240px search must be hidden below sm");
  if (mobile.addLabel !== "Add") throw new Error(`mobile Add label: ${JSON.stringify(mobile.addLabel)}`);
  if (mobile.scrollWidth > mobile.innerWidth) {
    throw new Error(`horizontal scroll at 390px: ${mobile.scrollWidth} > ${mobile.innerWidth}`);
  }
  console.log("dashboard: 390px stats 2x2, stacked blocks, bar 54, no overflow");
  await shot(page, `${outDir}04-390.png`);

  assertNoPageErrors(errors);
  console.log("dashboard: drive ok");
} catch (err) {
  console.error(`dashboard: DRIVE FAILED: ${err?.message ?? err}`);
  process.exitCode = 1;
} finally {
  await browser.close();
}
