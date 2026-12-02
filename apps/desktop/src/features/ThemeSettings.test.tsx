// Appearance → Theme, driven through the real AppearanceSettings in the theme
// fixture: import, use, edit, duplicate, delete, the example file, and the
// saved choice applied at startup. Colors are read from what NSH shows.

import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import theme from "../../theme/theme.json";
import { APPEARANCE_KEY } from "../ui/appearance";
import { THEME_ACTIVE_KEY, THEME_IDS_KEY } from "../ui/themes";

// Generous: the first test types a whole theme file, and a loaded machine is slow.
const SLOW = { timeout: 20_000 };
const rgba = (hex: string) => `${hex.toLowerCase()}ff`;
const ORANGE = "#ffa500ff";
const bg = (app: App, selector: string) => app.viewStyle(selector)?.backgroundColor ?? null;
const FIXTURE = "../ui/theme.fixture.tsx";
const openFixture = (storage: Record<string, string> = {}, extra: Record<string, unknown> = {}) =>
  open(FIXTURE, { platform: "linux", width: 1280, height: 1800, storage, colorScheme: "light", ...extra });

const orangeTheme = (name = "Orange", dark = true) => JSON.stringify({
  name, version: 1, cssVars: { light: { primary: "orange" }, ...(dark ? { dark: { primary: "orange" } } : {}) },
});
const stored = (id: string, name: string, cssVars: unknown) => ({
  [THEME_IDS_KEY]: JSON.stringify([id]), [`metro.theme.item.${id}`]: JSON.stringify({ name, cssVars }),
});
const ids = (app: App): string[] => JSON.parse(app.storage()[THEME_IDS_KEY] ?? "[]");

/** Replaces an editor's text: select all, then type. */
async function replaceText(app: App, selector: string, text: string) {
  await app.waitUntil(() => app.shows(selector), SLOW);
  await app.type(selector, " "); // focuses the editor
  await app.keyboard.press("mod+a");
  await app.type(selector, text);
}

async function importJson(app: App, json: string) {
  await app.press("id:theme-import");
  await app.waitFor("id:theme-import-text");
  await app.type("id:theme-import-text", json);
}

test("export the example, change primary to orange, import it as Orange, use it: the app turns orange", async () => {
  const writes: { path: string; data: string }[] = [];
  const app = await openFixture({}, { modules: {
    os: { homedir: "/home/test" },
    "fs/promises": {
      mkdir: async () => undefined,
      stat: async () => { throw new Error("ENOENT"); },
      writeFile: async (path: string, data: string) => { writes.push({ path, data: String(data) }); },
    },
  } });
  await app.waitFor("id:theme-section");
  await app.waitUntil(() => bg(app, "id:fx-primary") === rgba(theme.cssVars.dark.primary), SLOW);
  await app.press("id:theme-example");
  await app.waitFor("id:theme-feedback");
  expect(writes.length).toBe(1);
  expect(writes[0]!.path).toBe("/home/test/Downloads/metro-example-theme.json");
  const example = JSON.parse(writes[0]!.data);
  expect(Object.keys(example.cssVars.dark)).toEqual(Object.keys(theme.cssVars.dark));
  expect(example.cssVars.dark.primary).toBe(theme.cssVars.dark.primary);

  example.cssVars.dark.primary = "orange";
  example.cssVars.light.primary = "orange";
  example.name = "Whatever";
  await importJson(app, JSON.stringify(example));
  await app.waitUntil(() => app.value("id:theme-import-name") === "Whatever", SLOW);
  await app.clear("id:theme-import-name");
  await app.type("id:theme-import-name", "Orange");
  await app.press("id:theme-import-save");
  await app.waitFor("id:theme-import-dialog", { state: "gone" });
  const [id] = ids(app);
  expect(ids(app).length).toBe(1);
  expect(JSON.parse(app.storage()[`metro.theme.item.${id}`]!).name).toBe("Orange");
  await app.waitFor(`id:theme-row:${id}`);
  expect(bg(app, "id:fx-primary")).toBe(rgba(theme.cssVars.dark.primary)); // saved, not chosen yet

  await app.press(`id:theme-use:${id}`);
  await app.waitUntil(() => bg(app, "id:fx-primary") === ORANGE, SLOW);
  await app.waitFor(`id:theme-current:${id}`);
  expect(app.storage()[THEME_ACTIVE_KEY]).toBe(id);
  // Light still applies inside the theme.
  await app.press("id:appearance:light");
  await app.waitUntil(() => bg(app, "id:fx-primary") === ORANGE, SLOW);
  expect(bg(app, "id:fx-app")).toBe(rgba(theme.cssVars.light.background));
  // Metro is one press away.
  await app.press("id:theme-use:metro");
  await app.waitUntil(() => bg(app, "id:fx-primary") === rgba(theme.cssVars.light.primary), SLOW);
  expect(app.storage()[THEME_ACTIVE_KEY]).toBeUndefined();
});

