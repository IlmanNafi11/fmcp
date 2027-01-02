#!/usr/bin/env bun
// Drive: Virtual MCP page (see .verify/features/virtual-mcp.md).
//  1. empty DB renders the spec empty state, no table head
//  2. Create dialog with two attached servers (5 + 3 tools), two checked in
//     the first group -> row counts read "5 of 8"
//  3. Disable/Enable from the row menu patches the row without a reload
//  4. View dialog reads the per-server breakdown (2+3 included, 3 excluded)
//     and closes on a scrim click
//  5. Update from View prefills the 600px form and saves the new name
//  6. Delete confirms with the endpoint named, removes the row, empty state
// Evidence: .verify/evidence/virtual-mcp/*.png
//
// Env: BASE, VERIFY_CHROME, VERIFY_PUPPETEER, ECHO_BIN (echo fixture binary,
// serves `--tools a,b,c`).
import { mkdirSync } from "node:fs";
import {
  launch, newPage, login, shot, assertNoPageErrors, clickTestId, fillTestId,
  waitTestId, selectOption,
} from "../lib/browser.mjs";

const base = process.env.BASE;
const echoBin = process.env.ECHO_BIN;
const outDir = new URL("../evidence/virtual-mcp/", import.meta.url).pathname;
mkdirSync(outDir, { recursive: true });

const BOOKS_TOOLS = "alpha,beta,gamma,delta,epsilon";
const NOTES_TOOLS = "layers,export,share";

const browser = await launch();
const { page, errors } = await newPage(browser);

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function waitFor(check, label, timeout = 15000) {
  const started = Date.now();
  while (Date.now() - started < timeout) {
    if (await page.evaluate(check)) return;
    await sleep(100);
  }
  throw new Error(`timed out waiting for ${label}`);
}

/** Click any selector, waiting until it is the stable hit target. */
async function clickSel(sel, timeout = 15000) {
  await page.waitForSelector(sel, { visible: true, timeout });
  await page.waitForFunction(async (s) => {
    const el = document.querySelector(s);
    if (!el) return false;
    const r = el.getBoundingClientRect();
    const h = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
    if (!(h !== null && (h === el || el.contains(h)))) return false;
    await new Promise((res) => setTimeout(res, 250));
    return true;
  }, { timeout, polling: 100 }, sel);
  await page.click(sel);
}

async function resetFixtures() {
  return page.evaluate(async () => {
    const servers = await (await fetch("/api/mcp-servers", { credentials: "same-origin" })).json();
    for (const s of servers.filter((x) => x.slug === "ui-books" || x.slug === "ui-notes")) {
      await fetch(`/api/mcp-servers/${s.id}`, { method: "DELETE", credentials: "same-origin" });
    }
    const vmcps = await (await fetch("/api/virtual-mcp", { credentials: "same-origin" })).json();
    for (const v of vmcps) {
      await fetch(`/api/virtual-mcp/${v.id}`, { method: "DELETE", credentials: "same-origin" });
    }
  });
}

async function seedServer(slug, name, tools) {
  return page.evaluate(async ({ slug, name, echoBin, tools }) => {
    const res = await fetch("/api/mcp-servers", {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        slug,
        name,
        transport: "stdio",
        command: echoBin,
        args: ["--tools", tools],
        enabled: true,
        auth_mode: "none",
      }),
    });
    if (!res.ok) throw new Error(`seed ${slug}: ${res.status} ${await res.text()}`);
    return (await res.json()).id;
  }, { slug, name, echoBin, tools });
}

