#!/usr/bin/env bun
// U19 evidence capture: screenshots + element boxes of the console pages'
// top bar, empty state and no-match state at 1440x900 and 390x844, plus the
// Servers catalog dialog, so a before/after refactor can be diffed
// pixel-for-pixel (see .verify/helpers/u19-diff.py and
// .verify/evidence/audit-u19/diff.txt).
//
// Env: BASE, VERIFY_CHROME, VERIFY_PUPPETEER, CAPTURE_DIR.
import { mkdirSync, writeFileSync } from "node:fs";
import {
  launch, newPage, login, shot, assertNoPageErrors, clickTestId, waitTestId,
} from "../lib/browser.mjs";

const base = process.env.BASE;
const outDir = process.env.CAPTURE_DIR;
if (!outDir) throw new Error("CAPTURE_DIR unset");
mkdirSync(outDir, { recursive: true });

const EMAIL = "verify-admin@example.invalid";
const PASSWORD = "verify-password-1234";

const PAGES = [
  ["servers", "/workspace/servers"],
  ["virtual-mcp", "/workspace/virtual-mcp"],
  ["virtual-keys", "/workspace/virtual-keys"],
  ["logs", "/workspace/logs"],
  ["dashboard", "/workspace"],
];

/** The Servers catalog dialog's search field, measured after opening it. */
const CATALOG_SELECTOR = '[data-testid="catalog-search"]';

// Elements measured on every page/breakpoint: testid -> selector.
const SELECTORS = [
  ["top-bar", '[data-testid$="-top-bar"], header'],
  ["title", 'h1'],
  ["search", 'input[type="search"]'],
  ["empty", '[data-testid$="-empty"]'],
  ["no-match", '[data-testid$="-no-match"]'],
  ["tile", '[data-testid$="-empty"] > div:first-child, [data-testid$="-no-match"] > div:first-child'],
  ["empty-title", '[data-testid$="-empty"] h2, [data-testid$="-no-match"] h2, [data-testid$="-no-match"] p'],
  ["empty-body", '[data-testid$="-empty"] p, [data-testid$="-no-match"] p[data-testid$="-description"]'],
  ["empty-action", '[data-testid$="-empty-add"], [data-testid$="-no-match-clear"]'],
  ["empty-hint", '[data-testid$="-empty"] > p:last-child'],
  ["panel-header", '[data-testid$="-panel-header"]'],
];

/** Rounded box + className + text of the first match, or null. */
const measure = (page, selector) =>
  page.evaluate((s) => {
    const el = document.querySelector(s);
    if (!el) return null;
    const r = el.getBoundingClientRect();
    return {
      x: Math.round(r.x),
      y: Math.round(r.y),
      w: Math.round(r.width),
      h: Math.round(r.height),
      tag: el.tagName.toLowerCase(),
      cls: el.className,
      text: (el.textContent ?? "").trim().slice(0, 160),
    };
  }, selector);

const settle = () => new Promise((r) => setTimeout(r, 400));

/** Wait for every running animation inside `selector` (dialog entrance etc.). */
const settleAnimations = (selector) =>
  page.evaluate((s) => {
    const el = document.querySelector(s);
    if (el === null || typeof el.getAnimations !== "function") return;
    return Promise.all(el.getAnimations({ subtree: true }).map((a) => a.finished.catch(() => {})));
  }, selector);

const browser = await launch();
const { page, errors } = await newPage(browser);
await login(page, base, EMAIL, PASSWORD);

const results = {};

for (const [width, height, tag] of [
  [1440, 900, "1440"],
  [390, 844, "390"],
]) {
  await page.setViewport({ width, height });
  for (const [name, path] of PAGES) {
    await page.goto(`${base}${path}`, { waitUntil: "networkidle0" });
    await settle();
    const state = {};
    for (const [key, sel] of SELECTORS) state[key] = await measure(page, sel);
    results[`${name}-${tag}-empty`] = state;
    await shot(page, `${outDir}/${name}-${tag}-empty.png`);

    if (name === "servers") {
      await clickTestId(page, width === 390 ? "servers-catalogs-mobile" : "servers-add-from-catalog");
      await waitTestId(page, "catalog-modal-panel");
      await settleAnimations('[data-testid="catalog-modal-panel"]');
      await settle();
      const dialog = { search: await measure(page, CATALOG_SELECTOR) };
      results[`${name}-${tag}-catalog`] = dialog;
      await shot(page, `${outDir}/${name}-${tag}-catalog.png`);
      await page.keyboard.press("Escape");
      await settle();
      await page.goto(`${base}${path}`, { waitUntil: "networkidle0" });
      await settle();
    }

    // No-match state: type a string nothing matches into the page search
    // (the search is hidden at 390px, so no-match is desktop-only there).
    const searchVisible = state.search !== null;
    if (searchVisible && width === 1440) {
      await page.click('input[type="search"]');
      await page.type('input[type="search"]', "zzzz-no-such-row");
      await settle();
      const noMatch = {};
      for (const [key, sel] of SELECTORS) noMatch[key] = await measure(page, sel);
      results[`${name}-${tag}-nomatch`] = noMatch;
      await shot(page, `${outDir}/${name}-${tag}-nomatch.png`);
    }
  }
}

writeFileSync(`${outDir}/boxes.json`, JSON.stringify(results, null, 2));
assertNoPageErrors(errors);
await browser.close();
console.log(`capture: ${Object.keys(results).length} states in ${outDir}`);
