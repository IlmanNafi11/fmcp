#!/usr/bin/env bun
// Drive: Virtual MCP page geometry + dialogs
// (see .verify/features/virtual-mcp.md, specs/virtual-mcp.md).
//
// Asserts the spec's numbers in real pixels at both breakpoints: the 64px
// top bar, 52px panel header, 240x36 search, 40px head, 64px row, 140/190/72
// fixed columns, the 212px actions menu, the 720x558 View dialog with its
// 24px insets and 16/12px rhythm, the 600px Create/Update dialog inside
// 900px with 24px insets, the no-dismiss scrim guard, and the 390x844 card
// at 101px with no table and no horizontal scroll.
// Evidence: .verify/evidence/virtual-mcp/*.png
//
// Env: BASE, VERIFY_CHROME, VERIFY_PUPPETEER, ECHO_BIN.
import { mkdirSync } from "node:fs";
import {
  launch, newPage, login, shot, assertNoPageErrors, clickTestId, fillTestId,
  waitTestId,
} from "../lib/browser.mjs";

const base = process.env.BASE;
const echoBin = process.env.ECHO_BIN;
const outDir = new URL("../evidence/virtual-mcp/", import.meta.url).pathname;
mkdirSync(outDir, { recursive: true });

const browser = await launch();
const { page, errors } = await newPage(browser);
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

async function waitFor(check, label, timeout = 15000) {
  const started = Date.now();
  while (Date.now() - started < timeout) {
    if (await page.evaluate(check)) return;
    await sleep(100);
  }
  throw new Error(`timed out waiting for ${label}`);
}

const BOOKS_TOOLS = "alpha,beta,gamma,delta,epsilon";
const NOTES_TOOLS = "layers,export,share";

async function seed() {
  return page.evaluate(async ({ echoBin, BOOKS_TOOLS, NOTES_TOOLS }) => {
    const servers = await (await fetch("/api/mcp-servers", { credentials: "same-origin" })).json();
    for (const s of servers.filter((x) => x.slug === "ui-books" || x.slug === "ui-notes")) {
      await fetch(`/api/mcp-servers/${s.id}`, { method: "DELETE", credentials: "same-origin" });
    }
    const vmcps = await (await fetch("/api/virtual-mcp", { credentials: "same-origin" })).json();
    for (const v of vmcps) {
      await fetch(`/api/virtual-mcp/${v.id}`, { method: "DELETE", credentials: "same-origin" });
    }
    const mk = async (slug, name, tools) => {
      const res = await fetch("/api/mcp-servers", {
        method: "POST",
        credentials: "same-origin",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          slug, name, transport: "stdio", command: echoBin,
          args: ["--tools", tools], enabled: true, auth_mode: "none",
        }),
      });
      if (!res.ok) throw new Error(`seed ${slug}: ${res.status}`);
      return (await res.json()).id;
    };
    return { books: await mk("ui-books", "Books", BOOKS_TOOLS), notes: await mk("ui-notes", "Notes", NOTES_TOOLS) };
  }, { echoBin, BOOKS_TOOLS, NOTES_TOOLS });
}

async function waitConnected(ids) {
  const started = Date.now();
  let state = null;
  while (Date.now() - started < 20000) {
    state = await page.evaluate(async (serverIds) => {
      const all = await (await fetch("/api/mcp-servers", { credentials: "same-origin" })).json();
      const out = {};
      for (const id of serverIds) {
        const rec = all.find((s) => s.id === id);
        if (!rec || rec.status?.status !== "connected") return null;
        out[id] = rec.status.tools;
      }
      return out;
    }, ids);
    if (state !== null && Object.values(state).every((n) => n > 0)) break;
    await sleep(200);
  }
  if (state === null) throw new Error("seeded servers did not connect");
  // Status is published a moment before the tool snapshot; declare the
  // transient 404s and wait until each snapshot is readable.
  for (const id of ids) {
    let ready = false;
    for (let attempt = 0; attempt < 40 && !ready; attempt += 1) {
      errors.expectError(`/api/mcp-servers/${id}/tools`, 404);
      ready = await page.evaluate(async (sid) => {
        const res = await fetch(`/api/mcp-servers/${sid}/tools`, { credentials: "same-origin" });
        return res.ok;
      }, id);
      if (!ready) await sleep(100);
    }
    if (!ready) throw new Error(`server ${id} tool snapshot never became readable`);
  }
  return state;
}