async function waitConnected(serverId, expectedTools) {
  const started = Date.now();
  let connected = false;
  while (Date.now() - started < 20000) {
    const connectedTools = await page.evaluate(async (id) => {
      const all = await (await fetch("/api/mcp-servers", { credentials: "same-origin" })).json();
      const rec = all.find((s) => s.id === id);
      return rec?.status?.status === "connected" ? rec.status.tools : null;
    }, serverId);
    if (connectedTools === expectedTools) {
      connected = true;
      break;
    }
    await sleep(200);
  }
  if (!connected) throw new Error(`server ${serverId} did not connect with ${expectedTools} tools`);
  // Status flips to Connected a moment before the tool snapshot is
  // published, so the form's first `GET /:id/tools` can answer 404.
  // Declare those transient 404s, then wait for the snapshot itself.
  for (let attempt = 0; attempt < 40; attempt += 1) {
    errors.expectError(`/api/mcp-servers/${serverId}/tools`, 404);
    const ready = await page.evaluate(async (id) => {
      const res = await fetch(`/api/mcp-servers/${id}/tools`, { credentials: "same-origin" });
      return res.ok;
    }, serverId);
    if (ready) return;
    await sleep(100);
  }
  throw new Error(`server ${serverId} tool snapshot never became readable`);
}

const actionsIdFor = (name) =>
  page.evaluate((n) => {
    const row = [...document.querySelectorAll('[data-testid="vmcp-row"]')].find(
      (r) => r.querySelector('[data-testid="vmcp-row-name"]')?.textContent === n,
    );
    return row?.querySelector('[data-testid^="vmcp-actions-"]')?.getAttribute("data-testid") ?? null;
  }, name);

const rowText = (name) =>
  page.evaluate((n) => {
    const row = [...document.querySelectorAll('[data-testid="vmcp-row"]')].find(
      (r) => r.querySelector('[data-testid="vmcp-row-name"]')?.textContent === n,
    );
    return row?.textContent ?? "";
  }, name);

