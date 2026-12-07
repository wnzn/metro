// Settings → Web search → Agent browser on the desktop: the Ready/Off status
// and why, and the device-only list of sites agents may open.

import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import { BASE, TOKENS, world } from "../../test/fakeServer";
import { launched } from "../../test/launched";
import { agentBrowserStatus } from "./BrowserSettings";
import { SITES_KEY } from "./inspector/browserSites";
import { TOOL_LABELS } from "./space/agents";

type F = ReturnType<typeof world>;

test("the Space tool catalogue describes Browse in Web as on by default", () => {
  expect(TOOL_LABELS.browser?.label).toBe("Browse in Web");
  expect(TOOL_LABELS.browser?.description).toContain("On by default.");
});

test("status mentions local sites only while Local and Private Sites is on", () => {
  const base = { webApp: false, supported: true, host: "serving" as const };
  const on = agentBrowserStatus({ ...base, prefs: { mode: "approve", spaces: {}, localSites: true } });
  expect(on.reason).toContain("sites on this computer or your network");
  const off = agentBrowserStatus({ ...base, prefs: { mode: "approve", spaces: {}, localSites: false } });
  expect(off.reason).not.toContain("your network");
});

test("status: Ready without saved sites, but not on the web app, an unsupported desktop, or under Off", () => {
  const base = { webApp: false, supported: true, host: "serving" as const, prefs: { mode: "approve" as const, spaces: {} } };
  expect(agentBrowserStatus(base).state).toBe("ready");
  expect(agentBrowserStatus({ ...base, webApp: true })).toEqual({ state: "off", reason: "The agent browser runs only in the Metro desktop app." });
  expect(agentBrowserStatus({ ...base, supported: false })).toEqual({ state: "off", reason: "This computer’s browser can’t run agent actions yet." });
  expect(agentBrowserStatus({ ...base, host: "refused" }).state).toBe("off");
  expect(agentBrowserStatus({ ...base, prefs: { mode: "off", spaces: {} } }).state).toBe("off");
  const some = agentBrowserStatus({ ...base, prefs: { mode: "off", spaces: { s1: "approve" } } });
  expect(some.state).toBe("ready");
  expect(some.reason).toContain("in Spaces where it’s enabled");
  // Not known yet: never Ready.
  expect(agentBrowserStatus({ ...base, supported: null }).state).toBe("checking");
  expect(agentBrowserStatus({ ...base, host: "starting" }).state).toBe("checking");
  // Never Ready before the server's settings load, or when they couldn't.
  expect(agentBrowserStatus({ ...base, prefs: null }).state).toBe("checking");
  expect(agentBrowserStatus({ ...base, prefs: null, prefsFailed: true })).toEqual({ state: "off", reason: "Couldn’t load your browser settings from this server." });
});

/** Logs every claim's body; claims answer "no job" at once (the host paces them). */
function serve(f: F) {
  const claims: any[] = [];
  const prefs = { personal_chat: true, mode: "approve", spaces: [], online: false, public_always_supported: true };
  for (const method of ["GET", "POST"]) {
    const key = `${method} ${BASE}/v1/*`;
    const base = f.network[key]!;
    f.network[key] = (req: any) => {
      const path = new URL(req.url).pathname;
      if (method === "POST" && path === "/v1/browser/claim") {
        claims.push(JSON.parse(req.body));
        return { status: 204, body: null };
      }
      if (method === "GET" && path === "/v1/browser/prefs") return { status: 200, body: prefs };
      return base(req);
    };
  }
  return claims;
}

async function settings(f: F, storage?: Record<string, string>): Promise<App> {
  const app = await open("../../App.tsx", { modules: launched(), network: f.network as any, platform: "linux",
    width: 1300, height: 860, storage, localeSettings: { timeZone: "UTC", hourCycle: "h23" } });
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitFor("id:chat-view");
  await app.press("id:nav-settings");
  await app.press("id:nav-settings:browser");
  await app.waitFor("id:browser-sites");
  return app;
}

