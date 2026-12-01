import { expect, open, test } from "nsh/test";

const FIXTURE = "./taskPrimitives.fixture.tsx";

test("task card: status, tail disclosure, stop press, folded tail", async () => {
  const app = await open(FIXTURE, { platform: "linux", width: 700, height: 800 });
  await app.waitFor("id:task:status >> text:Running");
  expect(app.shows("text:line 1")).toBe(false);
  await app.press("id:task:tail-more");
  await app.waitFor("text:Show less");
  await app.press("label:Stop background task dev server");
  await app.waitFor("text:Stopped: 1");
  expect(app.shows("id:ended:tail")).toBe(false);
  await app.press("id:ended:tail-toggle");
  await app.waitFor("id:ended:tail");
});

test("policy chip: menu picks with the keyboard and read-only disables items", async () => {
  const app = await open(FIXTURE, { platform: "linux", width: 700, height: 800 });
  await app.press("id:policy");
  await app.waitFor("id:policy:off");
  expect(app.enabled("id:policy:classify")).toBe(false);
  await app.press("id:policy:off");
  await app.waitFor("text:Picked: off");
  await app.press("id:toggle-ro");
  await app.press("id:policy");
  await app.waitFor("id:policy:read-only");
  expect(app.enabled("id:policy:allow")).toBe(false);
  await app.keyboard.press("escape");
  await app.waitFor("id:policy:off", { state: "gone" });
});