try {
  await login(page, base, "verify-admin@example.invalid", "verify-password-1234");
  const ids = await seed();
  await waitConnected([ids.books, ids.notes]);
  await page.evaluate(async ({ books, notes }) => {
    const res = await fetch("/api/virtual-mcp", {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        slug: "design",
        name: "Design and docs",
        description: "Docs and design tools",
        enabled: true,
        tools: [
          { server_id: books, tool_pattern: "alpha", mode: "include" },
          { server_id: books, tool_pattern: "beta", mode: "include" },
          { server_id: notes, tool_pattern: "*", mode: "include" },
        ],
      }),
    });
    if (!res.ok) throw new Error(`seed vmcp: ${res.status} ${await res.text()}`);
  }, { books: ids.books, notes: ids.notes });

  await clickTestId(page, "layout-nav-virtual-mcp");
  await page.waitForFunction(() => location.pathname === "/workspace/virtual-mcp");
  await waitTestId(page, "vmcps-table");
  await waitFor(
    () => [...document.querySelectorAll('[data-testid="vmcp-row"]')].some(
      (r) => r.querySelector('[data-testid="vmcp-row-tools"]')?.textContent === "5 of 8"),
    "seeded row with 5 of 8 tools",
  );

  // --- desktop 1440x900 ---------------------------------------------
  await page.setViewport({ width: 1440, height: 900 });
  await page.waitForFunction(() => window.innerWidth === 1440);
  await sleep(250);

  const header = await page.evaluate(() => {
    const h = [...document.querySelectorAll("header")].find((el) =>
      el.querySelector('[data-testid="vmcps-count"]'));
    if (!h) return null;
    return { h: Math.round(h.getBoundingClientRect().height) };
  });
  expectBox("top bar", { w: 1440, ...(header ?? {}) }, { w: undefined, h: 64 });

  const count = await page.$eval('[data-testid="vmcps-count"]', (el) => el.textContent?.trim() ?? "");
  if (count !== "1 of 1") throw new Error(`count must read "1 of 1", got ${JSON.stringify(count)}`);

  expectBox("panel header", await box('[data-testid="vmcps-panel-header"]'), { h: 52 }, 1);
  expectBox("search", await box('[data-testid="vmcps-search"]'), { w: 240, h: 36 }, 2);
  expectBox("New virtual MCP", await box('[data-testid="vmcps-add"]'), { h: 36 }, 2);
  expectBox("table head", await box('[data-testid="vmcps-table"] thead tr'), { h: 40 }, 2);
  expectBox("row", await box('[data-testid="vmcp-row"]'), { h: 64 }, 2);

  const cols = await page.$$eval('[data-testid="vmcps-table"] thead th', (els) =>
    els.map((e) => Math.round(e.getBoundingClientRect().width)));
  const [, , toolsW, statusW, actionsW] = cols;
  if (toolsW !== 140 || statusW !== 190 || actionsW !== 72) {
    throw new Error(`fixed columns must be 140/190/72: ${JSON.stringify(cols)}`);
  }
  const headers = await page.$$eval('[data-testid="vmcps-table"] thead th', (els) =>
    els.map((e) => e.textContent?.trim().toLowerCase() ?? ""));
  if (headers.join(",") !== "name,endpoint,tools,status,actions") {
    throw new Error(`column labels must be the spec's five: ${headers.join(",")}`);
  }
  const endpoint = await page.$eval('[data-testid="vmcp-row-endpoint"]', (el) => el.textContent?.trim() ?? "");
  if (!/\/mcp\/design$/.test(endpoint)) throw new Error(`endpoint cell must print /mcp/<slug>: ${endpoint}`);
  console.log("geometry: top bar 64, panel 52, search 240x36, head 40, row 64, columns", JSON.stringify(cols));
  await shot(page, `${outDir}10-page-1440.png`);

  // --- the 212px actions menu ---------------------------------------
  const trigger = await page.$eval('[data-testid^="vmcp-actions-"]', (el) => el.getAttribute("data-testid"));
  await clickTestId(page, trigger);
  await page.waitForSelector('[role="menu"]', { visible: true });
  await settleAnimations('[role="menu"]');
  expectBox("actions menu width", await box('[role="menu"]'), { w: 212 }, 2);
  const items = await page.$$eval('[role="menu"] [role="menuitem"]', (els) => els.map((e) => e.textContent?.trim()));
  if (items.length !== 4) throw new Error(`actions menu must have 4 items: ${JSON.stringify(items)}`);
  const separators = await page.$$eval('[role="menu"] [role="separator"]', (els) => els.length);
  if (separators !== 1) throw new Error(`actions menu must have one separator above Delete: ${separators}`);
  console.log("geometry: actions menu 212px, items", JSON.stringify(items));
  await shot(page, `${outDir}11-actions-menu.png`);

  // --- View dialog: 720x558, 24px insets, 16/12 rhythm -----------------
  await clickTestId(page, "vmcp-view");
  await waitTestId(page, "vmcp-view-modal-panel");
  await waitTestId(page, "vmcp-view-cards");
  await settleAnimations('[data-testid="vmcp-view-modal-panel"]');
  const view = await box('[data-testid="vmcp-view-modal-panel"]');
  expectBox("View dialog", view, { w: 720, h: 558 }, 2);
  const strip = await box('[data-testid="vmcp-view-endpoint"]');
  const firstCard = await box('[data-testid="vmcp-view-endpoint"] ~ * [data-testid^="vmcp-view-card-"]');
  const cards = await page.$$eval('[data-testid="vmcp-view-cards"] > [data-testid^="vmcp-view-card-"]', (els) =>
    els.map((e) => {
      const r = e.getBoundingClientRect();
      return { x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height) };
    }));
  if (strip === null || cards.length < 2) throw new Error("View dialog did not render strip + two cards");
  const leftInset = strip.x - view.x;
  const rightInset = view.x + view.w - (strip.x + strip.w);
  if (Math.abs(leftInset - 24) > 2 || Math.abs(rightInset - 24) > 2) {
    throw new Error(`endpoint strip insets must be 24px: left ${leftInset}, right ${rightInset}`);
  }
  if (Math.abs(cards[0].x - view.x - 24) > 2 || Math.abs(view.x + view.w - (cards[0].x + cards[0].w) - 24) > 2) {
    throw new Error(`card insets must be 24px: card ${JSON.stringify(cards[0])} view ${JSON.stringify(view)}`);
  }
  const headerBottom = await page.evaluate(() => {
    const panel = document.querySelector('[data-testid="vmcp-view-modal-panel"]');
    const title = document.querySelector('[data-testid="vmcp-view-modal-title"]');
    const sub = document.querySelector('[data-testid="vmcp-view-subtitle"]');
    const h = panel?.querySelector('[data-slot="dialog-header"]');
    const r = (el) => Math.round(el.getBoundingClientRect().bottom);
    return { headerBottom: h ? r(h) : null, title: title?.textContent, sub: sub?.textContent, subBottom: sub ? r(sub) : null };
  });
  if (headerBottom.headerBottom === null || headerBottom.subBottom === null) {
    throw new Error("View header missing");
  }
  // The header's own padding is 22px top, 16px bottom; the visual gap from
  // subtitle to strip is the spec's 16px.
  if (Math.abs(strip.y - headerBottom.subBottom - 16) > 2) {
    throw new Error(`header -> strip must be 16px: sub bottom ${headerBottom.subBottom}, strip y ${strip.y}`);
  }
  if (Math.abs(cards[0].y - (strip.y + strip.h) - 16) > 2) {
    throw new Error(`strip -> first card must be 16px: strip bottom ${strip.y + strip.h}, card y ${cards[0].y}`);
  }
  const cardGap = cards[1].y - (cards[0].y + cards[0].h);
  if (Math.abs(cardGap - 12) > 1) throw new Error(`card -> card must be 12px: ${cardGap}`);
  const footer = await page.evaluate(() => {
    const panel = document.querySelector('[data-testid="vmcp-view-modal-panel"]');
    const btn = document.querySelector('[data-testid="vmcp-view-update"]');
    if (!panel || !btn) return null;
    const p = panel.getBoundingClientRect();
    const b = btn.getBoundingClientRect();
    const hint = [...panel.querySelectorAll("p")].find((el) => /What this endpoint exposes/.test(el.textContent ?? ""));
    const hr = hint?.getBoundingClientRect();
    return {
      panelBottom: Math.round(p.bottom),
      panelRight: Math.round(p.right),
      btnBottom: Math.round(b.bottom),
      btnRight: Math.round(b.right),
      hintX: hr ? Math.round(hr.x) : null,
    };
  });
  if (footer === null) throw new Error("View footer missing");
  if (Math.abs(footer.panelBottom - footer.btnBottom) > 20) {
    throw new Error(`footer must sit at the dialog bottom: ${JSON.stringify(footer)}`);
  }
  if (Math.abs(footer.panelRight - footer.btnRight - 25) > 2) {
    throw new Error(`footer primary inset must be 24px (+1 border): ${JSON.stringify(footer)}`);
  }
  if (footer.hintX === null || Math.abs(footer.hintX - view.x - 25) > 2) {
    throw new Error(`footer hint inset must be 24px (+1 border): ${JSON.stringify(footer)}`);
  }
  console.log("geometry: View dialog 720x558, insets 24, rhythm 16/16/12, footer pinned");
  await shot(page, `${outDir}12-view-dialog-1440.png`);
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => !document.querySelector('[data-testid="vmcp-view-modal-panel"]'));
  await sleep(150);

  // --- Create/Update dialog: 600px wide, inside 900px, 24px insets -----
  await clickTestId(page, trigger);
  await page.waitForSelector('[role="menu"]', { visible: true });
  await clickTestId(page, "vmcp-edit");
  await waitTestId(page, "vmcp-form-modal-panel");
  await settleAnimations('[data-testid="vmcp-form-modal-panel"]');
  const form = await box('[data-testid="vmcp-form-modal-panel"]');
  expectBox("Create/Update dialog width", form, { w: 600 }, 2);
  if (form.y < 16 || form.y + form.h > 900 - 16) {
    throw new Error(`Update dialog must fit 900px with >=16px scrim: ${JSON.stringify(form)}`);
  }
  const formInsets = await page.evaluate(() => {
    const panel = document.querySelector('[data-testid="vmcp-form-modal-panel"]');
    const name = document.querySelector('[data-testid="vmcp-form-name"]');
    const submit = document.querySelector('[data-testid="vmcp-form-submit"]');
    if (!panel || !name || !submit) return null;
    const p = panel.getBoundingClientRect();
    const n = name.getBoundingClientRect();
    const s = submit.getBoundingClientRect();
    return {
      left: Math.round(n.x - p.x),
      right: Math.round(p.right - s.right),
      panelRight: Math.round(p.right),
      submitRight: Math.round(s.right),
    };
  });
  if (formInsets === null) throw new Error("form dialog insets could not be measured");
  if (Math.abs(formInsets.left - 25) > 2 || Math.abs(formInsets.right - 25) > 2) {
    throw new Error(`form insets must be 24px (+1 border): ${JSON.stringify(formInsets)}`);
  }
  console.log("geometry: Update dialog", JSON.stringify(form), "insets", JSON.stringify(formInsets));
  await shot(page, `${outDir}13-update-dialog-1440.png`);

  // The scrim must NOT dismiss the form (unsaved input guard).
  await page.mouse.click(30, 450);
  await sleep(250);
  if (await page.evaluate(() => document.querySelector('[data-testid="vmcp-form-modal-panel"]') === null)) {
    throw new Error("scrim click dismissed the Create/Update dialog");
  }
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => !document.querySelector('[data-testid="vmcp-form-modal-panel"]'));
  await sleep(150);
  console.log("geometry: form dialog scrim guard held");

  // --- mobile 390x844 -------------------------------------------------
  console.log("stage: mobile viewport");
  await page.setViewport({ width: 390, height: 844, isMobile: true, hasTouch: true });
  await page.waitForFunction(() => window.innerWidth === 390);
  await sleep(250);

  const tableVisible = await page.evaluate(() =>
    [...document.querySelectorAll('[data-testid="vmcps-table"]')].some(
      (el) => el.getBoundingClientRect().width > 0 &&
        getComputedStyle(el.parentElement).display !== "none"));
  if (tableVisible) throw new Error("the desktop table must not be visible at 390px");
  await waitTestId(page, "vmcp-card");
  const mobileHeader = await page.evaluate(() => {
    const h = [...document.querySelectorAll("header")].find((el) =>
      el.querySelector('[data-testid="vmcps-count"]'));
    const add = document.querySelector('[data-testid="vmcps-add"]');
    return {
      h: h ? Math.round(h.getBoundingClientRect().height) : null,
      addLabel: add instanceof HTMLElement ? add.innerText.trim() : null,
    };
  });
  if (mobileHeader.h !== 54) throw new Error(`mobile top bar must be 54px: ${JSON.stringify(mobileHeader)}`);
  if (mobileHeader.addLabel !== "New") {
    throw new Error(`mobile New label must read "New": ${JSON.stringify(mobileHeader.addLabel)}`);
  }
  expectBox("mobile panel header", await box('[data-testid="vmcps-panel-header"]'), { h: 48 }, 2);
  const card = await box('[data-testid="vmcp-card"]');
  expectBox("mobile card height", card, { h: 101 }, 1);
  if (card === null || card.w > 390) throw new Error(`card width ${card?.w} exceeds 390`);
  const mobileCopy = await page.evaluate(() => {
    const c = document.querySelector('[data-testid="vmcp-card"]');
    return {
      meta: c?.querySelector('[data-testid="vmcp-card-meta"]')?.textContent?.trim() ?? "",
      text: c?.textContent ?? "",
      scrollWidth: document.documentElement.scrollWidth,
      innerWidth: window.innerWidth,
    };
  });
  if (mobileCopy.meta !== "2 servers · 5 of 8 tools") {
    throw new Error(`mobile card meta: ${JSON.stringify(mobileCopy.meta)}`);
  }
  if (!/Enabled/.test(mobileCopy.text)) throw new Error(`mobile card status missing: ${mobileCopy.text}`);
  if (mobileCopy.scrollWidth > mobileCopy.innerWidth) {
    throw new Error(`horizontal scroll at 390px: ${mobileCopy.scrollWidth} > ${mobileCopy.innerWidth}`);
  }
  console.log("geometry: mobile bar 54, card", JSON.stringify(card), "meta", JSON.stringify(mobileCopy.meta));
  await shot(page, `${outDir}14-page-390.png`);

  // Leave the instance without the geometry fixture's VMCP/servers.
  await page.evaluate(async () => {
    const vmcps = await (await fetch("/api/virtual-mcp", { credentials: "same-origin" })).json();
    for (const v of vmcps) {
      await fetch(`/api/virtual-mcp/${v.id}`, { method: "DELETE", credentials: "same-origin" });
    }
  });

  assertNoPageErrors(errors);
  console.log("virtual-mcp-geometry: drive ok");
} catch (err) {
  console.error(`virtual-mcp-geometry: DRIVE FAILED: ${err?.message ?? err}`);
  process.exitCode = 1;
} finally {
  await browser.close();
}
