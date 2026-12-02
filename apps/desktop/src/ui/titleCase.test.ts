// D4: Settings labels are Title Case. These cases pin the rule; the scan of the
// Settings sources is `node --experimental-strip-types dev/check-settings-labels.mjs`
// (the headless test host has no filesystem).
import { expect, test } from "nsh/test";
import { isTitleCase, titleCase } from "./titleCase";

test("Title Case keeps short words lowercase unless first, and product terms as spelled", () => {
  expect(titleCase("color scheme")).toBe("Color Scheme");
  expect(titleCase("allow notifications")).toBe("Allow Notifications");
  expect(titleCase("agent browser")).toBe("Agent Browser");
  expect(titleCase("the model sees")).toBe("The Model Sees");
  expect(titleCase("what the model sees")).toBe("What the Model Sees");
  expect(titleCase("mentions and replies")).toBe("Mentions and Replies");
  expect(titleCase("Save Routing & Search")).toBe("Save Routing & Search");
  expect(titleCase("use-case routing")).toBe("Use-Case Routing");
  expect(titleCase("add MCP server")).toBe("Add MCP Server");
  expect(titleCase("Metro in Chat")).toBe("Metro in Chat");
  expect(titleCase("Decisions Connection")).toBe("Decisions Connection");
  expect(titleCase("custom endpoint (server)")).toBe("Custom Endpoint (Server)");
  expect(titleCase("Change Picture…")).toBe("Change Picture…");
  expect(titleCase("Release Notes on GitHub")).toBe("Release Notes on GitHub");
  expect(isTitleCase("Color Scheme")).toBe(true);
  expect(isTitleCase("Color scheme")).toBe(false);
  expect(titleCase(titleCase("turn on local tools"))).toBe("Turn on Local Tools");
});

