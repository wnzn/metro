import { expect, test } from "nsh/test";
import { ApiError, loadErrorText } from "./client";

test("load errors: a missing route says the server doesn't support the feature yet", () => {
  const raw = new ApiError("not_found", "GET /v1/library/assets?scope=all failed with HTTP 404: not found", 404);
  expect(loadErrorText(raw, "Documents & Media")).toBe("This server doesn't support Documents & Media yet.");
  // The text a store kept from the same error reads the same.
  expect(loadErrorText(raw.message, "Archive")).toBe("This server doesn't support Archive yet.");
});

test("load errors: no answer says Metro can't reach the server", () => {
  expect(loadErrorText(new ApiError("network", "Cannot reach https://metro.test (refused). Is the server running?"), "Pages"))
    .toBe("Metro can't reach the server.");
  expect(loadErrorText(new ApiError("timeout", "https://metro.test did not answer GET /v1/pages within 30s."), "Pages"))
    .toBe("Metro can't reach the server.");
  expect(loadErrorText("Cannot reach https://metro.test (refused). Is the server running?", "Pages")).toBe("Metro can't reach the server.");
  expect(loadErrorText("https://metro.test did not answer GET /v1/pages within 30s.", "Pages")).toBe("Metro can't reach the server.");
  expect(loadErrorText("The answer to GET /v1/pages was cut off (reset).", "Pages")).toBe("Metro can't reach the server.");
});

test("load errors: otherwise the server's own text, never the method, path and status", () => {
  const busy = new ApiError("http", "GET /v1/schedules failed with HTTP 503: the database is busy", 503);
  expect(loadErrorText(busy, "Scheduled Prompts")).toBe("the database is busy");
  expect(loadErrorText(busy.message, "Scheduled Prompts")).toBe("the database is busy");
  const bare = new ApiError("http", "GET /v1/schedules failed with HTTP 500", 500);
  expect(loadErrorText(bare, "Scheduled Prompts")).toBe("The server returned an error (HTTP 500).");
  expect(loadErrorText(new ApiError("protocol", "GET /v1/pages answered with something that is not JSON.", 200), "Pages"))
    .toBe("The server sent an answer Metro doesn't understand.");
  expect(loadErrorText("GET /v1/runners did not return { runners: [...] }.", "runners"))
    .toBe("The server sent an answer Metro doesn't understand.");
  // Already friendly text passes through.
  expect(loadErrorText(new ApiError("forbidden", "You don't have access to that (HTTP 403).", 403), "Pages"))
    .toBe("You don't have access to that (HTTP 403).");
  expect(loadErrorText(new Error("Couldn't read the Chat's runner."), "Chat runners")).toBe("Couldn't read the Chat's runner.");
  expect(loadErrorText("", "Pages")).toBe("Something went wrong.");
  for (const shown of [loadErrorText(busy, "x"), loadErrorText(bare, "x")]) expect(shown).not.toMatch(/\/v1\/|failed with HTTP/);
});
