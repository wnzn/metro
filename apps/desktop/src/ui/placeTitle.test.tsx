import { expect, open, test } from "nsh/test";

const FIXTURE = "./placeTitle.fixture.tsx";
const launch = (width: number) => open(FIXTURE, { platform: "linux", width, height: 600 });
const ROOM = "# quarterly-planning-and-roadmap-review-for-the-whole-organization";

test("breadcrumb at 1200 points: the Space's tile and name stay beside a long room name", async () => {
  const app = await launch(1200);
  await app.waitFor("text:tight: false minimal: false");
  expect(app.shows("id:room-header:parent-tile")).toBe(true);
  expect(app.shows("text:Product Design Studio")).toBe(true);
  expect(app.shows(`text:${ROOM}`)).toBe(true);
  // With its name on screen, the tile needs no label of its own.
  expect(app.shows("label:Product Design Studio")).toBe(false);
});

test("breadcrumb in a tight header (700 points): only the Space's tile, named in its label", async () => {
  const app = await launch(700);
  await app.waitFor("text:tight: true minimal: false");
  expect(app.shows("id:room-header:parent")).toBe(false);
  expect(app.shows("text:Product Design Studio")).toBe(false);
  await app.waitFor("id:room-header:parent-tile");
  expect(app.shows("label:Product Design Studio")).toBe(true);
  expect(app.shows(`text:${ROOM}`)).toBe(true);
});

test("breadcrumb on a phone (420 points): the room alone", async () => {
  const app = await launch(420);
  await app.waitFor("text:tight: true minimal: true");
  expect(app.shows("id:room-header:parent-tile")).toBe(false);
  expect(app.shows("id:room-header:parent")).toBe(false);
  expect(app.shows(`text:${ROOM}`)).toBe(true);
});

test("breadcrumb follows the window: tile only when it tightens, the name again when it widens", async () => {
  const app = await launch(1200);
  await app.waitFor("id:room-header:parent");
  await app.setViewport(700, 600);
  await app.waitFor("id:room-header:parent", { state: "gone" });
  expect(app.shows("label:Product Design Studio")).toBe(true);
  await app.setViewport(1200, 600);
  await app.waitFor("id:room-header:parent");
});
