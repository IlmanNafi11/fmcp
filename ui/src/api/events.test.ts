import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { eventsPath } from "./events.ts";

describe("eventsPath", () => {
  test("defaults to limit=100 with no filters", () => {
    assert.equal(eventsPath({}), "/api/events?limit=100");
    assert.equal(
      eventsPath({ level: "", source: "", accountId: "", virtualKeyId: "" }),
      "/api/events?limit=100",
    );
  });

  test("appends level, source, account_id and virtual_key_id when set", () => {
    assert.equal(
      eventsPath({
        level: "warn",
        source: "server:srv-1",
        accountId: "acct-1",
        virtualKeyId: "key-1",
      }),
      "/api/events?limit=100&level=warn&source=server%3Asrv-1&virtual_key_id=key-1&account_id=acct-1",
    );
  });

  test("accepts the debug level and day parameter", () => {
    assert.equal(
      eventsPath({ level: "debug", day: "2026-12-25" }),
      "/api/events?limit=100&level=debug&day=2026-12-25",
    );
  });

  test("URL-encodes source, account and virtual key ids", () => {
    assert.equal(
      eventsPath({ source: "server:a b&c", accountId: "acct 1", virtualKeyId: "k 1" }),
      "/api/events?limit=100&source=server%3Aa+b%26c&virtual_key_id=k+1&account_id=acct+1",
    );
  });

  test("honours an explicit limit", () => {
    assert.equal(eventsPath({ limit: 25 }), "/api/events?limit=25");
  });
});
