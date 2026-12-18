import { expect, open, test } from "nsh/test";
import { INSPECTOR_STRIP_CLEARANCE, stripClearanceNeeded } from "./inspector";

const FIXTURE = "./stripClearance.fixture.tsx";

test("strip clearance: 44 points, needed only while a strip shows on a host narrower than the column plus the strip", () => {
  expect(INSPECTOR_STRIP_CLEARANCE).toBe(44);
  expect(stripClearanceNeeded(420, 200)).toBe(true);
  expect(stripClearanceNeeded(640, 200)).toBe(true);
  expect(stripClearanceNeeded(919, 200)).toBe(true);
  expect(stripClearanceNeeded(920, 200)).toBe(false);
  expect(stripClearanceNeeded(1440, 280)).toBe(false);
  // Shown but not laid out yet: a 280-point guess.
  expect(stripClearanceNeeded(990, 0)).toBe(true);
  expect(stripClearanceNeeded(1000, 0)).toBe(false);
  // No strip (the panel is open) or no host yet: nothing.
  expect(stripClearanceNeeded(420, null)).toBe(false);
  expect(stripClearanceNeeded(null, 200)).toBe(false);
});

for (const [width, needed] of [[420, true], [640, true], [1440, false]] as const) {
  test(`strip clearance at ${width} points: ${needed ? "room above top content" : "none"}`, async () => {
    const app = await open(FIXTURE, { platform: "linux", width, height: 700 });
    await app.waitFor("id:top-content");
    await app.waitFor("id:strip");
    if (needed) await app.waitFor("id:strip-clearance");
    else await app.waitUntil(() => !app.shows("id:strip-clearance"));
    // The open panel (no strip) never leaves room behind.
    await app.press("id:toggle-strip");
    await app.waitFor("id:strip", { state: "gone" });
    expect(app.shows("id:strip-clearance")).toBe(false);
    await app.press("id:toggle-strip");
    await app.waitFor("id:strip");
    if (needed) await app.waitFor("id:strip-clearance");
  });
}

test("strip clearance follows a window resize", async () => {
  const app = await open(FIXTURE, { platform: "linux", width: 1440, height: 700 });
  await app.waitFor("id:strip");
  expect(app.shows("id:strip-clearance")).toBe(false);
  await app.setViewport(500, 700);
  await app.waitFor("id:strip-clearance");
  await app.setViewport(1440, 700);
  await app.waitUntil(() => !app.shows("id:strip-clearance"));
});