test("sites: add an exact origin, refuse a path, remove it; saved only on this device; claims say configured, never the list", async () => {
  const f = world();
  const claims = serve(f);
  const app = await settings(f);
  // The headless host's web view runs no page scripts, so the device check's
  // about:blank probe never answers the bridge handshake (up to 8 s): Off,
  // with why, and still claiming.
  await app.waitUntil(() => app.texts().includes("This computer’s browser can’t run agent actions yet."), { timeout: 15_000 });
  expect(app.shows("id:browser-status")).toBe(true);
  expect(app.texts()).toContain("Off");
  expect(app.shows("id:browser-sites-empty")).toBe(true);
  await app.waitUntil(() => claims.length > 0);
  expect(claims[0].host).toMatch(/^bh_[0-9a-f]{32}$/);
  expect(claims[0]).toEqual({ host: claims[0].host, configured: true, supported: false, public_always: true, local_sites: true });
  expect(app.texts()).toContain("Ask Every Time");
  expect(app.texts()).toContain("Allow Always");
  expect(app.shows("id:browser-space-overrides-empty")).toBe(true);

  await app.type("id:browser-site-input", "localhost:5173/app");
  await app.press("id:browser-site-add");
  await app.waitFor("id:browser-site-error");
  expect(app.shows("id:browser-site-error")).toBe(true);
  expect(app.texts()).toContain("Enter only the site’s origin: no path, query or #fragment.");
  await app.clear("id:browser-site-input");
  await app.type("id:browser-site-input", "localhost:5173");
  await app.press("id:browser-site-add");
  await app.waitFor("id:browser-site:http://localhost:5173");
  expect(app.shows("id:browser-site-error")).toBe(false);
  expect(app.value("id:browser-site-input")).toBe("");
  expect(app.shows("id:browser-sites-count")).toBe(true);
  expect(app.texts()).toContain("1 saved on this computer");
  for (const c of claims) expect(Object.keys(c).sort()).toEqual(["configured", "host", "local_sites", "public_always", "supported"]);
  // Still Off: a site doesn't make an incapable web view capable.
  expect(app.shows("id:browser-status")).toBe(true);
  expect(app.texts()).toContain("Off");

  await app.press("id:browser-site-remove:http://localhost:5173");
  await app.waitFor("id:browser-site:http://localhost:5173", { state: "gone" });
  await app.waitFor("id:browser-sites-empty");
  const before = claims.length;
  await app.waitUntil(() => claims.length > before && claims.at(-1).configured === true);
});

test("sites saved earlier on this device are listed with full origins", async () => {
  const f = world();
  serve(f);
  const long = "https://a-very-long-development-host-name-for-wrapping.staging.example.com:8443";
  const app = await settings(f, { [SITES_KEY]: JSON.stringify(["http://127.0.0.1:3000", long]) });
  await app.waitFor(`id:browser-site:${long}`);
  expect(app.shows(`id:browser-site-origin:${long}`)).toBe(true);
  expect(app.texts()).toContain(long);
  expect(app.shows("id:browser-site:http://127.0.0.1:3000")).toBe(true);
  expect(app.shows("id:browser-sites-count")).toBe(true);
  expect(app.texts()).toContain("2 saved on this computer");
});

test("per-Space overrides are compact: only Spaces with an override are listed, plus an add control", async () => {
  const f = world();
  let prefs = { personal_chat: true, mode: "approve", spaces: [] as { space_id: string; mode: string }[], local_sites: true, local_sites_spaces: [] as { space_id: string; local_sites: boolean }[], online: false, public_always_supported: true, local_sites_supported: true };
  for (const method of ["GET", "PUT"]) {
    const key = `${method} ${BASE}/v1/*`;
    const base = f.network[key]!;
    f.network[key] = (req: any) => {
      const path = new URL(req.url).pathname;
      if (method === "GET" && path === "/v1/browser/prefs") return { status: 200, body: prefs };
      const spaceMode = /^\/v1\/browser\/spaces\/([^/]+)\/policy$/.exec(path);
      if (spaceMode && method === "PUT") {
        const sid = spaceMode[1]!;
        const { mode } = JSON.parse(req.body);
        prefs = { ...prefs, spaces: mode === null ? prefs.spaces.filter(s => s.space_id !== sid) : [...prefs.spaces.filter(s => s.space_id !== sid), { space_id: sid, mode }] };
        return { status: 200, body: prefs };
      }
      const localSpace = /^\/v1\/browser\/spaces\/([^/]+)\/local-sites$/.exec(path);
      if (localSpace && method === "PUT") {
        const sid = localSpace[1]!;
        const { local_sites } = JSON.parse(req.body);
        prefs = { ...prefs, local_sites_spaces: local_sites === null ? prefs.local_sites_spaces.filter(s => s.space_id !== sid) : [...prefs.local_sites_spaces.filter(s => s.space_id !== sid), { space_id: sid, local_sites }] };
        return { status: 200, body: prefs };
      }
      return base(req);
    };
  }
  const app = await settings(f);
  await app.waitFor("id:browser-space-overrides-empty");
  expect(app.shows("id:browser-space:acme")).toBe(false);
  expect(app.shows("id:browser-space:side")).toBe(false);

  // Add an override for Acme only; Side stays unlisted.
  await app.press("id:browser-space-add");
  await app.press("text:Acme >> nth=0");
  await app.waitFor("id:browser-space:acme");
  expect(app.shows("id:browser-space:side")).toBe(false);
  await app.press("id:browser-space:acme");
  await app.press("text:Policy: Off");
  await app.waitUntil(() => prefs.spaces.some(s => s.space_id === "acme" && s.mode === "off"));

  // Remove clears the override and returns to the empty state.
  await app.press("id:browser-space-remove:acme");
  await app.waitFor("id:browser-space-overrides-empty");
  expect(prefs.spaces).toEqual([]);
});