test("a bad color is refused with its key named, nothing is saved, and the current theme stays", async () => {
  const app = await openFixture(stored("t1", "Orange", { light: { primary: "orange" }, dark: { primary: "orange" } }) as any);
  await app.waitFor("id:theme-row:t1");
  await app.press("id:theme-use:t1");
  await app.waitUntil(() => bg(app, "id:fx-primary") === ORANGE, SLOW);
  const bad = JSON.stringify({ name: "Broken", version: 1, cssVars: { dark: { primary: "not-a-color" }, light: { primary: "red" } } });
  await importJson(app, bad);
  await app.waitFor("id:theme-import-error");
  expect(app.texts().join("\n")).toContain('"cssVars.dark.primary"');
  expect(app.enabled("id:theme-import-save")).toBe(false);
  expect(bg(app, "id:fx-primary")).toBe(ORANGE);
  await app.press("id:theme-import-cancel");
  expect(ids(app)).toEqual(["t1"]);
  expect(app.shows("text:Broken")).toBe(false);

  // An unknown key, too.
  await importJson(app, JSON.stringify({ name: "Typo", version: 1, cssVars: { dark: { primry: "red" } } }));
  await app.waitFor("id:theme-import-error");
  expect(app.texts().join("\n")).toContain('"cssVars.dark.primry"');
  await app.press("id:theme-import-cancel");
  expect(bg(app, "id:fx-primary")).toBe(ORANGE);
});

test("a name already taken is refused, and so is Metro's", async () => {
  const app = await openFixture(stored("t1", "Orange", { dark: { primary: "orange" } }) as any);
  await app.waitFor("id:theme-row:t1");
  await importJson(app, orangeTheme("orange"));
  await app.waitFor("id:theme-import-error");
  expect(app.texts().join("\n")).toContain('A theme named "orange" already exists');
  expect(app.enabled("id:theme-import-save")).toBe(false);
  await app.clear("id:theme-import-name");
  await app.type("id:theme-import-name", "Metro");
  await app.waitUntil(() => app.texts().join("\n").includes("is the built-in theme's name"), SLOW);
  await app.clear("id:theme-import-name");
  await app.type("id:theme-import-name", "Orange Two");
  await app.waitUntil(() => app.enabled("id:theme-import-save"), SLOW);
  await app.press("id:theme-import-save");
  await app.waitFor("id:theme-import-dialog", { state: "gone" });
  expect(ids(app).length).toBe(2);
});

test("a picked file is read like pasted text", async () => {
  const app = await openFixture();
  app.onPick(() => [{ name: "orange.json", type: "application/json", data: new TextEncoder().encode(orangeTheme("Picked")) }]);
  await app.press("id:theme-import");
  await app.press("id:theme-import-file");
  await app.waitUntil(() => app.value("id:theme-import-name") === "Picked", SLOW);
  await app.press("id:theme-import-save");
  await app.waitFor("id:theme-import-dialog", { state: "gone" });
  expect(ids(app).length).toBe(1);
  expect(app.picks()[0]!.filters[0]!.extensions).toEqual(["json"]);
});

test("the chosen theme is applied at startup, inside Dark or Light", async () => {
  const vars = { light: { primary: "#112233" }, dark: { primary: "orange" } };
  const base = { ...stored("t1", "Night", vars), [THEME_ACTIVE_KEY]: "t1" };
  const dark = await openFixture({ ...base, [APPEARANCE_KEY]: "dark" });
  await dark.waitUntil(() => bg(dark, "id:fx-primary") === ORANGE);
  expect(bg(dark, "id:fx-app")).toBe(rgba(theme.cssVars.dark.background)); // everything else is Metro's
  const light = await openFixture({ ...base, [APPEARANCE_KEY]: "light" });
  await light.waitUntil(() => bg(light, "id:fx-primary") === "#112233ff");
  expect(bg(light, "id:fx-app")).toBe(rgba(theme.cssVars.light.background));
});

test("a saved theme that can't be applied leaves Metro's theme and says why", async () => {
  const base = { ...stored("t1", "Broken", { dark: { primary: "not-a-color" } }), [THEME_ACTIVE_KEY]: "t1", [APPEARANCE_KEY]: "dark" };
  const app = await openFixture(base);
  await app.waitFor("id:theme-startup-notice");
  expect(bg(app, "id:fx-primary")).toBe(rgba(theme.cssVars.dark.primary));
  expect(app.texts().join("\n")).toContain('"cssVars.dark.primary"');
  expect(app.shows("id:theme-current:metro")).toBe(true);
});