try {
  await login(page, base, "verify-admin@example.invalid", "verify-password-1234");
  await resetFixtures();
  const booksId = await seedServer("ui-books", "Books", BOOKS_TOOLS);
  const notesId = await seedServer("ui-notes", "Notes", NOTES_TOOLS);
  await waitConnected(booksId, 5);
  await waitConnected(notesId, 3);

  await clickTestId(page, "layout-nav-virtual-mcp");
  await page.waitForFunction(() => location.pathname === "/workspace/virtual-mcp");

  // --- 1. empty state ------------------------------------------------
  await waitTestId(page, "vmcps-empty");
  const emptyCopy = await page.evaluate(() => document.querySelector('[data-testid="vmcps-empty"]')?.textContent ?? "");
  if (!/No virtual MCPs yet/.test(emptyCopy)) throw new Error(`empty state copy: ${emptyCopy}`);
  if (await page.evaluate(() => document.querySelector('[data-testid="vmcps-table"]') !== null)) {
    throw new Error("empty DB must not render the table head");
  }
  await shot(page, `${outDir}01-empty.png`);

  // --- 2. Create with two servers ------------------------------------
  await clickTestId(page, "vmcps-empty-add");
  await waitTestId(page, "vmcp-form-modal-panel");
  await fillTestId(page, "vmcp-form-name", "Design and docs");
  await fillTestId(page, "vmcp-form-description", "Docs and design tools");
  const slug = await page.$eval('[data-testid="vmcp-form-slug"]', (el) => el.value);
  if (slug !== "design-and-docs") throw new Error(`slug derivation: ${slug}`);
  const endpointLine = await page.$eval('[data-testid="vmcp-form-endpoint"]', (el) => el.textContent);
  if (!endpointLine.endsWith("/mcp/design-and-docs")) {
    throw new Error(`endpoint line: ${endpointLine}`);
  }

  // The add-server picker is the shared Select (Role=combobox trigger,
  // [role="option"] list), not a native <select>: pick by label, and wait
  // out the closing presence layer before the next pointer event.
  await selectOption(page, "vmcp-form-add-server", "Books");
  await page.waitForFunction(() => document.querySelector('[role="option"]') === null, { timeout: 5000 });
  await selectOption(page, "vmcp-form-add-server", "Notes");
  await page.waitForFunction(() => document.querySelector('[role="option"]') === null, { timeout: 5000 });
  await waitFor(() => {
    const totals = [...document.querySelectorAll('[data-testid="vmcp-group-total"]')].map((e) => e.textContent);
    const groups = document.querySelectorAll('[data-testid^="vmcp-tool-group-"]').length;
    return groups === 2 && totals.includes("5 tools") && totals.includes("3 tools");
  }, "two tool groups with 5 and 3 tools");
  await waitFor(
    () => document.querySelector('[data-testid="vmcp-form-summary"]')?.textContent === "8 of 8 selected",
    "summary 8 of 8 selected",
  );

  // Books starts "nothing checked = all tools". Select-all checks the
  // whole group (5 selected), then the collapsed list's Show-more reveals
  // the hidden rows so gamma/delta/epsilon can be unchecked, leaving
  // alpha + beta: 2 of 5 plus Notion's 3 = 5 of 8.
  await clickTestId(page, `vmcp-group-select-all-${booksId}`);
  await waitFor(
    () => document.querySelector('[data-testid="vmcp-form-summary"]')?.textContent === "8 of 8 selected",
    "summary 8 of 8 selected after select-all",
  );
  await clickTestId(page, `vmcp-group-show-more-${booksId}`);
  await clickSel(`[data-testid="vmcp-tool-group-${booksId}"] button[role="checkbox"][aria-label="gamma"]`);
  await clickSel(`[data-testid="vmcp-tool-group-${booksId}"] button[role="checkbox"][aria-label="delta"]`);
  await clickSel(`[data-testid="vmcp-tool-group-${booksId}"] button[role="checkbox"][aria-label="epsilon"]`);
  await waitFor(
    () => document.querySelector('[data-testid="vmcp-form-summary"]')?.textContent === "5 of 8 selected",
    "summary 5 of 8 selected",
  );
  await shot(page, `${outDir}02-create-form.png`);

  await clickTestId(page, "vmcp-form-submit");
  await page.waitForFunction(
    () => !document.querySelector('[data-testid="vmcp-form-modal-panel"]'),
    { timeout: 15000 },
  );
  await waitFor(
    () => [...document.querySelectorAll('[data-testid="vmcp-row"]')].some(
      (r) => r.querySelector('[data-testid="vmcp-row-name"]')?.textContent === "Design and docs"),
    "Design and docs row",
  );
  const created = await rowText("Design and docs");
  if (!/5 of 8/.test(created)) throw new Error(`Tools cell must read 5 of 8: ${created}`);
  if (!/Design and docs/.test(created) || !/Enabled/.test(created)) {
    throw new Error(`row content: ${created}`);
  }
  const endpointCell = await page.evaluate(() => {
    const row = [...document.querySelectorAll('[data-testid="vmcp-row"]')].find(
      (r) => r.querySelector('[data-testid="vmcp-row-name"]')?.textContent === "Design and docs");
    return row?.querySelector('[data-testid="vmcp-row-endpoint"]')?.textContent?.trim() ?? "";
  });
  if (!endpointCell.endsWith("/mcp/design-and-docs")) {
    throw new Error(`endpoint cell: ${endpointCell}`);
  }
  console.log("virtual-mcp: row created with 5 of 8 tools at", endpointCell);
  await shot(page, `${outDir}03-list-created.png`);

  // --- 3. Disable/Enable without a reload ----------------------------
  await page.evaluate(() => { window.__vmcpDriveMarker = "alive"; });
  const actionsId = await actionsIdFor("Design and docs");
  if (actionsId === null) throw new Error("row actions trigger missing");
  await clickTestId(page, actionsId);
  await page.waitForSelector('[role="menu"]', { visible: true });
  const disableLabel = await page.$eval('[data-testid="vmcp-toggle-enabled"]', (el) => el.textContent?.trim());
  if (disableLabel !== "Disable Design and docs") throw new Error(`toggle label: ${disableLabel}`);
  await shot(page, `${outDir}04-actions-menu.png`);
  await clickTestId(page, "vmcp-toggle-enabled");
  await waitFor(
    () => document.querySelector('[data-testid="vmcp-row"]')?.getAttribute("data-enabled") === "false",
    "row disabled",
  );
  await waitFor(() => {
    const row = document.querySelector('[data-testid="vmcp-row"]');
    return row?.textContent?.includes("Disabled") &&
      (row?.querySelector('[data-testid="vmcp-row-tools"]')?.textContent ?? "").trim() === "";
  }, "disabled row status + empty Tools cell");
  if (await page.evaluate(() => window.__vmcpDriveMarker !== "alive")) {
    throw new Error("Disable reloaded the page");
  }
  await clickTestId(page, actionsId);
  await page.waitForSelector('[role="menu"]', { visible: true });
  const enableLabel = await page.$eval('[data-testid="vmcp-toggle-enabled"]', (el) => el.textContent?.trim());
  if (enableLabel !== "Enable Design and docs") throw new Error(`toggle label: ${enableLabel}`);
  await clickTestId(page, "vmcp-toggle-enabled");
  await waitFor(
    () => document.querySelector('[data-testid="vmcp-row"]')?.getAttribute("data-enabled") === "true",
    "row re-enabled",
  );
  await waitFor(
    () => document.querySelector('[data-testid="vmcp-row-tools"]')?.textContent === "5 of 8",
    "Tools cell restored",
  );
  if (await page.evaluate(() => window.__vmcpDriveMarker !== "alive")) {
    throw new Error("Enable reloaded the page");
  }
  console.log("virtual-mcp: disable/enable patched the row without a reload");

  // --- 4. View dialog -------------------------------------------------
  await clickTestId(page, actionsId);
  await page.waitForSelector('[role="menu"]', { visible: true });
  await clickTestId(page, "vmcp-view");
  await waitTestId(page, "vmcp-view-modal-panel");
  await waitTestId(page, "vmcp-view-cards");
  const subtitle = await page.$eval('[data-testid="vmcp-view-subtitle"]', (el) => el.textContent?.trim());
  if (subtitle !== "Read-only view · 2 servers · 5 of 8 tools exposed") {
    throw new Error(`view subtitle: ${subtitle}`);
  }
  const cards = await page.evaluate(() =>
    [...document.querySelectorAll('[data-testid="vmcp-view-cards"] > [data-testid^="vmcp-view-card-"]')].map((card) => ({
      id: card.getAttribute("data-testid"),
      text: card.textContent ?? "",
      included: [...card.querySelectorAll('[data-testid="vmcp-view-included-chip"]')].map((e) => e.textContent),
      excluded: [...card.querySelectorAll('[data-testid="vmcp-view-excluded-row"]')].map((e) => e.textContent),
    })),
  );
  if (cards.length !== 2) throw new Error(`expected 2 cards, got ${cards.length}`);
  const cardMatchesServer = (id, serverId) =>
    id === `vmcp-view-card-${serverId}` || id.startsWith(`vmcp-view-card-${serverId}-`);
  if (!cardMatchesServer(cards[0].id, booksId) || !cardMatchesServer(cards[1].id, notesId)) {
    throw new Error(`cards must be in attach order: ${cards.map((c) => c.id).join(",")}`);
  }
  if (!cards[0].text.includes("2 included") || !cards[0].text.includes("3 excluded")) {
    throw new Error(`Books card counts: ${cards[0].text}`);
  }
  if (JSON.stringify(cards[0].included) !== JSON.stringify(["alpha", "beta"])) {
    throw new Error(`Books included chips: ${JSON.stringify(cards[0].included)}`);
  }
  if (JSON.stringify(cards[0].excluded) !== JSON.stringify(["delta", "epsilon", "gamma"])) {
    throw new Error(`Books excluded rows (sorted by name): ${JSON.stringify(cards[0].excluded)}`);
  }
  if (!cards[1].text.includes("3 included") || cards[1].text.includes("excluded")) {
    throw new Error(`Notes card must be all-included: ${cards[1].text}`);
  }
  if (cards[1].excluded.length !== 0) throw new Error("Notes card must hide the Excluded column");
  await shot(page, `${outDir}05-view-dialog.png`);

  // Scrim click closes the read-only dialog (nothing is dirty).
  await page.mouse.click(40, 450);
  await page.waitForFunction(
    () => !document.querySelector('[data-testid="vmcp-view-modal-panel"]'),
    { timeout: 10000 },
  );

  // --- 5. Update from View -------------------------------------------
  await clickTestId(page, actionsId);
  await page.waitForSelector('[role="menu"]', { visible: true });
  await clickTestId(page, "vmcp-view");
  await waitTestId(page, "vmcp-view-update");
  await clickTestId(page, "vmcp-view-update");
  await waitTestId(page, "vmcp-form-modal-panel");
  const prefill = await page.evaluate(() => ({
    name: document.querySelector('[data-testid="vmcp-form-name"]')?.value ?? "",
    slug: document.querySelector('[data-testid="vmcp-form-slug"]')?.value ?? "",
    submit: document.querySelector('[data-testid="vmcp-form-submit"]')?.textContent ?? "",
    attached: document.querySelectorAll('[data-testid="vmcp-form-servers"] > li').length,
  }));
  if (prefill.name !== "Design and docs" || prefill.slug !== "design-and-docs") {
    throw new Error(`Update prefill: ${JSON.stringify(prefill)}`);
  }
  if (!prefill.submit.includes("Save changes")) throw new Error(`submit label: ${prefill.submit}`);
  if (prefill.attached !== 2) throw new Error(`attached rows: ${prefill.attached}`);
  await waitFor(
    () => document.querySelector('[data-testid="vmcp-form-summary"]')?.textContent === "5 of 8 selected",
    "prefilled selection 5 of 8",
  );
  await shot(page, `${outDir}06-update-from-view.png`);
  await fillTestId(page, "vmcp-form-name", "Design and docs v2");
  await clickTestId(page, "vmcp-form-submit");
  await page.waitForFunction(
    () => !document.querySelector('[data-testid="vmcp-form-modal-panel"]'),
    { timeout: 15000 },
  );
  await waitFor(
    () => [...document.querySelectorAll('[data-testid="vmcp-row-name"]')].some((n) => n.textContent === "Design and docs v2"),
    "renamed row",
  );
  const updated = await rowText("Design and docs v2");
  if (!/5 of 8/.test(updated)) throw new Error(`Tools after update: ${updated}`);
  console.log("virtual-mcp: Update from View saved the new name");

  // --- 6. Delete ------------------------------------------------------
  const actionsId2 = await actionsIdFor("Design and docs v2");
  await clickTestId(page, actionsId2);
  await page.waitForSelector('[role="menu"]', { visible: true });
  await clickTestId(page, "vmcp-delete");
  await waitTestId(page, "vmcp-delete-confirm");
  const confirmCopy = await page.evaluate(() => document.querySelector('[role="alertdialog"]')?.textContent ?? "");
  if (!confirmCopy.includes(endpointCell)) {
    throw new Error(`delete confirmation must name the endpoint ${endpointCell}: ${confirmCopy}`);
  }
  if (!confirmCopy.includes("Delete Design and docs v2")) {
    throw new Error(`delete confirmation title: ${confirmCopy}`);
  }
  await shot(page, `${outDir}07-delete-confirm.png`);
  await clickTestId(page, "vmcp-delete-confirm");
  await waitFor(
    () => document.querySelectorAll('[data-testid="vmcp-row"]').length === 0,
    "row removed after delete",
  );
  await waitTestId(page, "vmcps-empty");
  await shot(page, `${outDir}08-empty-again.png`);
  console.log("virtual-mcp: delete removed the row and restored the empty state");

  assertNoPageErrors(errors);
  console.log("virtual-mcp: drive ok");
} catch (err) {
  console.error(`virtual-mcp: DRIVE FAILED: ${err?.message ?? err}`);
  process.exitCode = 1;
} finally {
  await browser.close();
}
