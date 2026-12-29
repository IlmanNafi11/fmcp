import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { loginBounceUrl } from "./client.ts";

/**
 * Regression: the 401 bounce used to re-encode the login page itself
 * (`/workspace/login?next=…`) into a longer `next` on every round until
 * the browser rejected the request line with 414 URI Too Long.
 */
describe("loginBounceUrl", () => {
  test("bounces session-expired pages to login keeping the target", () => {
    assert.equal(
      loginBounceUrl("/workspace/servers"),
      "/workspace/login?next=%2Fworkspace%2Fservers",
    );
    assert.equal(
      loginBounceUrl("/workspace"),
      "/workspace/login?next=%2Fworkspace",
    );
  });

  test("never bounces from the login page (loop / 414 guard)", () => {
    assert.equal(loginBounceUrl("/workspace/login"), null);
    assert.equal(loginBounceUrl("/workspace/login/"), null);
    assert.equal(loginBounceUrl("/workspace/login?next=%2F"), null);
    assert.equal(
      loginBounceUrl("/workspace/login?next=%2Fworkspace%2Flogin%3Fnext%3D%252F"),
      null,
    );
  });

  test("similar prefixes are still bounced", () => {
    assert.equal(
      loginBounceUrl("/workspace/login-help"),
      "/workspace/login?next=%2Fworkspace%2Flogin-help",
    );
  });

  test("never bounces from an unauthenticated reset-password page", () => {
    assert.equal(loginBounceUrl("/workspace/reset-password"), null);
    assert.equal(loginBounceUrl("/workspace/reset-password/sent?email=a%40b.c"), null);
    assert.equal(loginBounceUrl("/workspace/reset-password/change?token=tok"), null);
  });

  test("a similar reset-password-looking prefix is still bounced", () => {
    assert.equal(
      loginBounceUrl("/workspace/reset-password-help"),
      "/workspace/login?next=%2Fworkspace%2Freset-password-help",
    );
  });
});