test("Edit previews as you type, Revert drops the edit, Apply saves and uses it", async () => {
  const app = await openFixture({ ...stored("t1", "Night", { dark: { primary: "#112233" } }), [APPEARANCE_KEY]: "dark" });
  await app.waitFor("id:theme-row:t1");
  await app.press("id:theme-edit:t1");
  await app.waitFor("id:theme-edit-text");
  expect(bg(app, "id:fx-primary")).toBe("#112233ff"); // the preview of the theme being edited
  await replaceText(app, "id:theme-edit-text", JSON.stringify({ name: "Night", version: 1, cssVars: { dark: { primary: "orange" } } }));
  await app.waitUntil(() => bg(app, "id:fx-primary") === ORANGE, SLOW);
  // Invalid text keeps the last good preview and says why.
  await replaceText(app, "id:theme-edit-text", JSON.stringify({ name: "Night", version: 1, cssVars: { dark: { primary: "nope" } } }));
  await app.waitFor("id:theme-edit-error");
  expect(app.texts().join("\n")).toContain('"cssVars.dark.primary"');
  expect(bg(app, "id:fx-primary")).toBe(ORANGE);
  expect(app.enabled("id:theme-edit-apply")).toBe(false);
  // Revert: the saved text and the chosen theme (Metro) come back.
  await app.press("id:theme-edit-revert");
  await app.waitUntil(() => bg(app, "id:fx-primary") === rgba(theme.cssVars.dark.primary), SLOW);
  await app.waitFor("text:No changes.");
  // Apply.
  await replaceText(app, "id:theme-edit-text", JSON.stringify({ name: "Night Orange", version: 1, cssVars: { dark: { primary: "orange" } } }));
  await app.waitUntil(() => app.enabled("id:theme-edit-apply"), SLOW);
  await app.press("id:theme-edit-apply");
  await app.waitFor("id:theme-current:t1");
  expect(app.storage()[THEME_ACTIVE_KEY]).toBe("t1");
  expect(JSON.parse(app.storage()["metro.theme.item.t1"]!)).toEqual({ name: "Night Orange", cssVars: { dark: { primary: "orange" } } });
  await app.press("id:theme-edit-close");
  await app.waitFor("id:theme-edit", { state: "gone" });
  expect(bg(app, "id:fx-primary")).toBe(ORANGE);
});

test("leaving an edit without Apply puts the chosen theme back", async () => {
  const app = await openFixture({ ...stored("t1", "Night", { dark: { primary: "#112233" } }), [APPEARANCE_KEY]: "dark" });
  await app.waitFor("id:theme-row:t1");
  await app.press("id:theme-edit:t1");
  await app.waitUntil(() => bg(app, "id:fx-primary") === "#112233ff", SLOW);
  await app.press("id:theme-edit-close");
  await app.waitUntil(() => bg(app, "id:fx-primary") === rgba(theme.cssVars.dark.primary), SLOW);
});

test("Duplicate copies Metro or a saved theme under a free name; Delete confirms and returns to Metro", async () => {
  const app = await openFixture({ ...stored("t1", "Night", { dark: { primary: "orange" } }), [THEME_ACTIVE_KEY]: "t1", [APPEARANCE_KEY]: "dark" });
  await app.waitUntil(() => bg(app, "id:fx-primary") === ORANGE, SLOW);
  await app.press("id:theme-duplicate:metro");
  await app.waitFor("text:Metro copy");
  const copied = JSON.parse(app.storage()[`metro.theme.item.${ids(app)[1]}`]!);
  expect(copied.name).toBe("Metro copy");
  expect(copied.cssVars.dark).toEqual(theme.cssVars.dark); // every key
  await app.press("id:theme-duplicate:t1");
  await app.press("id:theme-duplicate:t1");
  await app.waitFor("text:Night copy 2");
  expect(ids(app).length).toBe(4);

  await app.press("id:theme-delete:t1");
  await app.waitFor("id:theme-confirm:t1:confirm");
  await app.press("id:theme-confirm:t1:confirm");
  await app.waitUntil(() => ids(app).length === 3, SLOW);
  expect(app.storage()["metro.theme.item.t1"]).toBeUndefined();
  expect(app.storage()[THEME_ACTIVE_KEY]).toBeUndefined();
  await app.waitUntil(() => bg(app, "id:fx-primary") === rgba(theme.cssVars.dark.primary), SLOW);
  expect(app.shows("id:theme-current:metro")).toBe(true);
});

test("there is no limit on how many themes are saved", async () => {
  const app = await openFixture({ [APPEARANCE_KEY]: "dark" });
  await app.waitFor("id:theme-section");
  for (let i = 0; i < 25; i++) {
    await app.press("id:theme-duplicate:metro");
    await app.waitUntil(() => ids(app).length === i + 1, SLOW);
  }
  expect(ids(app).length).toBe(25);
  expect(new Set(ids(app)).size).toBe(25);
});
