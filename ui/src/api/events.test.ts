import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { eventsPath } from "./events.ts";

describe("eventsPath", () => {
  test("defaults to limit=100 with no filters", () => {
    assert.equal(eventsPath({}), "/api/events?limit=100");
    assert.equal(eventsPath({ serverId: "", level: "" }), "/api/events?limit=100");
  });

  test("appends server_id and level when set", () => {
    assert.equal(
      eventsPath({ serverId: "srv-1", level: "warn" }),
      "/api/events?limit=100&server_id=srv-1&level=warn",
    );
  });

  test("URL-encodes the server id", () => {
    assert.equal(
      eventsPath({ serverId: "a b&c" }),
      "/api/events?limit=100&server_id=a+b%26c",
    );
  });

  test("honours an explicit limit", () => {
    assert.equal(eventsPath({ limit: 25 }), "/api/events?limit=25");
  });
});
