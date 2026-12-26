#!/usr/bin/env bun
// Drive: the console defect pass at 1920x927 across the admin UI
// (see .verify/features/dashboard.md, servers.md, virtual-mcp.md,
// virtual-keys.md and admin-auth.md).
//
// Every assertion below failed on the build before the fix, so this drive
// is the regression proof for the eight findings the console review
// reported:
//   1. Dashboard — the Connect grid shrinks with its panel: no config
//      block, and no copy control inside one, ends below the panel's
//      bottom edge.
//   2. Servers — the row's copy button is the element under the pointer
//      (a 44px overlay used to swallow the click) and a real click writes
//      the base URL once.
//   3. Server form — Icon, Name and Slug share one top edge (the tile
//      used to start ~36px below the inputs).
//   4. Server form — Location is the shared Select, not a native
//      <select>, and picking "Query" shows it in the trigger.
//   5. Server form — every custom-header row is removable, the last one
//      included, typed or empty.
//   6. Virtual MCP — the add-server picker is the shared Select and
//      attaches the chosen server.
//   7. Virtual MCP — every endpoint row draws the layered-nodes tile,
//      never a letter monogram taken from an upstream.
//   8. Virtual Keys — no grant chip clips its own label, and the servers
//      chips stop before the Virtual MCPs cell.
//   Plus Login — the tile holds the sidebar's outlined mark.
// Evidence: .verify/evidence/console-defects/*.png
//
// Env: BASE, VERIFY_CHROME, VERIFY_PUPPETEER, ECHO_BIN (the STDIO echo
// fixture, as in servers.mjs). The smoke fixture has already seeded the
// echo server; this drive asserts on that plus its own unique key/vmcp
// rows, so it never depends on what an earlier drive happened to leave.
import { mkdirSync } from "node:fs";
import {
  launch, newPage, login, shot, assertNoPageErrors, clickTestId, fillTestId, waitTestId, selectOption,
} from "../lib/browser.mjs";

const base = process.env.BASE;
const echoBin = process.env.ECHO_BIN;
const outDir = new URL("../evidence/console-defects/", import.meta.url).pathname;
mkdirSync(outDir, { recursive: true });

const browser = await launch();
const { page, errors } = await newPage(browser);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

