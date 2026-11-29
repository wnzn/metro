import { expect, open, test } from "nsh/test";
import { iconChoice, iconGroups } from "./iconChoices";

test("the grouped palette uses distinct printable values within the server limit", () => {
  const values = iconGroups.flatMap(g => g.choices.map(c => c.value));
  expect(values.length).toBe(63);
  expect(new Set(values).size).toBe(values.length);
  expect(values.every(v => [...v].length <= 16 && !/[\p{Cc}\p{Cf}]/u.test(v))).toBe(true);
  expect(iconChoice("metro:file")?.glyph).toBe("file");
  expect(iconChoice("metro:missing")).toBe(undefined);
});

test("search filters grouped icons, arrows move between choices, Return selects and No icon clears", async () => {
  const app = await open("./IconPicker.fixture.tsx", { platform: "linux", width: 640, height: 720 });
  await app.press("id:open");
  await app.waitFor("id:pick >> text:Custom icon");
  await app.press("id:pick");
  await app.waitFor("id:pick-search");
  await app.type("id:pick-search", "book");
  await app.waitFor("label:Notebook");
  expect(app.shows("label:Clock")).toBe(false);
  await app.keyboard.press("down");
  await app.keyboard.press("right");
  await app.keyboard.press("return");
  await app.waitFor("id:pick >> text:Books");
  await app.waitFor("id:chosen >> text:📚");
  await app.press("id:pick");
  await app.press("id:pick-pick:none");
  await app.waitFor("id:chosen >> text:null");
});

test("Escape closes only the picker and preserves the selection", async () => {
  const app = await open("./IconPicker.fixture.tsx", { platform: "linux", width: 640, height: 720 });
  await app.press("id:open");
  await app.press("id:pick");
  await app.type("id:pick-search", "no matches");
  await app.waitFor("text:No matching icons");
  await app.keyboard.press("return");
  expect(app.shows("id:pick-search")).toBe(true);
  await app.keyboard.press("escape");
  await app.waitFor("id:pick-search", { state: "gone" });
  await app.waitFor("id:chosen >> text:old");
});
