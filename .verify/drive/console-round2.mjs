#!/usr/bin/env bun
// Drive: the second console pass at 1920x927 — the two behaviors the
// 2026-12-26 fixes introduced that no earlier drive asserted
// (see .verify/features/servers.md and .verify/features/virtual-mcp.md).
//
//   1. Servers — the Tools dialog for a server reporting 50 tools keeps
//      every row reachable: the list owns the scroll inside the capped
//      panel, the last tool scrolls into view, and the grid spends the
//      width in 3 columns. Before the fix the body grew to its content,
//      the panel's max-height clipped it, and rows past the fold were
//      unreachable.
//   2. Virtual MCP — the add-server picker (`vmcp-form-add-server`) is
//      controlled at "" so it reports its placeholder after a pick, never
//      the item it just committed; with every server attached it is
//      disabled and keeps the placeholder; removing a row re-enables it
//      and the removed server re-attaches with no stale checkmark.
//
// Evidence: .verify/evidence/console-round2/*.png
//
// Env: BASE, VERIFY_CHROME, VERIFY_PUPPETEER, ECHO_BIN (the STDIO echo
// fixture, as in servers.mjs). The drive seeds its own servers through
// the real admin API and deletes them before returning.
import { mkdirSync } from "node:fs";
import {
  launch, newPage, login, shot, assertNoPageErrors, clickTestId, waitTestId, selectOption,
} from "../lib/browser.mjs";

const base = process.env.BASE;
const echoBin = process.env.ECHO_BIN;
const outDir = new URL("../evidence/console-round2/", import.meta.url).pathname;
mkdirSync(outDir, { recursive: true });

// 50 tools: the case the console review reported ("5 of the 47 rows").
const FIFTY_TOOLS = Array.from({ length: 50 }, (_, i) => `tool${String(i + 1).padStart(2, "0")}`);
const PLACEHOLDER = "+ Add another server";
const SLUGS = ["ui-wide-tools", "ui-b2", "ui-c2"];
const ATTACHED = '[data-testid="vmcp-form-servers"] > li';

const browser = await launch();
const { page, errors } = await newPage(browser);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function waitFor(check, label, timeout = 20000, arg = undefined) {
  const started = Date.now();
  while (Date.now() - started < timeout) {
    if (await page.evaluate(check, arg)) return;
    await sleep(100);
  }
  throw new Error(`timed out waiting for ${label}`);
}

const pickerState = () =>
  page.evaluate((placeholder) => {
    const trigger = document.querySelector('[data-testid="vmcp-form-add-server"]');
    if (!trigger) return { open: false };
    return {
      open: true,
      tag: trigger.tagName,
      text: trigger.textContent?.trim() ?? "",
      disabled: trigger.hasAttribute("disabled") || trigger.getAttribute("aria-disabled") === "true",
      attached: document.querySelectorAll('[data-testid="vmcp-form-servers"] > li').length,
      matchesPlaceholder: (trigger.textContent?.trim() ?? "").startsWith(placeholder),
    };
  }, PLACEHOLDER);

/** Delete this drive's fixtures, then seed fresh ones through the API. */
async function resetFixtures() {
  return page.evaluate(async ({ slugs }) => {
    const servers = await (await fetch("/api/mcp-servers", { credentials: "same-origin" })).json();
    for (const s of servers.filter((x) => slugs.includes(x.slug))) {
      await fetch(`/api/mcp-servers/${s.id}`, { method: "DELETE", credentials: "same-origin" });
    }
  }, { slugs: SLUGS });
}

async function seedServer(slug, name, tools) {
  return page.evaluate(async ({ slug, name, echoBin, tools }) => {
    const res = await fetch("/api/mcp-servers", {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        slug, name, transport: "stdio", command: echoBin,
        args: ["--tools", tools], enabled: true, auth_mode: "none",
      }),
    });
    if (!res.ok) throw new Error(`seed ${slug}: ${res.status} ${await res.text()}`);
    return (await res.json()).id;
  }, { slug, name, echoBin, tools });
}

