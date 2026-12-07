// The inspector's size and the agent browser's approval card: a width
// limited by the window, never by a fixed widest; the Web tab's Expand and
// Restore (saved on this device, keyboard reachable, the composer and the
// browser's tabs kept); the card's full origin and its three answers. Real
// NSH engine, fake server.

import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import { BASE, TOKENS, world } from "../../../test/fakeServer";
import { launched } from "../../../test/launched";
import { inspectorPanel } from "../../ui/panels";
import { originChunks } from "../../ui/inspector";

async function signIn(fixture: string, opts: { width?: number; storage?: Record<string, string> } = {}): Promise<App> {
  const f = world();
  const app = await open(fixture, { modules: launched(), network: f.network as any, platform: "linux",
    width: opts.width ?? 1300, height: 860, storage: opts.storage, localeSettings: { timeZone: "UTC", hourCycle: "h23" } });
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitFor("id:chat-view");
  return app;
}

async function webTab(app: App) {
  if (!app.shows("id:inspector")) await app.press("id:inspector-toggle");
  await app.waitFor("id:inspector");
  if (app.shows("id:inspector-tab:web")) await app.press("id:inspector-tab:web");
  else { await app.press("id:inspector-tabs-more"); await app.press("id:inspector-tabs-more:web"); }
  await app.waitFor("id:inspector-web");
}

const LONG = "https://preview-1234567890.feature-branch-with-a-long-name.staging.example-company.test:8443";

// ---------------------------------------------------------------- pure parts

test("the drawn width follows the room the window has; the chosen width comes back when there is room again", () => {
  inspectorPanel.setLimit(1000);
  inspectorPanel.setWidth(5000, false);
  expect(inspectorPanel.width()).toBe(1000);
  expect(inspectorPanel.max()).toBe(1000);
  // A narrower window draws it narrower, and never below its narrowest.
  inspectorPanel.setLimit(700);
  expect(inspectorPanel.width()).toBe(700);
  inspectorPanel.setLimit(100);
  expect(inspectorPanel.width()).toBe(320);
  expect(inspectorPanel.max()).toBe(320);
  inspectorPanel.setLimit(1600);
  expect(inspectorPanel.width()).toBe(1000);
  // No fixed widest: with no limit yet, the widest is finite (what it is now).
  inspectorPanel.setLimit(Number.POSITIVE_INFINITY);
  expect(Number.isFinite(inspectorPanel.max())).toBe(true);
  inspectorPanel.setLimit(4000);
  inspectorPanel.setWidth(3000, false);
  expect(inspectorPanel.width()).toBe(3000);
  inspectorPanel.resetWidth();
  expect(inspectorPanel.width()).toBe(392);
});

test("an origin wraps in pieces that join back to it exactly, none of them long", () => {
  for (const o of [LONG, "http://localhost:5173", "http://[fd00::1]:8080", "https://a.b", "https://" + "x".repeat(63) + ".test"]) {
    const chunks = originChunks(o);
    expect(chunks.join("")).toBe(o);
    expect(chunks.every(c => c.length > 0 && c.length <= 14)).toBe(true);
  }
  expect(originChunks("http://localhost:5173")).toEqual(["http://", "localhost:", "5173"]);
});

// ---------------------------------------------------------------- Expand and Restore

test("Expand covers the transcript with the browser, keeps the composer and the tab, is saved, and Restore uncovers it", async () => {
  const app = await signIn("./BrowserProbe.fixture.tsx");
  await app.press("id:space:acme");
  await app.waitFor("text:hello from bob in acme");
  await webTab(app);
  // The list can expand too; the browser keeps the same control.
  await app.waitFor("id:inspector-expand");
  await app.type("id:web-address-new", "http://127.0.0.1:3000/");
  await app.submit("id:web-address-new");
  await app.waitFor("id:web-browser-layer");
  expect(app.shows("id:resize-inspector")).toBe(true);

  await app.press("id:inspector-expand");
  await app.waitFor("id:inspector-restore");
  await app.waitFor("text:hello from bob in acme", { state: "gone" });
  expect(app.shows("id:composer")).toBe(true);
  expect(app.shows("id:inspector")).toBe(true);
  // Filling the area, it has no edge to drag.
  expect(app.shows("id:resize-inspector")).toBe(false);
  expect(app.storage()["metro.layout.inspector.expanded"]).toBe("on");
  // The same tab and page, not a new one.
  expect(app.value("id:web-browser-url")).toBe("http://127.0.0.1:3000/");
  expect(app.count("label:Close 127.0.0.1:3000")).toBe(1);

  // Another tab shows at the normal size; the Web tab expands again.
  await app.press("id:inspector-tab:context");
  await app.waitFor("text:hello from bob in acme");
  await app.press("id:inspector-tab:web");
  await app.waitFor("text:hello from bob in acme", { state: "gone" });

  // Minimizing uncovers the transcript; reopening keeps the saved choice.
  await app.keyboard.press("escape");
  await app.waitFor("id:inspector-strip");
  await app.waitFor("text:hello from bob in acme");
  await app.press("id:inspector-toggle");
  await app.waitFor("id:inspector-restore");
  await app.waitFor("text:hello from bob in acme", { state: "gone" });

  await app.press("id:inspector-restore");
  await app.waitFor("id:inspector-expand");
  await app.waitFor("text:hello from bob in acme");
  expect(app.storage()["metro.layout.inspector.expanded"]).toBe("off");
  expect(app.value("id:web-browser-url")).toBe("http://127.0.0.1:3000/");
  expect(app.count("label:Close 127.0.0.1:3000")).toBe(1);
  expect(app.shows("id:resize-inspector")).toBe(true);
});