try {
  await page.setViewport({ width: 1920, height: 927 });
  await page.waitForFunction(() => window.innerWidth === 1920);

  // ================= Login: the sidebar's mark =======================
  await page.goto(`${base}/workspace/login`, { waitUntil: "networkidle0" });
  await waitTestId(page, "auth-logo");
  const authLogo = await page.evaluate(() => {
    const el = document.querySelector('[data-testid="auth-logo"]');
    const svg = el.querySelector("svg");
    return {
      svg: svg !== null,
      rects: svg ? svg.querySelectorAll("rect").length : 0,
      size: Math.round(el.getBoundingClientRect().width),
    };
  });
  if (!authLogo.svg || authLogo.rects === 0 || authLogo.size !== 48) {
    throw new Error(`the login tile must hold the outlined mark in a 48px tile: ${JSON.stringify(authLogo)}`);
  }
  await shot(page, `${outDir}10-login-logo.png`);
  console.log("login: 48px tile holding the outlined mark (sidebar's SVG)");

  await login(page, base, "verify-admin@example.invalid", "verify-password-1234");
  await waitTestId(page, "layout-nav-servers");
  await sleep(300);

  const sidebarLogo = await page.evaluate(() => {
    const svg = document.querySelector('[data-testid="layout-nav"]')?.parentElement?.querySelector("svg");
    return { svg: svg !== null };
  });
  if (!sidebarLogo.svg) throw new Error("the sidebar brand must draw the SVG mark, not a raster");
  console.log("sidebar: brand draws the SVG mark");

  // ================= Dashboard: the Connect grid fits ================
  await clickTestId(page, "layout-nav-home");
  await page.waitForFunction(() => location.pathname === "/workspace");
  await waitTestId(page, "dashboard-connect-grid");
  await sleep(300);
  const fits = await page.evaluate(() => {
    const panel = document.querySelector('[data-testid="dashboard-connect"]').getBoundingClientRect();
    const blocks = [...document.querySelectorAll('[data-testid^="dashboard-config-"]')]
      .filter((el) => /^dashboard-config-(claude-code|cursor|vscode|codex)$/.test(el.dataset.testid))
      .map((el) => {
        const b = el.getBoundingClientRect();
        const copy = el.querySelector('[data-testid$="-copy"]')?.getBoundingClientRect();
        return { id: el.dataset.testid, bottom: Math.round(b.bottom), copyBottom: copy === undefined ? null : Math.round(copy.bottom) };
      });
    return { panelBottom: Math.round(panel.bottom), blocks };
  });
  if (fits.blocks.length !== 4) throw new Error(`four config blocks expected: ${fits.blocks.length}`);
  for (const block of fits.blocks) {
    if (block.bottom > fits.panelBottom) {
      throw new Error(`${block.id} runs past the Connect panel (${block.bottom} > ${fits.panelBottom})`);
    }
    if (block.copyBottom !== null && block.copyBottom > fits.panelBottom) {
      throw new Error(`${block.id} Copy button is cut by the panel bottom: ${JSON.stringify(block)}`);
    }
  }
  console.log(`dashboard: every block ends inside the panel (${fits.panelBottom}px)`);
  await shot(page, `${outDir}11-dashboard-1920.png`);

  // ================= Servers: copy button, form layout ===============
  await clickTestId(page, "layout-nav-servers");
  await page.waitForFunction(() => location.pathname === "/workspace/servers");
  await waitTestId(page, "server-row");
  await sleep(300);

  const hit = await page.evaluate(() => {
    const btn = document.querySelector('[data-testid="server-copy-base-url"]');
    const r = btn.getBoundingClientRect();
    const top = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
    return { tag: top?.tagName ?? null, inside: top !== null && btn.contains(top) };
  });
  if (!hit.inside) throw new Error(`something other than the copy button is under the pointer: ${JSON.stringify(hit)}`);

  // A real pointer click (not a synthetic one) must write the URL.
  await page.evaluate(() => {
    const w = window;
    w.__copied = [];
    const write = navigator.clipboard?.writeText?.bind(navigator.clipboard);
    if (write !== undefined) {
      navigator.clipboard.writeText = (text) => {
        w.__copied.push(text);
        return write(text);
      };
    }
  });
  await clickTestId(page, "server-copy-base-url");
  await sleep(200);
  const copied = await page.evaluate(() => window.__copied ?? []);
  if (copied.length !== 1 || !/\/mcp\//.test(copied[0])) {
    throw new Error(`a pointer click on copy must write the base URL once: ${JSON.stringify(copied)}`);
  }
  console.log(`servers: copy button is the hit target and wrote ${copied[0]}`);
  await shot(page, `${outDir}12-servers-copy.png`);

  await clickTestId(page, "servers-add");
  await waitTestId(page, "server-form-icon-picker");
  await sleep(300);
  const row1 = await page.evaluate(() => {
    const box = (s) => {
      const el = document.querySelector(s);
      if (!el) return null;
      const r = el.getBoundingClientRect();
      return { y: Math.round(r.y), h: Math.round(r.height) };
    };
    return {
      icon: box('[data-testid="server-form-icon-picker"]'),
      name: box('[data-testid="server-form-name"]'),
      slug: box('[data-testid="server-form-slug"]'),
    };
  });
  for (const [key, value] of Object.entries(row1)) {
    if (value === null) throw new Error(`row 1 is missing ${key}`);
    if (Math.abs(value.y - row1.name.y) > 1) {
      throw new Error(`Icon/Name/Slug must share a top edge: ${JSON.stringify(row1)}`);
    }
  }
  console.log(`server form: Icon, Name and Slug share the top edge (y ${row1.name.y})`);

  // Location: the shared Select, not a native <select>.
  await clickTestId(page, "server-form-auth-mode-api_key");
  await waitTestId(page, "server-form-api-key-location");
  const locationTag = await page.$eval('[data-testid="server-form-api-key-location"]', (el) => el.tagName);
  if (locationTag === "SELECT") throw new Error("the Location field is still a native <select>");
  await selectOption(page, "server-form-api-key-location", "Query");
  const locationValue = await page.$eval(
    '[data-testid="server-form-api-key-location"]',
    (el) => el.textContent?.trim() ?? "",
  );
  if (!locationValue.includes("Query")) {
    throw new Error(`picking Query must show it in the trigger: ${JSON.stringify(locationValue)}`);
  }
  console.log(`server form: Location is ${locationTag} (shared Select), picks Query`);

  // Custom headers: the last row is removable, typed or not.
  await clickTestId(page, "server-form-headers-add");
  await waitTestId(page, "server-form-headers-key");
  await page.type('[data-testid="server-form-headers-key"]', "bad header!");
  await sleep(100);
  const removeDisabled = await page.$eval('[data-testid="server-form-headers-remove"]', (el) => el.disabled);
  if (removeDisabled) throw new Error("the last header row's remove control is disabled");
  await clickTestId(page, "server-form-headers-remove");
  await page.waitForFunction(
    () => document.querySelectorAll('[data-testid="server-form-headers-key"]').length === 0,
    { timeout: 5000 },
  );
  await waitTestId(page, "server-form-headers-add");
  console.log("server form: the last header row removes cleanly");
  await shot(page, `${outDir}13-server-form.png`);
  // A dirty create form asks before discarding (spec → Dialog); confirm it.
  await page.keyboard.press("Escape");
  await waitTestId(page, "server-form-discard");
  await clickTestId(page, "server-form-discard");
  await page.waitForFunction(
    () => document.querySelector('[data-testid="server-form-icon-picker"]') === null,
    { timeout: 5000 },
  );
  await sleep(300);

  // ================= Virtual MCP: shared Select, VMCP tile ============
  // `virtual-mcp-geometry` finishes by deleting its endpoint, so the list
  // is empty here. Seed this drive's own endpoint: the tile assertion
  // needs at least one row, and the drive must not depend on a neighbour.
  await page.evaluate(async () => {
    const list = await (await fetch("/api/virtual-mcp", { credentials: "same-origin" })).json();
    if (list.length > 0) return;
    const res = await fetch("/api/virtual-mcp", {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ slug: "defect-endpoint", name: "Defect endpoint" }),
    });
    if (!res.ok) throw new Error(`seed vmcp: ${res.status} ${await res.text()}`);
  });
  await clickTestId(page, "layout-nav-virtual-mcp");
  await page.waitForFunction(() => location.pathname === "/workspace/virtual-mcp");
  await sleep(400);

  const tiles = await page.$$eval('[data-testid="vmcp-row-icon"]', (els) =>
    els.map((el) => ({
      svg: el.querySelector("svg") !== null,
      rects: el.querySelectorAll("svg rect").length,
      letter: el.querySelector("span")?.textContent?.trim() ?? null,
      img: el.querySelector("img") !== null,
    })),
  );
  if (tiles.length === 0) throw new Error("the Virtual MCP list must show rows");
  for (const tile of tiles) {
    if (!tile.svg || tile.rects !== 2 || tile.letter !== null || tile.img) {
      throw new Error(`every endpoint tile draws the two-card glyph: ${JSON.stringify(tiles)}`);
    }
  }
  console.log(`virtual mcp: ${tiles.length} rows draw the layered-nodes tile`);

  // The picker lists only servers with a live tool snapshot, so the drive
  // registers the repo's echo fixture over STDIO — a real MCP server, not
  // a stub URL that never connects.
  if (!echoBin) throw new Error("ECHO_BIN must point at target/debug/fmcp-test-echo-mcp");
  await page.evaluate(async () => {
    const all = await (await fetch("/api/mcp-servers", { credentials: "same-origin" })).json();
    for (const stale of all.filter((x) => x.slug === "pickable-echo" || x.slug === "spare")) {
      await fetch(`/api/mcp-servers/${stale.id}`, { method: "DELETE", credentials: "same-origin" });
    }
  });
  await clickTestId(page, "layout-nav-servers");
  await page.waitForFunction(() => location.pathname === "/workspace/servers");
  await waitTestId(page, "servers-add");
  await sleep(300);
  await clickTestId(page, "servers-add");
  await waitTestId(page, "server-form-name");
  await fillTestId(page, "server-form-name", "Pickable Echo");
  await fillTestId(page, "server-form-slug", "pickable-echo");
  await clickTestId(page, "server-form-transport-stdio");
  await fillTestId(page, "server-form-command", echoBin);
  await clickTestId(page, "server-form-submit");
  await page.waitForFunction(
    () => !document.querySelector('[data-testid="server-form-modal-panel"]'),
    { timeout: 15000 },
  );
  await page.waitForFunction(
    () => [...document.querySelectorAll("tr")].some((r) =>
      r.querySelector('[data-testid="server-row-name"]')?.textContent === "Pickable Echo" &&
      /connected/i.test(r.textContent ?? "")),
    { timeout: 25000 },
  );
  await clickTestId(page, "layout-nav-virtual-mcp");
  await page.waitForFunction(() => location.pathname === "/workspace/virtual-mcp");
  await waitTestId(page, "vmcps-add");
  await sleep(300);

  await clickTestId(page, "vmcps-add");
  await waitTestId(page, "vmcp-form-add-server");
  const pickerTag = await page.$eval('[data-testid="vmcp-form-add-server"]', (el) => el.tagName);
  if (pickerTag === "SELECT") throw new Error("the add-server picker is still a native <select>");
  await selectOption(page, "vmcp-form-add-server", "Pickable Echo");
  // The Select's presence layer dismisses on its own animation; wait it out
  // so the next pointer event does not land on a closing layer.
  await page.waitForFunction(() => document.querySelector('[role="option"]') === null, { timeout: 5000 });
  await waitTestId(page, "vmcp-form-servers");
  console.log(`virtual mcp: add-server picker is ${pickerTag}, attaches through it`);
  await shot(page, `${outDir}14-vmcp-form.png`);
  await page.click('[data-testid="vmcp-form-modal-panel"] [aria-label="Close"]');
  await page.waitForFunction(
    () => document.querySelector('[data-testid="vmcp-form-modal-panel"]') === null,
    { timeout: 5000 },
  );
  await sleep(300);

  // ================= Virtual Keys: grant chips =======================
  // Seed this drive's own key over two live servers. Earlier drives leave
  // keys behind whose servers they have since deleted (chips render
  // "Removed"), so the drive reads its own row rather than whichever key
  // happens to be first.
  const chipKey = await page.evaluate(async () => {
    const servers = await (await fetch("/api/mcp-servers", { credentials: "same-origin" })).json();
    const usable = servers.filter((s) => s.status?.status === "connected");
    if (usable.length < 2) throw new Error(`need two connected servers to grant, got ${usable.length}`);
    const name = `defect-chips-${Date.now().toString(36)}`;
    const res = await fetch("/api/virtual-keys", {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        name,
        expiry_preset: "90d",
        grants: usable.slice(0, 2).map((s) => ({ target_kind: "server", target_id: s.id, mode: "all" })),
      }),
    });
    if (!res.ok) throw new Error(`seed chip key: ${res.status} ${await res.text()}`);
    return { name, labels: usable.slice(0, 2).map((s) => s.name) };
  });

  await clickTestId(page, "layout-nav-virtual-keys");
  await page.waitForFunction(() => location.pathname === "/workspace/virtual-keys");
  await waitTestId(page, "virtual-key-row-servers");
  await page.waitForFunction(
    (name) => [...document.querySelectorAll('[data-testid="virtual-key-row"]')].some(
      (row) => row.querySelector('[data-testid="virtual-key-row-name"]')?.textContent?.trim() === name),
    { timeout: 10000 },
    chipKey.name,
  );
  await sleep(300);
  const chips = await page.evaluate((name) => {
    // The row holding this drive's key, by its name cell.
    const row = [...document.querySelectorAll('[data-testid="virtual-key-row"]')].find(
      (r) => r.querySelector('[data-testid="virtual-key-row-name"]')?.textContent?.trim() === name,
    );
    if (!row) return null;
    const cell = (id) => row.querySelector(`[data-testid="${id}"]`);
    const strip = (id) => {
      const host = cell(id);
      const el = host?.querySelector('[data-testid="virtual-key-grant-chips"]');
      if (!el) return null;
      const r = el.getBoundingClientRect();
      return {
        left: Math.round(r.left),
        right: Math.round(r.right),
        chips: [...el.querySelectorAll('[data-testid="virtual-key-grant-chip"]')].map((c) => ({
          text: c.textContent?.trim() ?? "",
          scroll: c.scrollWidth,
          client: c.clientWidth,
        })),
      };
    };
    const servers = cell("virtual-key-row-servers").getBoundingClientRect();
    const vmcps = cell("virtual-key-row-vmcps").getBoundingClientRect();
    return {
      servers: strip("virtual-key-row-servers"),
      vmcps: strip("virtual-key-row-vmcps"),
      serversCell: { left: Math.round(servers.left), right: Math.round(servers.right) },
      vmcpsCell: { left: Math.round(vmcps.left), right: Math.round(vmcps.right) },
    };
  }, chipKey.name);
  if (chips === null) throw new Error(`the seeded key row ${chipKey.name} did not render`);
  // A chip shows a real label, not the "Removed" placeholder of a grant
  // to a deleted server: that placeholder would not prove a label fits.
  const chipLabels = chips.servers?.chips.map((c) => c.text) ?? [];
  if (chipLabels.length < 2 || chipLabels.some((t) => t === "Removed")) {
    throw new Error(`seeded key must show two real server chips: ${JSON.stringify(chipLabels)}`);
  }
  for (const [side, cell] of [["servers", chips.serversCell], ["vmcps", chips.vmcpsCell]]) {
    const strip = chips[side];
    if (strip === null) continue;
    if (strip.right > cell.right + 1) {
      throw new Error(`${side} chips reach past their cell (${strip.right} > ${cell.right})`);
    }
    for (const chip of strip.chips) {
      if (chip.scroll > chip.client + 1) throw new Error(`${side} chip "${chip.text}" clips its own label`);
    }
  }
  if (chips.servers !== null && chips.servers.right > chips.vmcpsCell.left) {
    throw new Error(`the servers chips touch the Virtual MCPs cell: ${JSON.stringify(chips)}`);
  }
  console.log(
    `virtual keys: chips ${JSON.stringify(chips.servers?.chips.map((c) => c.text))} ` +
      `end at ${chips.servers?.right}, before the next cell at ${chips.vmcpsCell.left}`,
  );
  await shot(page, `${outDir}15-virtual-keys.png`);

  assertNoPageErrors(errors);
  console.log("console-defects: drive ok");
} catch (err) {
  console.error(`console-defects: DRIVE FAILED: ${err?.message ?? err}`);
  process.exitCode = 1;
} finally {
  await browser.close();
}
