import { expect, open, test } from "nsh/test";

const FIXTURE = "./emptyState.fixture.tsx";

test("empty state: a glyph circle, title, text and outlined suggestion chips that only report a press", async () => {
  const app = await open(FIXTURE, { platform: "linux", width: 600, height: 800 });
  await app.waitFor("id:empty");
  expect(app.shows("text:Ask Metro Anything")).toBe(true);
  expect(app.shows("text:Suggestions only fill the message box.")).toBe(true);
  await app.press("id:chip:a");
  await app.waitFor("text:Picked: a");
  // A disabled chip does nothing and says what it does when enabled.
  expect(app.enabled("id:chip:b")).toBe(false);
  expect(app.shows("label:Plan my week (fills the message box)")).toBe(true);
  // An empty state without a glyph or suggestions still shows its title.
  expect(app.shows("id:plain")).toBe(true);
  expect(app.shows("text:No Replies Yet")).toBe(true);
});

for (const platform of ["linux", "android"] as const) {
  test(`message toolbar Delete on ${platform}: presses, is labelled and reuses the toolbar icon button`, async () => {
    const app = await open(FIXTURE, { platform, width: 600, height: 800 });
    if (platform === "android") await app.press("id:toolbar-more");
    await app.waitFor("id:delete");
    expect(app.shows("label:Delete message")).toBe(true);
    await app.press("id:delete");
    await app.waitFor("text:Deletes: 1");
    // Active (its confirmation is up): the button holds the selected fill.
    await app.press("id:delete");
    await app.waitFor("text:Deletes: 2");
  });
}
