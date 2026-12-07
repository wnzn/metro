import { expect, open, test } from "nsh/test";

const FIXTURE = "./taskPrimitives.fixture.tsx";
const launch = () => open(FIXTURE, { platform: "linux", width: 700, height: 800 });

test("task card: status, tail disclosure, stop press, folded tail, long command", async () => {
  const app = await launch();
  await app.waitFor("id:task:status >> text:Running");
  expect(app.shows("text:line 1")).toBe(false);
  await app.waitFor("id:task:command-toggle");
  expect(app.shows("id:ended:command-toggle")).toBe(false);
  await app.press("id:task:tail-more");
  await app.waitFor("text:Show Less");
  await app.press("label:Stop background task dev server");
  await app.waitFor("text:Stopped: 1");
  expect(app.shows("id:ended:tail")).toBe(false);
  await app.press("id:ended:tail-toggle");
  await app.waitFor("id:ended:tail");
});

test("task card: a status change with announcements on or off keeps the card live", async () => {
  // NSH's headless harness can't observe announce(); this covers both paths running.
  const app = await launch();
  await app.press("id:end");
  await app.waitFor("id:task:status >> text:Stopping…");
  const again = await launch();
  await again.press("id:toggle-announce");
  await again.press("id:end");
  await again.waitFor("id:task:status >> text:Stopping…");
});

test("policy chip: keyboard pick, stays open, Escape returns focus to the chip", async () => {
  const app = await launch();
  expect(app.shows("label:Agent Commands: Ask every time. Change for this Space, works as Ask every time")).toBe(true);
  await app.keyboard.press("tab");
  await app.keyboard.press("return");
  await app.waitFor("id:policy:allow");
  expect(app.enabled("id:policy:classify")).toBe(false);
  await app.keyboard.press("down");
  await app.keyboard.press("return");
  await app.waitFor("text:Picked: approve");
  expect(app.shows("id:policy:allow")).toBe(true); // closeOnSelect is off
  await app.keyboard.press("escape");
  await app.waitFor("id:policy:allow", { state: "gone" });
  await app.waitFor("text:Menu: closed");
  await app.keyboard.press("return"); // focus is back on the chip: Enter opens it again
  await app.waitFor("id:policy:allow");
});

test("policy chip: a pick goes busy, a second pick is blocked, the error appears with the menu still open", async () => {
  const app = await launch();
  await app.press("id:toggle-slow");
  await app.press("id:policy");
  await app.press("id:policy:off");
  await app.waitFor("text:Saves: 1");
  expect(app.enabled("id:policy:allow")).toBe(false); // busy: items off
  expect(app.shows("text:Saves: 1")).toBe(true);
  expect(app.shows("id:policy:error")).toBe(false);
  await app.press("id:resolve"); // the save fails while the menu is open
  await app.waitFor("id:policy:error");
  await app.waitFor("text:The runner or its policy changed.");
  expect(app.shows("id:policy:allow")).toBe(true); // never closed or reopened
  expect(app.enabled("id:policy:allow")).toBe(true);
});

test("policy chip: busy chip ignores presses that would open the menu", async () => {
  const app = await launch();
  await app.press("id:toggle-slow");
  await app.press("id:policy");
  await app.press("id:policy:off");
  await app.keyboard.press("escape");
  await app.waitFor("id:policy:off", { state: "gone" });
  expect(app.enabled("id:policy")).toBe(true);
  await app.press("id:policy");
  expect(app.shows("id:policy:off")).toBe(false);
});

test("task card: a short command wraps fully when there is no disclosure", async () => {
  const app = await open(FIXTURE, { platform: "linux", width: 260, height: 800 });
  await app.waitFor("id:ended:command");
  expect(app.shows("id:ended:command-toggle")).toBe(false);
});

test("policy chip: read-only disables every item and says why", async () => {
  const app = await launch();
  await app.press("id:toggle-ro");
  await app.press("id:policy");
  await app.waitFor("id:policy:read-only");
  expect(app.enabled("id:policy:allow")).toBe(false);
});
