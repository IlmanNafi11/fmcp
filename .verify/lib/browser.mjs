#!/usr/bin/env bun
// Shared browser plumbing for the drive scripts: launches omp's bundled
// Chrome for Testing (headless) through puppeteer-core and pins it to
// puppeteer's CDP timeouts, which this Chrome build needs.
//
// Env: VERIFY_CHROME (chrome binary), VERIFY_PUPPETEER (puppeteer-core dir).
import { existsSync } from "node:fs";

const chrome = process.env.VERIFY_CHROME;
const puppeteerDir = process.env.VERIFY_PUPPETEER;
if (!chrome || !existsSync(chrome)) {
  console.error(`browser: chrome binary not found (VERIFY_CHROME=${chrome ?? "unset"})`);
  process.exit(1);
}
if (!puppeteerDir || !existsSync(puppeteerDir)) {
  console.error(`browser: puppeteer-core not found (VERIFY_PUPPETEER=${puppeteerDir ?? "unset"})`);
  process.exit(1);
}
const { default: puppeteer } = await import(
  `${puppeteerDir}/lib/puppeteer/puppeteer-core.js`
);

export async function launch() {
  return puppeteer.launch({
    executablePath: chrome,
    headless: true,
    args: ["--no-sandbox", "--disable-dev-shm-usage"],
  });
}

/**
 * A page with failures collected into `errors`: uncaught JS errors, and
 * HTTP responses >= 400 with their URL (the console's generic
 * "Failed to load resource" line carries no URL, so it is not used).
 * `errors.expected(url, status)` declares a response the drive tolerates
 * (e.g. the pre-login 401 on /api/me, a 404 for favicon.ico).
 */
export async function newPage(browser) {
  const page = await browser.newPage();
  await page.setViewport({ width: 1280, height: 900 });
  const errors = [];
  const expectations = [];
  // A response the drive deliberately provokes (e.g. the 401 after
  // revoking a key): expectError("/mcp", 401) before making the request.
  errors.expectError = (urlSuffix, status) => expectations.push({ urlSuffix, status });
  const alwaysExpected = (url, status) =>
    (url.endsWith("/favicon.ico") && status === 404) ||
    (url.endsWith("/api/me") && status === 401);
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("response", (r) => {
    const url = r.url();
    const status = r.status();
    if (status < 400 || alwaysExpected(url, status)) return;
    const i = expectations.findIndex((x) => url.endsWith(x.urlSuffix) && x.status === status);
    if (i >= 0) {
      expectations.splice(i, 1);
      return;
    }
    errors.push(`HTTP ${status} ${url}`);
  });
  return { page, errors };
}

/** Fail the drive if the page logged errors. */
export function assertNoPageErrors(errors) {
  const real = errors;
  if (real.length > 0) {
    console.error(`browser: page errors:\n${real.join("\n")}`);
    process.exit(1);
  }
}

export async function shot(page, path) {
  await page.screenshot({ path, fullPage: false });
  console.log(`evidence: ${path}`);
}

/** Click a [data-testid=x] and wait for it. */
export async function clickTestId(page, id, opts = {}) {
  const sel = `[data-testid="${id}"]`;
  const timeout = opts.timeout ?? 15000;
  await page.waitForSelector(sel, { visible: true, timeout });
  // A closing dialog's overlay keeps intercepting pointer events while it
  // fades out, so a single hit test can pass and the click still lands on
  // the overlay. Require the element to be the hit target for a stable
  // settling window (~300 ms) before clicking.
  await page.waitForFunction(async (s) => {
    const el = document.querySelector(s);
    if (!el) return false;
    const hit = () => {
      const r = el.getBoundingClientRect();
      const h = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
      return h !== null && (h === el || el.contains(h));
    };
    if (!hit()) return false;
    await new Promise((r) => setTimeout(r, 300));
    return hit();
  }, { timeout, polling: 100 }, sel);
  await page.click(sel);
}

export async function fillTestId(page, id, value) {
  const sel = `[data-testid="${id}"]`;
  await page.waitForSelector(sel, { visible: true });
  await page.$eval(sel, (el) => el.scrollIntoView({ block: "center" }));
  // Per-char page.type can silently drop keystrokes while the page is
  // busy (a 2026-12-21 drive lost the tail of a long command and the
  // form then created a server that could never connect). Set the value
  // the way a paste does — native setter + one input event — and read
  // it back so a lost character fails the drive loudly instead.
  await page.$eval(
    sel,
    (el, v) => {
      const proto = el instanceof HTMLTextAreaElement
        ? HTMLTextAreaElement.prototype
        : HTMLInputElement.prototype;
      Object.getOwnPropertyDescriptor(proto, "value").set.call(el, v);
      el.dispatchEvent(new Event("input", { bubbles: true }));
    },
    value,
  );
  const got = await page.$eval(sel, (el) => el.value);
  if (got !== value) throw new Error(`fill ${id}: value did not stick (${JSON.stringify(got)})`);
}

export async function textOf(page, id) {
  return page.$eval(`[data-testid="${id}"]`, (el) => el.textContent?.trim() ?? "");
}

export async function waitTestId(page, id, timeout = 15000) {
  await page.waitForSelector(`[data-testid="${id}"]`, { visible: true, timeout });
}

/** Pick an option in a Radix Select opened from `triggerTestId` by label. */
export async function selectOption(page, triggerTestId, optionText) {
  await clickTestId(page, triggerTestId);
  const option = await page.waitForSelector(`[role="option"]`, { visible: true });
  const handles = await page.$$(`[role="option"]`);
  for (const h of handles) {
    const text = (await h.evaluate((el) => el.textContent ?? "")).trim();
    if (text.includes(optionText)) {
      await h.click();
      return;
    }
  }
  await option.dispose();
  throw new Error(`selectOption: no option containing ${JSON.stringify(optionText)}`);
}

export async function login(page, base, email, password) {
  await page.goto(`${base}/workspace/login`, { waitUntil: "networkidle0" });
  await page.waitForSelector('[data-testid="login-email-input"]');
  await page.type('[data-testid="login-email-input"]', email);
  await page.type('[data-testid="login-password-input"]', password);
  await Promise.all([
    page.waitForFunction(() => !location.pathname.endsWith("/login"), { timeout: 15000 }),
    page.click('[data-testid="login-submit-button"]'),
  ]);
}
