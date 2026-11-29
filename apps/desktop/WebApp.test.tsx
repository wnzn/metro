// The web app: the same App.tsx running as `platform: "web"`, served from
// the page origin the test gives (the fake server answers there). There is no
// desktop bridge, server choice or local workspace.

import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import { BASE, fakeServer, TOKENS, world } from "./test/fakeServer";
import theme from "./theme/theme.json";

type WebOptions = { width?: number; height?: number; colorScheme?: "light" | "dark"; storage?: Record<string, string> };

async function openWeb(f: ReturnType<typeof fakeServer>, origin = BASE, opts: WebOptions = {}) {
  // Headless runs have no page: the origin comes from the test-only variable (src/platform.ts).
  const modules = { process: { "default.env": { METRO_TEST_WEB_ORIGIN: origin } } } as any;
  return open("./App.tsx", { network: f.network as any, platform: "web", modules, width: 1200, height: 800, ...opts });
}

async function signIn(app: App, user: string) {
  await app.waitFor("id:access-token");
  await app.type("id:access-token", TOKENS[user] ?? user);
  await app.press("id:connect");
}

const text = (app: App) => app.texts().join(" | ");

test("signs in to the page's own server with just a token", async () => {
  const f = world();
  const app = await openWeb(f);
  await app.waitFor("id:access-token");
  expect(app.shows("id:server-url")).toBe(false);
  expect(app.shows("id:open-local")).toBe(false);
  expect(app.shows("id:saved-servers")).toBe(false);
  expect(app.shows("id:web-not-secure")).toBe(false);
  expect(app.shows("id:web-remember")).toBe(true);
  expect(app.requests()).toHaveLength(0);
  await signIn(app, "alice");
  await app.waitFor("id:space:acme");
  expect(app.requests().every((r) => r.url.startsWith(`${BASE}/v1/`))).toBe(true);
  // One server: the account menu offers no workspaces to switch to or add.
  await app.press("id:account-menu");
  expect(app.shows("id:add-server")).toBe(false);
  expect(app.shows("id:startup-server")).toBe(false);
  await app.press("id:disconnect");
  await app.waitFor("id:access-token");
  expect(app.shows("id:server-url")).toBe(false);
});

test("a refused token shows the server's answer and stays signed out", async () => {
  const f = world();
  const app = await openWeb(f);
  await signIn(app, "not-a-token");
  await app.waitFor("id:connect-error");
  expect(text(app)).toContain("rejected the access token");
  expect(app.shows("id:account-menu")).toBe(false);
});

test("plain HTTP to another host: no question (the browser chose it), but the page says it isn't secure", async () => {
  const lan = "http://192.168.1.20:8787";
  const f = world();
  for (const [key, handler] of Object.entries(f.network)) f.network[key.replace(BASE, lan)] = handler;
  const app = await openWeb(f, lan);
  await app.waitFor("id:web-not-secure");
  expect(text(app)).toContain("Not secure");
  await signIn(app, "alice");
  await app.waitFor("id:space:acme");
  expect(app.shows("id:plain-http-consent")).toBe(false);
  expect(text(app)).toContain("Not secure");
});

test("settings leave out what needs this computer", async () => {
  const f = world();
  const app = await openWeb(f);
  await signIn(app, "alice");
  await app.waitFor("id:space:acme");
  await app.press("Settings");
  await app.waitFor("id:settings-dialog");
  expect(text(app).toLowerCase()).toContain("this browser");
  expect(text(app)).not.toContain("About & updates");
  await app.press("About");
  await app.waitFor("id:update-web");
  expect(app.shows("id:update-unavailable")).toBe(false);
  await app.press("Model connections");
  await app.press("Add connection");
  await app.waitFor("id:add-connection");
  // Device ways are set up in the desktop app; server-side ways stay.
  expect(app.shows("id:provider:device-openai-oauth")).toBe(false);
  expect(app.shows("id:provider-devices-desktop-only")).toBe(true);
  expect(text(app)).toContain("Available in the desktop app".toLowerCase());
});

const bg = (app: App, selector: string) => (app.viewStyle(selector)?.backgroundColor ?? "").toLowerCase().replace(/^#([0-9a-f]{6})ff$/, "#$1");

test("the web app follows the browser's light or dark preference until the user picks one", async () => {
  const light = (theme.cssVars.light as Record<string, string>).background!.toLowerCase();
  const dark = (theme.cssVars.dark as Record<string, string>).background!.toLowerCase();
  const prefersLight = await openWeb(world(), BASE, { colorScheme: "light" });
  await prefersLight.waitFor("id:access-token");
  expect(bg(prefersLight, "id:connect-screen")).toBe(light);
  const prefersDark = await openWeb(world(), BASE, { colorScheme: "dark" });
  await prefersDark.waitFor("id:access-token");
  expect(bg(prefersDark, "id:connect-screen")).toBe(dark);
  // A saved choice wins over the browser.
  const chosen = await openWeb(world(), BASE, { colorScheme: "light", storage: { "metro.appearance": "dark" } });
  await chosen.waitFor("id:access-token");
  await chosen.waitUntil(() => bg(chosen, "id:connect-screen") === dark);
});

test("a phone-wide browser gets the navigation as a drawer that closes once a place is chosen", async () => {
  const app = await openWeb(world(), BASE, { width: 390, height: 800 });
  await signIn(app, "alice");
  await app.waitFor("id:top-bar");
  expect(app.shows("id:nav-chat")).toBe(false);
  expect(app.shows("id:sidebar-rail")).toBe(false);
  await app.press("id:toggle-navigation");
  await app.waitFor("id:navigation-drawer");
  await app.press("id:space:acme");
  await app.waitFor("id:navigation-drawer", { state: "gone" });
  await app.waitFor("id:room-title");
  // The room's actions never push the inspector's toggle out of the header; search is one icon.
  expect(app.shows("id:top-bar >> id:inspector-toggle")).toBe(true);
  expect(app.shows("id:top-bar >> id:top-search-open")).toBe(true);
  await app.press("id:top-search-open");
  await app.waitFor("id:top-search");
  await app.keyboard.press("escape");
  await app.waitFor("id:top-search-open");
  // Escape closes the drawer too.
  await app.press("id:toggle-navigation");
  await app.waitFor("id:navigation-drawer");
  await app.keyboard.press("escape");
  await app.waitFor("id:navigation-drawer", { state: "gone" });
});

test("a tablet-wide browser shows the navigation as its icon rail until opened", async () => {
  const app = await openWeb(world(), BASE, { width: 768, height: 900 });
  await signIn(app, "alice");
  await app.waitFor("id:sidebar-rail");
  expect(app.shows("id:nav-chat")).toBe(false);
  await app.press("id:toggle-navigation");
  await app.waitFor("id:nav-chat");
  await app.press("id:toggle-navigation");
  await app.waitFor("id:sidebar-rail");
});
