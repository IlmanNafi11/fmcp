#!/usr/bin/env bun
// Drive: Servers page (see .verify/features/servers.md).
//  1. add a STDIO server through the form, it reaches `connected`
//  2. open its Tools dialog and see the upstream's `echo` tool
//  3. Disconnect account on an api_key server: confirm dialog copy,
//     then the stored API key value is gone (dropped locally)
// Evidence: .verify/evidence/servers/*.png
//
// Env: BASE, VERIFY_CHROME, VERIFY_PUPPETEER, ECHO_BIN (stdio echo binary).
import { mkdirSync } from "node:fs";
import {
  launch, newPage, login, shot, assertNoPageErrors, clickTestId, fillTestId,
  waitTestId,
} from "../lib/browser.mjs";

const base = process.env.BASE;
const echoBin = process.env.ECHO_BIN;
const outDir = new URL("../evidence/servers/", import.meta.url).pathname;
mkdirSync(outDir, { recursive: true });

const browser = await launch();
const { page, errors } = await newPage(browser);
const rowFor = (name) =>
  page.evaluate((n) => [...document.querySelectorAll("tr")]
    .find((r) => r.querySelector('[data-testid="server-row-name"]')?.textContent === n)?.textContent ?? "",
  name);
const actionsIdFor = (name) =>
  page.evaluate((n) => {
    const btn = [...document.querySelectorAll('[data-testid^="server-actions-"]')]
      .find((b) => b.closest("tr")?.textContent?.includes(n));
    return btn?.getAttribute("data-testid")?.replace("server-actions-", "");
  }, name);

try {
  await login(page, base, "verify-admin@example.invalid", "verify-password-1234");
  await clickTestId(page, "layout-nav-servers");
  await page.waitForFunction(() => location.pathname === "/workspace/servers");
  await waitTestId(page, "servers-table");

  // Fixture reset: delete a leftover `ui-echo` from an earlier attempt.
  await page.evaluate(async () => {
    const all = await (await fetch("/api/mcp-servers", { credentials: "same-origin" })).json();
    for (const s of all.filter((x) => x.slug === "ui-echo")) {
      await fetch(`/api/mcp-servers/${s.id}`, { method: "DELETE", credentials: "same-origin" });
    }
  });
  await page.reload({ waitUntil: "networkidle0" });
  await waitTestId(page, "servers-table");

  // --- 1. add a STDIO server through the UI form --------------------
  await clickTestId(page, "servers-add");
  await waitTestId(page, "server-form-modal-panel");
  await fillTestId(page, "server-form-slug", "ui-echo");
  await fillTestId(page, "server-form-name", "UI Echo");
  // Transport is the spec's segmented radiogroup, not a Select menu.
  await clickTestId(page, "server-form-transport-stdio");
  await fillTestId(page, "server-form-command", echoBin);
  await shot(page, `${outDir}01-add-server-form.png`);
  await clickTestId(page, "server-form-submit");
  await page.waitForFunction(
    () => !document.querySelector('[data-testid="server-form-modal-panel"]'),
    { timeout: 15000 },
  );
  await page.waitForFunction(
    () => [...document.querySelectorAll("tr")].some((r) =>
      r.querySelector('[data-testid="server-row-name"]')?.textContent === "UI Echo" &&
      /connected/i.test(r.textContent ?? "")),
    { timeout: 20000 },
  );
  console.log("servers: UI Echo row is connected:", /connected/i.test(await rowFor("UI Echo")));

  // --- 2. Tools dialog lists the upstream tool -----------------------
  const echoId = await actionsIdFor("UI Echo");
  await clickTestId(page, `server-actions-${echoId}`);
  await clickTestId(page, "server-tools");
  await waitTestId(page, "server-tools-list");
  const tools = await page.$$eval('[data-testid="server-tools-list"] li', (els) => els.map((e) => e.textContent));
  console.log("servers: tools listed:", JSON.stringify(tools));
  if (!tools.some((t) => t.includes("echo"))) throw new Error("echo tool missing from Tools dialog");
  await shot(page, `${outDir}02-tools-dialog.png`);
  await page.keyboard.press("Escape");
  await page.waitForFunction(
    () => !document.querySelector('[data-testid="server-tools-list"]') &&
      !document.querySelector('[role="menu"]'),
  );

  // --- 3. Disconnect account on the api_key server -------------------
  const discId = await actionsIdFor("Disc");
  if (!discId) throw new Error("Disc server row missing (api.sh must have seeded it)");
  await clickTestId(page, `server-actions-${discId}`);
  await clickTestId(page, "server-disconnect");
  await waitTestId(page, "server-disconnect-confirm");
  const copy = await page.evaluate(() => document.querySelector('[role="alertdialog"]')?.textContent ?? "");
  if (!/removed locally/.test(copy) || !/not signed out at the provider/.test(copy)) {
    throw new Error(`disconnect copy must state local removal and no provider sign-out: ${copy}`);
  }
  await shot(page, `${outDir}03-disconnect-confirm.png`);
  await clickTestId(page, "server-disconnect-confirm");
  await page.waitForFunction(
    () => !document.querySelector('[data-testid="server-disconnect-confirm"]'),
    { timeout: 15000 },
  );
  // The UI cannot show the secret, so the side effect is checked over
  // the API in the logged-in page context: has_api_key flips to false
  // while the stored header names survive.
  const after = await page.evaluate(async () => {
    const res = await fetch("/api/mcp-servers", { credentials: "same-origin" });
    const all = await res.json();
    return all.find((s) => s.name === "Disc");
  });
  console.log("servers: Disc auth after disconnect:", JSON.stringify(after?.auth));
  if (after?.auth?.has_api_key !== false) throw new Error("API key value was not cleared");
  if (!after?.auth?.header_names?.includes("X-Tenant")) throw new Error("stored headers must survive");
  console.log("servers: Disc row after disconnect:", JSON.stringify(await rowFor("Disc")));
  await shot(page, `${outDir}04-after-disconnect.png`);

  assertNoPageErrors(errors);
  console.log("servers: drive ok");
} catch (err) {
  console.error(`servers: DRIVE FAILED: ${err?.message ?? err}`);
  process.exitCode = 1;
} finally {
  await browser.close();
}
