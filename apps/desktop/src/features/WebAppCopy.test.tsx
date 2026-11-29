// Settings copy that differs between the web app and the desktop app.
import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import { BASE, TOKENS, world } from "../../test/fakeServer";
import { launched } from "../../test/launched";

const text = (app: App) => app.texts().join(" | ");

async function web() {
  const f = world();
  const modules = { process: { "default.env": { METRO_TEST_WEB_ORIGIN: BASE } } } as any;
  const app = await open("../../App.tsx", { network: f.network as any, platform: "web", modules, width: 1300, height: 860 });
  await app.waitFor("id:access-token");
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitFor("id:space:acme");
  return app;
}

async function settingsPage(app: App, section: string) {
  await app.press("id:nav-settings");
  await app.waitFor("id:settings-dialog");
  await app.press(`id:nav-settings:${section}`);
}

test("on the web app, Appearance names the browser and System as the default", async () => {
  const app = await web();
  await settingsPage(app, "appearance");
  await app.waitFor("id:appearance-settings");
  expect(text(app)).toContain("System, the default, follows your browser and operating system.");
  expect(text(app)).not.toContain("Dark is the default");
  await app.waitFor("text:Changes when your browser or operating system does.");
  await app.press("text:Light");
  await app.waitFor("text:Appearance saved in this browser.");
});

test("the desktop app keeps Dark as the default and saves on this computer", async () => {
  const f = world();
  const app = await open("../../App.tsx", { modules: launched(), network: f.network as any, platform: "linux", width: 1300, height: 860 });
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitFor("id:chat-view");
  await settingsPage(app, "appearance");
  await app.waitFor("text:Dark is the default; System follows your operating system.");
  await app.press("text:Light");
  await app.waitFor("text:Appearance saved on this computer.");
});

test("on the web app, About links the server's third-party notices", async () => {
  const app = await web();
  await settingsPage(app, "about");
  await app.waitFor("id:about-notices");
  expect(text(app)).toContain("This server publishes the web app's license notices.");
  await app.press("id:about-notices");
  await app.waitUntil(() => app.openedUrls().length > 0);
  expect(app.openedUrls()).toEqual([`${BASE}/licenses/NOTICES.txt`]);
});