test("a saved Expand comes back; a window too narrow to float the inspector has no Expand (the sheet already fills)", async () => {
  const app = await signIn("./BrowserProbe.fixture.tsx", { storage: { "metro.layout.inspector.expanded": "on" } });
  await app.press("id:space:acme");
  await app.waitFor("text:hello from bob in acme");
  await webTab(app);
  await app.waitFor("id:inspector-restore");
  await app.waitFor("text:hello from bob in acme", { state: "gone" });

  await app.setViewport(900, 860);
  await app.waitFor("id:inspector-strip");
  await app.waitFor("text:hello from bob in acme");
  await app.press("id:inspector-toggle");
  await app.waitFor("id:inspector-sheet");
  expect(app.shows("id:inspector-expand")).toBe(false);
  expect(app.shows("id:inspector-restore")).toBe(false);
  await app.press("id:inspector-sheet-close");
  // Wide again: the floating inspector was left open, so it is expanded again.
  await app.setViewport(1300, 860);
  await app.waitFor("id:inspector-restore");
  await app.waitFor("text:hello from bob in acme", { state: "gone" });
});

// ---------------------------------------------------------------- approvals

test("an approval shows the exact origin and lets you allow for this run without saving", async () => {
  const app = await signIn("./ApprovalProbe.fixture.tsx");
  await webTab(app);
  await app.waitFor("id:browser-approval:ba-a");
  // Public http: denied at once, never shown.
  await app.waitUntil(() => app.storage()["probe.decision.ba-e"] === "deny");
  expect(app.shows("id:browser-approval:ba-e")).toBe(false);
  await app.waitFor("id:browser-approval:ba-d");
  // Never cut short: every character, and a copy of the exact text.
  expect(app.shows(`label:${LONG}`)).toBe(true);
  expect(app.texts().join("")).toContain(LONG);
  expect(app.shows(`label:Copy ${LONG}`)).toBe(true);
  expect(app.shows("label:Copy http://localhost:5173")).toBe(true);
  for (const n of ["a", "b", "c"]) {
    expect(app.shows(`id:browser-approval-allow:ba-${n}`)).toBe(true);
    expect(app.shows(`id:browser-approval-always:ba-${n}`)).toBe(false);
    expect(app.shows(`id:browser-approval-deny:ba-${n}`)).toBe(true);
  }
  // Private approval has the same per-run choices, with private-site copy.
  expect(app.shows("id:browser-approval-allow:ba-d")).toBe(true);
  expect(app.shows("id:browser-approval-deny:ba-d")).toBe(true);
  expect(app.shows("id:browser-approval-always:ba-d")).toBe(false);

  await app.press("id:browser-approval-settings:ba-a");
  await app.waitFor("id:browser-settings >> text:Agent Browser");
  expect(app.shows("id:websearch-settings")).toBe(false);
  expect(app.storage()["probe.decision.ba-a"]).toBeUndefined();
  await app.press("id:settings-close");
  await app.waitFor("id:browser-approval:ba-a");

  // Allow for this run approves without listing the site.
  await app.press("id:browser-approval-allow:ba-a");
  await app.waitUntil(() => app.storage()["probe.decision.ba-a"] === "approve");
  await app.waitFor("id:browser-approval:ba-a", { state: "gone" });
  expect(app.storage()["metro.browser.sites.v1"]).toBeUndefined();
  await app.press("id:browser-approval-deny:ba-c");
  await app.waitUntil(() => app.storage()["probe.decision.ba-c"] === "deny");
  await app.waitFor("id:browser-approval:ba-c", { state: "gone" });
});

test("an agent asking to use an open tab shows the tab's title and origin; Allow lends it, Take over and Resume pause it, Release hands it back and it stays open", async () => {
  const app = await signIn("./TabApprovalProbe.fixture.tsx");
  await webTab(app);
  await app.waitFor("id:browser-approval:ba-tab");
  expect(app.texts()).toContain("Let the agent use this open tab?");
  expect(app.shows("id:browser-approval-tab:ba-tab")).toBe(true);
  expect(app.texts()).toContain("Inbox");
  expect(app.shows("label:Copy https://mail.example.com")).toBe(true);
  expect(app.shows("id:browser-approval-allow:ba-tab")).toBe(true);
  // Nothing is lent until the person allows it.
  expect(app.shows("id:browser-agent-bar")).toBe(false);
  await app.press("id:browser-approval-allow:ba-tab");
  await app.waitUntil(() => app.storage()["probe.decision.ba-tab"] === "approve");
  await app.waitUntil(() => app.storage()["probe.bound"] === "yes");
  await app.waitFor("id:browser-agent-bar");
  expect(app.texts()).toContain("Your tab · lent to Scout");
  expect(app.shows("id:browser-take-over")).toBe(true);
  expect(app.shows("id:browser-lent-release")).toBe(true);
  expect(app.shows("label:Agent tab: Inbox")).toBe(true);
  await app.press("id:browser-take-over");
  await app.waitFor("id:browser-resume");
  expect(app.texts()).toContain("You took over. Scout waits until you resume or release this tab.");
  await app.press("id:browser-resume");
  await app.waitFor("id:browser-take-over");
  await app.press("id:browser-lent-release");
  await app.waitFor("id:browser-agent-bar", { state: "gone" });
  // The tab is still there, the person's again (no agent mark).
  expect(app.shows("label:Close Inbox")).toBe(true);
  expect(app.shows("label:Agent tab: Inbox")).toBe(false);
});
