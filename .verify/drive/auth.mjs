#!/usr/bin/env bun
// Drive: admin auth screens (see .verify/features/admin-auth.md).
//  0. the reset flow is reachable WITHOUT a session (the 401 bounce must
//     not steal it — a stale-token user has no session by definition)
//  1. login screen matches the Straye artboard: 512px glass column at
//     1440x900, 48px logo tile, 48px inputs, no Google row when the
//     server reports `{"google":false}` (the default harness config)
//  2. a wrong password is rejected inline; the right one lands on /workspace
//  3. reset email step posts and moves to the sent step, which echoes the
//     address in the mono chip and disables resend with a countdown
//  4. change step: the two eye toggles act independently, a mismatch and a
//     weak password are caught before any request, and a stale token
//     returns to the email step with a notice
//  5. the same screens at 390x844: full-width column, 24px gutters, no
//     horizontal overflow
// Evidence: .verify/evidence/auth/*.png
//
// Env: BASE, VERIFY_CHROME, VERIFY_PUPPETEER.
//      EXPECT_GOOGLE=1 additionally asserts the Google row is present and
//      links to /api/auth/google/start (launch the instance with
//      FMCP_GOOGLE_CLIENT_ID + FMCP_GOOGLE_CLIENT_SECRET +
//      FMCP_PUBLIC_BASE_URL, see the feature file).
import { mkdirSync } from "node:fs";
import {
  launch, newPage, shot, assertNoPageErrors, clickTestId, fillTestId,
  textOf, waitTestId,
} from "../lib/browser.mjs";

const base = process.env.BASE;
const expectGoogle = process.env.EXPECT_GOOGLE === "1";
const EMAIL = "verify-admin@example.invalid";
const PASSWORD = "verify-password-1234";
const outDir = new URL("../evidence/auth/", import.meta.url).pathname;
mkdirSync(outDir, { recursive: true });

const browser = await launch();
const { page, errors } = await newPage(browser);

/** Geometry of the named element, in CSS px, rounded. */
function box(sel) {
  return page.$eval(sel, (el) => {
    const r = el.getBoundingClientRect();
    const cs = getComputedStyle(el);
    return {
      x: Math.round(r.x),
      y: Math.round(r.y),
      w: Math.round(r.width),
      h: Math.round(r.height),
      radius: cs.borderRadius,
    };
  });
}

/** Fail the drive with a readable diff when a measured value drifts. */
function near(actual, expected, what, tolerance = 1) {
  if (Math.abs(actual - expected) > tolerance) {
    throw new Error(`${what}: expected ~${expected}, measured ${actual}`);
  }
}

function check(ok, what) {
  if (!ok) throw new Error(what);
}

