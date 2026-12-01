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
  await app.waitFor("text:Show less");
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
  expect(app.shows("label:Agent commands: Ask every time. Change for this Space, works as Ask every time")).toBe(true);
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

test("policy chip: an error stays visible after a pick; busy disables items and ignores opening", async () => {
  const app = await launch();
  await app.press("id:toggle-fail");
  await app.press("id:policy");
  await app.press("id:policy:off");
  await app.waitFor("id:policy:error");
  await app.waitFor("text:The runner or its policy changed.");
  await app.keyboard.press("escape");
  await app.press("id:toggle-busy");
  expect(app.enabled("id:policy")).toBe(true);
  await app.press("id:policy");
  expect(app.shows("id:policy:off")).toBe(false);
});

test("policy chip: read-only disables every item and says why", async () => {
  const app = await launch();
  await app.press("id:toggle-ro");
  await app.press("id:policy");
  await app.waitFor("id:policy:read-only");
  expect(app.enabled("id:policy:allow")).toBe(false);
});
