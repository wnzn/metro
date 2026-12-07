import { expect, open, test } from "nsh/test";
import { BASE, TOKENS, world } from "../../test/fakeServer";
import { launched } from "../../test/launched";

async function start(f: ReturnType<typeof world>) {
  const app = await open("../../App.tsx", {
    modules: launched(),
    network: f.network as any,
    platform: "linux",
    width: 1200,
    height: 800,
  });
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitFor("id:nav-library");
  return app;
}

test("Create Space and Create room disable while blank and show inline errors", async () => {
  const f = world();
  const postKey = `POST ${BASE}/v1/*`;
  const origPost = f.network[postKey]!;
  f.network[postKey] = (req) => {
    const p = new URL(req.url).pathname;
    if (p === "/v1/spaces") return { status: 400, body: { error: "Space name already taken" } };
    return origPost(req);
  };
  const app = await start(f);
  // Open Library (no composer) and open New Space form.
  await app.press("id:nav-library");
  await app.press("id:new-space-toggle");
  await app.waitFor("id:create-space");
  expect(app.enabled("id:create-space")).toBe(false);
  // Submitting blank via Return shows an inline error inside the form.
  await app.submit("id:new-space-name");
  await app.waitFor("id:new-space-error");
  expect(app.shows("text:Space name can't be empty.")).toBe(true);
  // Typing clears the error and enables Create Space.
  await app.type("id:new-space-name", "Beta");
  await app.waitFor("id:new-space-error", { state: "gone" });
  expect(app.enabled("id:create-space")).toBe(true);
  // Server error on Create Space shows inline right in the form.
  await app.press("id:create-space");
  await app.waitFor("id:new-space-error");
  expect(app.shows("text:/Space name already taken/")).toBe(true);
  // Open a Space and check Create room form.
  await app.press("id:space:acme");
  await app.waitFor("id:new-room-toggle");
  await app.press("id:new-room-toggle");
  await app.waitFor("id:create-room");
  expect(app.enabled("id:create-room")).toBe(false);
  await app.submit("id:new-room-name");
  await app.waitFor("id:new-room-error");
  expect(app.shows("text:Room name can't be empty.")).toBe(true);
  await app.type("id:new-room-name", "design");
  await app.waitFor("id:new-room-error", { state: "gone" });
  expect(app.enabled("id:create-room")).toBe(true);
});

test("app-level notice area shows notices and action errors on Library, Pages, Archive, Scheduled tasks, and DM screens", async () => {
  const f = world();
  const app = await open("./AppFeedback.fixture.tsx", {
    modules: launched(),
    network: f.network as any,
    platform: "linux",
    width: 1200,
    height: 800,
  });
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitFor("id:nav-library");

  for (const nav of ["id:nav-library", "id:nav-pages", "id:nav-schedules", "id:nav-archive", "dm"]) {
    if (nav === "dm") {
      await app.press("id:toggle-navigation");
      await app.press("id:rail-messages");
      await app.press("id:toggle-navigation");
    } else {
      await app.press(nav);
    }
    await app.press("id:trigger-gone-space");
    await app.waitFor("id:notice");
    expect(app.shows("id:notice >> text:That Space isn't available to you any more.")).toBe(true);
    await app.press("id:notice >> text:Dismiss");
    await app.waitFor("id:notice", { state: "gone" });

    await app.press("id:trigger-action-error");
    await app.waitFor("id:action-error");
    expect(app.shows("id:action-error >> text:Something went wrong")).toBe(true);
    await app.press("id:action-error >> text:Dismiss");
    await app.waitFor("id:action-error", { state: "gone" });
  }
});
