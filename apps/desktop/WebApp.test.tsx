// The web app: the same App.tsx running as `platform: "web"`, served from
// the page origin the test gives (the fake server answers there). There is no
// desktop bridge, server choice or local workspace.

import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import { BASE, fakeServer, TOKENS, world } from "./test/fakeServer";

async function openWeb(f: ReturnType<typeof fakeServer>, origin = BASE) {
  // Headless runs have no page: the origin comes from the test-only variable (src/platform.ts).
  const modules = { process: { "default.env": { METRO_TEST_WEB_ORIGIN: origin } } } as any;
  return open("./App.tsx", { network: f.network as any, platform: "web", modules, width: 1200, height: 800 });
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