/** Wait until the server reports connected with the expected tool count. */
async function waitConnected(serverId, expectedTools) {
  await waitFor(async ({ id, expected }) => {
    const all = await (await fetch("/api/mcp-servers", { credentials: "same-origin" })).json();
    const rec = all.find((s) => s.id === id);
    return rec?.status?.status === "connected" && rec.status.tools === expected;
  }, `server ${serverId} connected with ${expectedTools} tools`, 25000, { id: serverId, expected: expectedTools });
  // Connected flips a moment before the snapshot is published; the
  // dialog's first GET can answer 404. Declare those, then wait for it.
  for (let attempt = 0; attempt < 60; attempt += 1) {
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
    const btn = [...document.querySelectorAll('[data-testid^="server-actions-"]')]
      .find((b) => b.closest("tr")?.textContent?.includes(n));
    return btn?.getAttribute("data-testid")?.replace("server-actions-", "") ?? null;
  }, name);

try {
  if (!echoBin) throw new Error("ECHO_BIN must point at target/debug/fmcp-test-echo-mcp");
  await page.setViewport({ width: 1920, height: 927 });
  await page.waitForFunction(() => window.innerWidth === 1920);
  await login(page, base, "verify-admin@example.invalid", "verify-password-1234");
  await clickTestId(page, "layout-nav-servers");
  await page.waitForFunction(() => location.pathname === "/workspace/servers");
  await waitTestId(page, "servers-table");

  await resetFixtures();
  const wideId = await seedServer(SLUGS[0], "Wide Tools", FIFTY_TOOLS.join(","));
  await seedServer(SLUGS[1], "Bea", "beta1,beta2,beta3");
  await seedServer(SLUGS[2], "Cee", "gamma1,gamma2");
  await waitConnected(wideId, 50);
  await page.reload({ waitUntil: "networkidle0" });
  await waitTestId(page, "servers-table");
  await sleep(300);

  // ================= 1. Tools dialog with 50 tools ===================
  const wideRowId = await actionsIdFor("Wide Tools");
  if (!wideRowId) throw new Error("Wide Tools row missing after seeding");
  await clickTestId(page, `server-actions-${wideRowId}`);
  await clickTestId(page, "server-tools");
  await waitTestId(page, "server-tools-list");
  await waitFor(
    () => document.querySelectorAll('[data-testid="server-tools-list"] li').length === 50,
    "50 tool rows in the dialog",
  );
  await sleep(300);

  const layout = await page.evaluate(() => {
    const panel = document.querySelector('[data-testid="server-tools-modal-panel"]');
    const list = document.querySelector('[data-testid="server-tools-list"]');
    const style = getComputedStyle(list);
    return {
      panelH: Math.round(panel.getBoundingClientRect().height),
      listH: Math.round(list.getBoundingClientRect().height),
      scrollable: list.scrollHeight > list.clientHeight,
      overflowY: style.overflowY,
      cols: style.gridTemplateColumns.split(" ").filter(Boolean).length,
      rows: list.children.length,
    };
  });
  if (layout.panelH > 640 + 1) {
    throw new Error(`the Tools panel must stay inside its 640px cap: h ${layout.panelH}`);
  }
  if (layout.cols !== 3) {
    throw new Error(`at 1920 the 50-tool grid must spend the width in 3 columns, got ${layout.cols}`);
  }
  // Short names fit three columns here, so this viewport proves the width
  // rule; the reachability check moves to 390px, where 50 rows in one
  // column cannot fit and the list has to own the scroll.
  console.log(
    `servers: 50 tools at 1920, panel ${layout.panelH}px, ${layout.cols} columns, ` +
      `${layout.overflowY} list, ${layout.rows} rows`,
  );
  await shot(page, `${outDir}20-tools-50.png`);

  // 390×844: one column, 50 rows, panel capped to the viewport. Every row
  // must stay reachable — the pre-fix body grew to its content and the
  // capped panel clipped the rows past the fold.
  await page.setViewport({ width: 390, height: 844 });
  await page.waitForFunction(() => window.innerWidth === 390);
  await sleep(400);
  const narrow = await page.evaluate(async () => {
    const panel = document.querySelector('[data-testid="server-tools-modal-panel"]');
    const list = document.querySelector('[data-testid="server-tools-list"]');
    const style = getComputedStyle(list);
    const panelBox = panel.getBoundingClientRect();
    const listBox = list.getBoundingClientRect();
    const last = list.lastElementChild;
    last.scrollIntoView({ block: "nearest" });
    await new Promise((res) => setTimeout(res, 150));
    const r = last.getBoundingClientRect();
    const lb = list.getBoundingClientRect();
    return {
      panelH: Math.round(panelBox.height),
      panelBottom: Math.round(panelBox.bottom),
      panelInsideViewport: panelBox.bottom <= window.innerHeight + 1,
      listBottom: Math.round(listBox.bottom),
      listBottomInsidePanel: listBox.bottom <= panelBox.bottom + 1,
      cols: style.gridTemplateColumns.split(" ").filter(Boolean).length,
      overflowY: style.overflowY,
      scrollable: list.scrollHeight > list.clientHeight,
      inView: r.top >= lb.top - 1 && r.bottom <= lb.bottom + 1,
      label: last.textContent?.trim().split("\n")[0],
      scrollTop: Math.round(list.scrollTop),
      maxScroll: Math.round(list.scrollHeight - list.clientHeight),
      rows: list.children.length,
    };
  });
  if (narrow.cols !== 1) {
    throw new Error(`at 390 the 50-tool grid must be one column, got ${narrow.cols}`);
  }
  if (!narrow.panelInsideViewport || !narrow.listBottomInsidePanel) {
    throw new Error(`the Tools panel must stay inside the viewport: ${JSON.stringify(narrow)}`);
  }
  if (!narrow.scrollable || narrow.overflowY !== "auto") {
    throw new Error(`the tools list must own the scroll: ${JSON.stringify(narrow)}`);
  }
  if (!narrow.inView || narrow.scrollTop === 0) {
    throw new Error(`the last tool must be reachable by scrolling: ${JSON.stringify(narrow)}`);
  }
  if (narrow.label !== "tool50" || narrow.rows !== 50) {
    throw new Error(`all 50 rows, last one tool50: ${JSON.stringify(narrow)}`);
  }
  console.log(
    `servers: 50 tools at 390, panel ${narrow.panelH}px inside the viewport, ` +
      `scroll ${narrow.scrollTop}/${narrow.maxScroll}, last row "${narrow.label}" in view`,
  );
  await shot(page, `${outDir}21-tools-50-scrolled.png`);
  await page.setViewport({ width: 1920, height: 927 });
  await page.waitForFunction(() => window.innerWidth === 1920);
  await sleep(300);
  await page.keyboard.press("Escape");
  await page.waitForFunction(
    () => !document.querySelector('[data-testid="server-tools-list"]') &&
      !document.querySelector('[role="menu"]'),
  );

  // ============ 2. Virtual MCP picker state after picks ==============
  await clickTestId(page, "layout-nav-virtual-mcp");
  await page.waitForFunction(() => location.pathname === "/workspace/virtual-mcp");
  await waitTestId(page, "vmcps-add");
  await sleep(300);
  await clickTestId(page, "vmcps-add");
  await waitTestId(page, "vmcp-form-modal-panel");

  const opened = await pickerState();
  if (opened.tag === "SELECT") throw new Error("the add-server picker is still a native <select>");
  if (!opened.matchesPlaceholder) {
    throw new Error(`the picker opens on its placeholder, got "${opened.text}"`);
  }

  // Attach this drive's own three servers one at a time. After each pick
  // the trigger must report the placeholder again — the uncontrolled
  // Select used to commit the chosen item there.
  const seededIds = await page.evaluate(async (slugs) => {
    const all = await (await fetch("/api/mcp-servers", { credentials: "same-origin" })).json();
    return all.filter((s) => slugs.includes(s.slug)).map((s) => ({ id: s.id, name: s.name }));
  }, SLUGS);
  if (seededIds.length !== SLUGS.length) {
    throw new Error(`expected ${SLUGS.length} seeded servers, got ${JSON.stringify(seededIds)}`);
  }
  for (const [i, server] of seededIds.entries()) {
    await selectOption(page, "vmcp-form-add-server", server.name);
    await page.waitForFunction(() => document.querySelector('[role="option"]') === null, { timeout: 5000 });
    await waitFor(
      (id) => document.querySelector(`[data-testid="vmcp-attached-${id}"]`) !== null,
      `attached ${server.name}`,
      10000,
      server.id,
    );
    const after = await pickerState();
    if (!after.matchesPlaceholder) {
      throw new Error(`picker committed its pick (${server.name}) instead of the placeholder: "${after.text}"`);
    }
    if (after.attached !== i + 1) {
      throw new Error(`attached rows after pick ${i + 1}: ${after.attached}`);
    }
  }
  console.log(`virtual mcp: picker keeps "${PLACEHOLDER}" after every pick (${seededIds.length} attached)`);
  await shot(page, `${outDir}22-vmcp-picker.png`);

  // Attach every remaining server until the picker reports disabled,
  // the state the fix must produce with no options left.
  let everyAttached = null;
  for (let guard = 0; guard < 40; guard += 1) {
    const state = await pickerState();
    if (!state.open) throw new Error("the add-server picker unmounted");
    if (state.disabled) {
      everyAttached = state;
      break;
    }
    if (guard === 0) {
      console.log(`virtual mcp: picker still enabled with ${state.attached} rows; attaching the rest`);
    }
    await clickTestId(page, "vmcp-form-add-server");
    await page.waitForSelector('[role="option"]', { visible: true, timeout: 5000 });
    const label = await page.$eval('[role="option"]', (el) => el.textContent?.trim() ?? "");
    const name = label.split(" — ")[0];
    await page.click('[role="option"]');
    await page.waitForFunction(() => document.querySelector('[role="option"]') === null, { timeout: 5000 });
    await waitFor(
      (n) => document.querySelectorAll('[data-testid="vmcp-form-servers"] > li').length === n + 1,
      `attached ${name}`,
      10000,
      state.attached,
    );
  }
  if (everyAttached === null) throw new Error("the picker never disabled with every server attached");
  if (!everyAttached.matchesPlaceholder) {
    throw new Error(`a disabled picker must keep its placeholder: "${everyAttached.text}"`);
  }
  console.log(
    `virtual mcp: picker disabled with every server attached (${everyAttached.attached} rows), ` +
      `still "${PLACEHOLDER}"`,
  );
  await shot(page, `${outDir}23-vmcp-picker-disabled.png`);

  // Remove one attached row, then re-attach it: the fix's second half.
  // The server's name comes from the API by the row's own id (the first
  // `<span>` in the row is the icon, not the name), so the re-attach pick
  // is unambiguous.
  const firstRow = await page.evaluate(async (sel) => {
    const row = document.querySelector(sel);
    const remove = row?.querySelector('[data-testid^="vmcp-attached-remove-"]');
    const testId = remove?.getAttribute("data-testid") ?? null;
    if (testId === null) return { name: "", id: null, removeId: null, count: 0 };
    const id = testId.replace("vmcp-attached-remove-", "");
    const all = await (await fetch("/api/mcp-servers", { credentials: "same-origin" })).json();
    return {
      name: all.find((s) => s.id === id)?.name ?? "",
      id,
      removeId: testId,
      count: document.querySelectorAll(sel).length,
    };
  }, ATTACHED);
  if (firstRow.removeId === null || firstRow.name === "") {
    throw new Error(`no removable attached row with a known server: ${JSON.stringify(firstRow)}`);
  }
  await clickTestId(page, firstRow.removeId);
  await waitFor(
    (n) => document.querySelectorAll('[data-testid="vmcp-form-servers"] > li').length === n,
    "detached one server",
    10000,
    firstRow.count - 1,
  );
  const reenabled = await pickerState();
  if (reenabled.disabled) throw new Error("the picker must re-enable once a server is detached");
  if (!reenabled.matchesPlaceholder) {
    throw new Error(`re-enabled picker must keep the placeholder: "${reenabled.text}"`);
  }
  await selectOption(page, "vmcp-form-add-server", firstRow.name);
  await page.waitForFunction(() => document.querySelector('[role="option"]') === null, { timeout: 5000 });
  await waitFor(
    (n) => document.querySelectorAll('[data-testid="vmcp-form-servers"] > li').length === n,
    `re-attached ${firstRow.name}`,
    10000,
    firstRow.count,
  );
  const afterReattach = await pickerState();
  if (!afterReattach.matchesPlaceholder) {
    throw new Error(`re-attach must keep the placeholder, got "${afterReattach.text}"`);
  }
  if (!afterReattach.disabled) {
    throw new Error("with the detached server back, no option is left and the picker must be disabled again");
  }
  console.log(`virtual mcp: removed "${firstRow.name}" and re-attached it; picker back to its placeholder, disabled`);
  await shot(page, `${outDir}24-vmcp-reattach.png`);

  // ============ 3. ToolGroup expansion reveals every row =============
  // `Show <n> more` used to promise the whole filtered list while an
  // expanded group was capped at 8 rows ("Show 47 more" revealed 5 of
  // the 47). Expanded now shows every row in a scroll box.
  // The group sits below the dialog's fold: scroll it into view before
  // waiting on its visibility (waitTestId requires `visible`).
  await page.waitForSelector(`[data-testid="vmcp-tool-group-${wideId}"]`, { timeout: 15000 });
  await page.evaluate((id) => {
    document.querySelector(`[data-testid="vmcp-tool-group-${id}"]`)?.scrollIntoView({ block: "center" });
  }, wideId);
  await sleep(200);
  await waitTestId(page, `vmcp-tool-group-${wideId}`);
  await waitFor(
    (id) => document.querySelectorAll(`[data-testid="vmcp-tool-group-${id}"] ul > li`).length === 4,
    "the 50-tool group collapsed to 3 rows plus its toggle",
    15000,
    wideId,
  );
  const collapsedLabel = await page.evaluate(
    (id) => document.querySelector(`[data-testid="vmcp-group-show-more-${id}"]`)?.textContent?.trim() ?? "",
    wideId,
  );
  if (collapsedLabel !== "Show 47 more") {
    throw new Error(`collapsed 50-tool group must read "Show 47 more", got "${collapsedLabel}"`);
  }
  await clickTestId(page, `vmcp-group-show-more-${wideId}`);
  const expanded = await page.evaluate(async (id) => {
    const group = document.querySelector(`[data-testid="vmcp-tool-group-${id}"]`);
    const list = group?.querySelector("ul");
    await new Promise((res) => setTimeout(res, 150));
    const style = list ? getComputedStyle(list) : null;
    return {
      checkboxes: list ? list.querySelectorAll('button[role="checkbox"]').length : 0,
      rows: list ? list.children.length : 0,
      overflowY: style?.overflowY ?? "",
      scrollable: list ? list.scrollHeight > list.clientHeight : false,
      toggle: document.querySelector(`[data-testid="vmcp-group-show-more-${id}"]`)?.textContent?.trim() ?? "",
    };
  }, wideId);
  if (expanded.checkboxes !== 50) {
    throw new Error(`expanded group must show all 50 tools, got ${expanded.checkboxes}: ${JSON.stringify(expanded)}`);
  }
  if (!expanded.scrollable || expanded.overflowY !== "auto") {
    throw new Error(`the expanded group must own its scroll: ${JSON.stringify(expanded)}`);
  }
  // Expanded shows the whole list, so nothing is left to hide: the toggle
  // unmounts (`hidden` is 0) and the "Show less" branch in ToolGroup.tsx
  // is unreachable — a group cannot be collapsed again. Product
  // observation, recorded in features/virtual-mcp.md, not asserted as
  // desired behavior.
  if (expanded.toggle !== "") {
    throw new Error(`expanded group should leave no Show-more toggle, got "${expanded.toggle}"`);
  }
  console.log(
    `virtual mcp: expanded 50-tool group shows all ${expanded.checkboxes} rows in a scroll box ` +
      `(no collapse control: "Show less" is unreachable)`,
  );
  await shot(page, `${outDir}25-vmcp-group-expanded.png`);

  // Leave no VMCP behind: close the dialog without submitting.
  await page.click('[data-testid="vmcp-form-modal-panel"] [aria-label="Close"]');
  await page.waitForFunction(
    () => document.querySelector('[data-testid="vmcp-form-modal-panel"]') === null,
    { timeout: 5000 },
  );

  assertNoPageErrors(errors);
  console.log("console-round2: drive ok");
} catch (err) {
  console.error(`console-round2: DRIVE FAILED: ${err?.message ?? err}`);
  process.exitCode = 1;
} finally {
  await browser.close();
}