try {
  // --- 0. reset flow is public ---------------------------------------
  await page.goto(`${base}/workspace/reset-password`, { waitUntil: "networkidle0" });
  await waitTestId(page, "reset-email-input");
  const landed = new URL(page.url()).pathname;
  check(
    landed === "/workspace/reset-password",
    `unauthenticated reset page bounced to ${landed} (must stay on /workspace/reset-password)`,
  );
  console.log("auth: reset page reachable without a session");

  // --- 1. login screen geometry (1440x900) ---------------------------
  await page.setViewport({ width: 1440, height: 900 });
  await page.goto(`${base}/workspace/login`, { waitUntil: "networkidle0" });
  await waitTestId(page, "login-email-input");

  const column = await box(".auth-column");
  const logo = await box(".auth-logo");
  const emailInput = await box('[data-testid="login-email-input"]');
  near(column.w, 512, "desktop column width");
  near(logo.w, 48, "desktop logo tile width");
  near(logo.h, 48, "desktop logo tile height");
  near(emailInput.h, 48, "desktop input height");
  check(/16px$/.test(emailInput.radius), `desktop input radius: ${emailInput.radius}`);

  const title = await page.$eval("h1", (el) => el.textContent?.trim());
  check(title === "Log in to Design Portal", `login title: ${JSON.stringify(title)}`);
  const backdrop = await page.$eval(".auth-backdrop", (el) => getComputedStyle(el).backgroundImage);
  check(/backdrop-login/.test(backdrop), `backdrop image not applied: ${backdrop}`);

  if (expectGoogle) {
    const href = await page.$eval('[data-testid="login-google-button"]', (el) => el.getAttribute("href"));
    check(
      href?.startsWith("/api/auth/google/start"),
      `Google button href: ${JSON.stringify(href)}`,
    );
    console.log("auth: Google row present, href", href);
  } else {
    check(
      (await page.$('[data-testid="login-google-button"]')) === null,
      "Google row must be hidden while /api/auth/providers reports google:false",
    );
  }
  await shot(page, `${outDir}01-login-desktop-1440x900.png`);

  // --- 1b. visibility toggle -----------------------------------------
  const pw = '[data-testid="login-password-input"]';
  check((await page.$eval(pw, (el) => el.type)) === "password", "password input must start masked");
  await clickTestId(page, "login-password-toggle");
  check((await page.$eval(pw, (el) => el.type)) === "text", "toggle must reveal the password");
  check(
    (await page.$eval('[data-testid="login-password-toggle"]', (el) => el.getAttribute("aria-pressed"))) === "true",
    "toggle must report aria-pressed=true when revealed",
  );
  await clickTestId(page, "login-password-toggle");
  check((await page.$eval(pw, (el) => el.type)) === "password", "second toggle must re-mask");

  // --- 2. wrong password is rejected inline --------------------------
  errors.expectError("/api/login", 401);
  await fillTestId(page, "login-email-input", EMAIL);
  await fillTestId(page, "login-password-input", "definitely-not-the-password");
  await clickTestId(page, "login-submit-button");
  await waitTestId(page, "login-error");
  check(
    (await page.$eval('[data-testid="login-error"]', (el) => el.getAttribute("role"))) === "alert",
    "login error must be role=alert",
  );
  check(
    new URL(page.url()).pathname === "/workspace/login",
    "a rejected login must stay on the login page",
  );
  await shot(page, `${outDir}02-login-rejected.png`);

  // --- 3. the right password lands on the dashboard ------------------
  await fillTestId(page, "login-password-input", PASSWORD);
  await clickTestId(page, "login-submit-button");
  await page.waitForFunction(
    () => !location.pathname.endsWith("/login"),
    { timeout: 15000 },
  );
  const me = await page.evaluate(async () =>
    (await fetch("/api/me", { credentials: "same-origin" })).json(),
  );
  check(me?.email === EMAIL, `/api/me after login: ${JSON.stringify(me)}`);
  console.log("auth: logged in as", me.email);
  await shot(page, `${outDir}03-after-login.png`);

  // --- 4. reset: email step -> sent step -----------------------------
  await page.goto(`${base}/workspace/reset-password`, { waitUntil: "networkidle0" });
  await waitTestId(page, "reset-email-input");
  const resetTitle = await page.$eval("h1", (el) => el.textContent?.trim());
  check(resetTitle === "Reset your password", `reset email title: ${JSON.stringify(resetTitle)}`);
  await fillTestId(page, "reset-email-input", EMAIL);
  await shot(page, `${outDir}04-reset-email.png`);
  await clickTestId(page, "reset-send-button");
  await waitTestId(page, "reset-resend-button");

  const chip = await textOf(page, "reset-sent-address");
  check(chip === EMAIL, `sent step chip: ${JSON.stringify(chip)}`);
  const chipBox = await box('[data-testid="reset-sent-address"]');
  near(chipBox.h, 40, "sent chip height");
  const resend = await page.$eval('[data-testid="reset-resend-button"]', (el) => ({
    disabled: el.disabled,
    text: el.textContent?.trim() ?? "",
  }));
  check(resend.disabled, "resend must be disabled while the cooldown runs");
  check(/^Resend in \d+s$/.test(resend.text), `resend label: ${JSON.stringify(resend.text)}`);
  console.log("auth: sent step chip + resend", JSON.stringify(resend));
  await shot(page, `${outDir}05-reset-sent.png`);

  // The footer returns to step 1 with the address already filled.
  const back = await page.$eval(".auth-footer a", (el) => el.getAttribute("href"));
  check(
    back === `/workspace/reset-password?email=${encodeURIComponent(EMAIL)}`,
    `use-a-different-email link: ${JSON.stringify(back)}`,
  );

  // --- 5. reset: change step -----------------------------------------
  await page.goto(`${base}/workspace/reset-password/change?token=stale-token`, {
    waitUntil: "networkidle0",
  });
  await waitTestId(page, "reset-password-input");
  // fillTestId takes a bare id; box/$eval take a full selector.
  const FIRST_ID = "reset-password-input";
  const SECOND_ID = "reset-confirm-password-input";
  const first = `[data-testid="${FIRST_ID}"]`;
  const second = `[data-testid="${SECOND_ID}"]`;

  // Independent toggles: revealing one must not reveal the other.
  await clickTestId(page, "reset-password-toggle");
  check((await page.$eval(first, (el) => el.type)) === "text", "first toggle must reveal its own field");
  check(
    (await page.$eval(second, (el) => el.type)) === "password",
    "revealing the first field must not reveal the re-type field",
  );
  await shot(page, `${outDir}06-reset-change-revealed.png`);

  // A mismatch is caught client-side, on the re-type field, and nothing moves.
  await fillTestId(page, FIRST_ID, "correct-horse-1!");
  await fillTestId(page, SECOND_ID, "correct-horse-2!");
  const firstY = (await box(first)).y;
  await clickTestId(page, "reset-update-button");
  await page.waitForFunction(
    (sel) => document.querySelector(sel)?.textContent === "Passwords do not match.",
    { timeout: 5000 },
    '[data-testid="reset-confirm-help"]',
  );
  near((await box(first)).y, firstY, "change step layout while an error shows");
  check(
    (await page.$eval(second, (el) => el.value)) === "correct-horse-2!",
    "a mismatch must not clear the typed value",
  );

  // A weak password is caught before the request too.
  await fillTestId(page, FIRST_ID, "short-1!");
  await fillTestId(page, SECOND_ID, "short-1!");
  await clickTestId(page, "reset-update-button");
  await page.waitForFunction(
    (sel) => document.querySelector(sel)?.textContent === "Use at least 12 characters.",
    { timeout: 5000 },
    '[data-testid="reset-password-help"]',
  );
  await shot(page, `${outDir}07-reset-change-error.png`);

  // A stale token reaches the server and returns to step 1 with a notice.
  errors.expectError("/api/password-reset/confirm", 400);
  await fillTestId(page, FIRST_ID, "correct-horse-1!");
  await fillTestId(page, SECOND_ID, "correct-horse-1!");
  await clickTestId(page, "reset-update-button");
  await waitTestId(page, "reset-email-form");
  const notice = await textOf(page, "reset-notice");
  check(
    notice === "That reset link has expired. Request a new one.",
    `expired-token notice: ${JSON.stringify(notice)}`,
  );
  console.log("auth: stale token ->", notice);
  await shot(page, `${outDir}08-reset-expired-notice.png`);

  // --- 6. the same screens on a phone (390x844) ----------------------
  await page.setViewport({ width: 390, height: 844 });
  await page.goto(`${base}/workspace/login`, { waitUntil: "networkidle0" });
  await waitTestId(page, "login-email-input");
  const mColumn = await box(".auth-column");
  const mInput = await box('[data-testid="login-email-input"]');
  near(mColumn.w, 390, "mobile column width");
  near(mInput.x, 24, "mobile input left gutter");
  near(mInput.w, 342, "mobile input width (390 - 2x24)");
  check(
    !(await page.evaluate(() => document.documentElement.scrollWidth > document.documentElement.clientWidth)),
    "login must not scroll horizontally at 390px",
  );
  await shot(page, `${outDir}09-login-mobile-390x844.png`);

  await page.goto(`${base}/workspace/reset-password`, { waitUntil: "networkidle0" });
  await waitTestId(page, "reset-email-input");
  check(
    !(await page.evaluate(() => document.documentElement.scrollWidth > document.documentElement.clientWidth)),
    "reset step must not scroll horizontally at 390px",
  );
  await shot(page, `${outDir}10-reset-email-mobile-390x844.png`);

  assertNoPageErrors(errors);
  console.log("auth: drive ok");
} catch (err) {
  console.error(`auth: DRIVE FAILED: ${err?.message ?? err}`);
  process.exitCode = 1;
} finally {
  await browser.close();
}
