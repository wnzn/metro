// Model routing, connection capabilities and sharing, end to end in the app:
// the real NSH engine against the in-memory fake server. No network.

import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import { BASE, TOKENS, world } from "../../test/fakeServer";
import { launched } from "../../test/launched";
import { withProfiles } from "./profile/test/fixtures";

type F = ReturnType<typeof world>;

async function signIn(f: F, user: string, existing?: App, network: unknown = f.network) {
  const app = existing ?? (await open("../../App.tsx", { modules: launched(), network: network as any, platform: "linux", width: 1200, height: 900 }));
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS[user]!);
  await app.press("id:connect");
  await app.waitFor("id:nav-chat");
  return app;
}

async function settings(app: App, section: "providers" | "routing" | "runners") {
  if (!app.shows(`id:nav-settings:${section}`)) await app.press("id:nav-settings");
  await app.press(`id:nav-settings:${section}`);
  await app.waitFor(`id:${section}-settings`);
}

const text = (app: App) => app.texts().join(" | ");
const puts = (f: F, path: string) => f.posts().filter((p) => p.method === "PUT" && p.path === path);

/** Sign out: close Settings, then the account menu's Sign out. */
async function signOut(app: App) {
  if (app.shows("id:settings-close")) await app.press("id:settings-close");
  await app.press("id:account-menu");
  await app.press("id:disconnect");
}

/** Picks connection `value` in the model picker `id` (its rows are `id:<picker>:<connection id>`). */
async function pick(app: App, id: string, value: string) {
  await app.press(`id:${id}`);
  await app.press(`id:${id}:${value}`);
}

/** Opens a connection's ⋯ menu on Model providers and chooses `item` (e.g. `connection-sharing`). */
async function menu(app: App, connectionId: string, item: string) {
  await app.waitFor(`id:connection-menu:${connectionId}`);
  await app.press(`id:connection-menu:${connectionId}`);
  await app.press(`id:${item}:${connectionId}`);
}

/** Alice's own chat, System One and embeddings connections, Bob's chat connection shared with Acme, and one he keeps private. */
function routingWorld() {
  const f = world();
  f.state.chatInventory = true;
  const chat = f.addConnection("alice", "openai", "Alice OpenAI", "gpt-fixture-2");
  const s1 = f.addConnection("alice", "systemone", "Alice Decisions", "jev-latest");
  const emb = f.addConnection("alice", "custom-embeddings", "Home embeddings", "nomic-embed-text");
  const shared = f.addConnection("bob", "device-openai-compatible", "Bob GPU", "qwen-fixture", { visibility: "spaces", space_ids: ["acme"] });
  shared.models[0]!.display_name = "Bob's Qwen";
  const hidden = f.addConnection("bob", "openai", "Bob private", "gpt-fixture-1");
  return { f, chat, s1, emb, shared, hidden };
}

test("Model routing is off by default and says nothing is sent", async () => {
  const { f } = routingWorld();
  const app = await signIn(f, "alice");
  await settings(app, "routing");
  await app.waitFor("id:routing-dataflow");
  // Confidence is a whole percentage.
  expect(app.value("id:routing-min-route")).toBe("65");
  expect(app.value("id:routing-min-directed")).toBe("35");
  expect(text(app)).toContain("Off: nothing is sent to pick a model.");
  expect(text(app)).toContain("Personal Chat sends directly to your agent.");
  expect(app.shows("id:dataflow-chat-send >> text:/Send starts your Chat agent directly/")).toBe(true);
  expect(app.shows("id:dataflow-chat-note >> text:/without starting an agent or routing a request/")).toBe(true);
  expect(text(app)).toContain("Messages addressed only to people don't start routing or classification.");
  expect(text(app)).toContain("up to eight recent messages or agent replies from the room or thread, including the message that started a reply thread unless deleted");
  expect(app.enabled("id:routing-save")).toBe(false); // nothing changed
  // Section headers are one sentence; the rest is under Learn more, closed until asked.
  // The routing opt-in explains what it sends beside its toggle.
  expect(app.shows("text:Send eligible agent requests to Decisions to pick an answering model. Off by default.")).toBe(true);
  expect(app.shows("id:routing-infer")).toBe(false);
  expect(app.shows("text:/A model you pick for one turn overrides it/")).toBe(false);
  await app.press("id:routing-learn-more:toggle");
  await app.waitFor("text:/A model you pick for one turn overrides it/");
  expect(app.shows("id:dataflow-addressing >> text:/This never applies to personal Chat/")).toBe(true);
  await app.press("id:classifier-learn-more:toggle");
  await app.waitFor("text:Typed questions: Noul, choice and score.");
  expect(f.posts().some((p) => p.path === "/v1/model-routing")).toBe(false);
});

test("pickers offer only models of their capability that I can use, mine and shared ones; a use case routes to a shared model", async () => {
  const { f, chat, s1, emb, shared, hidden } = routingWorld();
  const app = await signIn(f, "alice");
  await settings(app, "routing");
  await app.waitFor("id:routing-classifier");

  // Turning routing on without a classifier is refused before any request.
  await app.press("id:routing-enabled");
  await app.press("id:routing-save");
  await app.waitFor("text:Choose a Decisions classifier to use model routing.");
  expect(puts(f, "/v1/model-routing")).toHaveLength(0);

  // The classifier picker lists System One connections only.
  await app.press("id:routing-classifier");
  await app.waitFor(`id:routing-classifier:${s1.id}`);
  // Grouped by provider; the connection's name first, its model and whose it is beneath.
  expect(app.shows(`id:routing-classifier:${s1.id} >> text:Alice Decisions`)).toBe(true);
  expect(app.shows(`id:routing-classifier:${s1.id} >> text:jev-latest · Yours`)).toBe(true);
  expect(app.shows("id:routing-classifier-group:Decisions")).toBe(true);
  expect(app.shows(`id:routing-classifier:${chat.id}`)).toBe(false);
  expect(app.shows(`id:routing-classifier:${emb.id}`)).toBe(false);
  await app.press(`id:routing-classifier:${s1.id}`);

  // A use case answered by Bob's shared connection; his private one is never offered.
  await app.press("id:routing-add-case");
  await app.type("id:case-label:0", "Code review");
  await app.type("id:case-description:0", "Reviewing a diff or a pull request");
  await app.press("id:case-model:0");
  await app.waitFor(`id:case-model:0:${shared.id}`);
  // A shared one says whose it is and that they see the requests. With no profile visible, the disclosure falls back to the stable id; it never gets vaguer.
  expect(app.shows(`id:case-model:0:${shared.id} >> text:Bob's Qwen · Shared by bob, who can see these requests · Shared Spaces only, not personal Chat`)).toBe(true);
  expect(f.state.log.some((r) => r.path === "/v1/models/available?scope=any" && r.user === "alice")).toBe(true);
  expect(app.shows(`id:case-model:0:${hidden.id}`)).toBe(false);
  expect(app.shows(`id:case-model:0:${s1.id}`)).toBe(false); // not offered: not a chat model
  await app.press(`id:case-model:0:${shared.id}`);

  await pick(app, "routing-embedding", emb.id);
  await app.clear("id:routing-min-route");
  await app.type("id:routing-min-route", "70");

  // What goes where, from what is chosen, in short rows.
  const fact = (row: string, value: string) => app.shows(`id:dataflow-${row}-facts >> text:${value}`);
  expect(fact("routing", "That message's text, and your use-case names and descriptions")).toBe(true);
  expect(fact("routing", "“Alice Decisions” (TypeSafe Decisions)")).toBe(true);
  expect(fact("routing", "The Metro server calls it with your settings")).toBe(true);
  expect(fact("search", "/other members' messages there included/")).toBe(true);
  expect(fact("search", "/“Home embeddings”/")).toBe(true);
  expect(fact("search", "Each query and its top results (at most 10) also go to the classifier")).toBe(true);
  expect(fact("search", "Classifier")).toBe(true);

  await app.press("id:routing-save");
  await app.waitFor("id:routing-notice");
  expect(text(app)).toContain("Saved. Use-case routing is on (1 use case).");
  expect(puts(f, "/v1/model-routing").at(-1)?.body).toEqual({
    enabled: true,
    infer_addressing: false,
    classifier_id: s1.id,
    embedding_id: emb.id,
    default_chat_id: null,
    min_directedness: 0.35,
    min_route_probability: 0.7,
    cases: [{ key: "code_review", label: "Code review", description: "Reviewing a diff or a pull request", connection_id: shared.id }],
  });
  expect(app.enabled("id:routing-save")).toBe(false);

  // Coming back shows what was saved.
  await app.press("id:settings-close");
  await settings(app, "routing");
  await app.waitFor("id:case-label:0");
  expect(app.value("id:case-label:0")).toBe("Code review");
  expect(app.value("id:routing-min-route")).toBe("70");
});

test("the legacy Chat opt-in is hidden and round-trips; Space classification confidence remains editable", async () => {
  const { f, s1 } = routingWorld();
  f.state.routing.set("alice", { enabled: false, infer_addressing: true, classifier_id: null, embedding_id: null, default_chat_id: null, min_directedness: 0.85, min_route_probability: 0.65, cases: [] });
  const app = await signIn(f, "alice");
  await settings(app, "routing");
  await app.waitFor("id:addressing-group");
  expect(app.shows("id:routing-infer")).toBe(false);
  expect(app.enabled("id:routing-save")).toBe(false);
  expect(app.shows("id:addressing-group >> text:/Turn classification on or off in each Space/")).toBe(true);
  await pick(app, "routing-classifier", s1.id);
  // A percentage below the floor, or not a whole number, can't be saved.
  await app.clear("id:routing-min-directed");
  await app.type("id:routing-min-directed", "2");
  await app.waitFor("id:routing-min-directed-error");
  expect(app.shows("text:Enter a whole number from 20 to 100.")).toBe(true);
  expect(app.enabled("id:routing-save")).toBe(false);
  await app.clear("id:routing-min-directed");
  await app.type("id:routing-min-directed", "0.9");
  expect(app.enabled("id:routing-save")).toBe(false);
  await app.clear("id:routing-min-directed");
  await app.type("id:routing-min-directed", "90");
  expect(app.shows("id:routing-min-directed-error")).toBe(false);
  await app.press("id:routing-save");
  await app.waitFor("id:routing-notice");
  expect(puts(f, "/v1/model-routing").at(-1)?.body).toMatchObject({ enabled: false, infer_addressing: true, classifier_id: s1.id, min_directedness: 0.9, cases: [] });
});

test("a model whose share was revoked is flagged and can't be saved", async () => {
  const { f, s1, shared } = routingWorld();
  f.state.routing.set("alice", {
    enabled: true,
    infer_addressing: false,
    classifier_id: s1.id,
    embedding_id: null,
    default_chat_id: null,
    min_directedness: 0.85,
    min_route_probability: 0.65,
    cases: [{ key: "gpu", label: "Heavy jobs", description: "", connection_id: shared.id }],
  });
  shared.share = { visibility: "personal", space_ids: [] }; // Bob stopped sharing
  const app = await signIn(f, "alice");
  await settings(app, "routing");
  await app.waitFor("id:case-missing:0");
  expect(app.shows("id:routing-unsaved")).toBe(false);
  expect(app.enabled("id:routing-save")).toBe(false);
  await app.clear("id:routing-min-route");
  await app.type("id:routing-min-route", "80");
  await app.press("id:routing-save");
  await app.waitFor("text:The model for “Heavy jobs” isn't available to you any more. Choose another one.");
  expect(puts(f, "/v1/model-routing")).toHaveLength(0);
});

test("a revoked fallback stays unavailable until the person explicitly clears and saves it", async () => {
  const { f, s1, chat, shared } = routingWorld();
  f.state.routing.set("alice", {
    enabled: true, infer_addressing: false, classifier_id: s1.id, embedding_id: null,
    default_chat_id: shared.id, min_directedness: 0.85, min_route_probability: 0.65,
    cases: [{ key: "review", label: "Review", description: "", connection_id: chat.id }],
  });
  shared.share = { visibility: "personal", space_ids: [] };
  const app = await signIn(f, "alice");
  await settings(app, "routing");
  await app.waitFor("id:routing-default-chat-missing");
  expect(app.shows("id:routing-default-chat >> text:Unavailable selection")).toBe(true);
  expect(app.shows("id:routing-default-chat >> text:Your default chat connection")).toBe(false);
  expect(app.enabled("id:routing-save")).toBe(false);
  expect(f.state.routing.get("alice")?.default_chat_id).toBe(shared.id);
  await app.press("id:routing-default-chat-clear");
  await app.waitFor("text:Your default chat connection");
  expect(puts(f, "/v1/model-routing")).toHaveLength(0);
  await app.press("id:routing-save");
  await app.waitFor("id:routing-notice");
  expect(puts(f, "/v1/model-routing").at(-1)?.body).toMatchObject({ default_chat_id: null, enabled: true });
});

test("a server without model routing says so", async () => {
  const { f } = routingWorld();
  f.state.noRouting = true;
  const app = await signIn(f, "alice");
  await settings(app, "routing");
  await app.waitFor("id:routing-unsupported");
});

test("a late routing answer never lands in the next user's session", async () => {
  const { f, s1 } = routingWorld();
  f.state.routing.set("alice", { enabled: false, infer_addressing: true, classifier_id: s1.id, embedding_id: null, default_chat_id: null, min_directedness: 0.55, min_route_probability: 0.6, cases: [] });
  f.state.delays.set("/v1/model-routing", 600);
  const app = await signIn(f, "alice");
  await app.press("id:nav-settings");
  await app.press("id:nav-settings:routing");
  // Sign out (in the account menu, under the Settings modal) while GET /v1/model-routing is on its way.
  await app.press("id:settings-close");
  await app.press("id:account-menu");
  await app.press("id:disconnect");
  f.state.delays.delete("/v1/model-routing");
  await signIn(f, "bob", app);
  await settings(app, "routing");
  await app.waitFor("id:routing-min-directed");
  await app.wait(800);
  expect(app.value("id:routing-min-directed")).toBe("35");
});

// ------------------------------------------------------------------ capabilities and sharing

test("each capability has its own default; a Decisions connection never becomes the chat default", async () => {
  const { f, chat, s1, emb } = routingWorld();
  const app = await signIn(f, "alice");
  await settings(app, "providers");
  await app.waitFor(`id:connection:${chat.id}`);
  // One group per capability, each with its own Default tag.
  expect(app.shows(`id:connection-group:chat >> id:connection:${chat.id}:default`)).toBe(true);
  expect(app.shows(`id:connection-group:system_one >> id:connection:${s1.id}:default`)).toBe(true);
  expect(app.shows(`id:connection-group:embeddings >> id:connection:${emb.id}:default`)).toBe(true);
  const s1b = f.addConnection("alice", "device-systemone", "Laptop Decisions", "jev-latest");
  await app.press("id:settings-close");
  await settings(app, "providers");
  await app.waitFor(`id:connection-group:system_one >> id:connection:${s1b.id}`);
  expect(app.shows(`id:connection:${s1b.id}:default`)).toBe(false);
  expect(app.shows(`id:connection-make-default:${s1b.id}`)).toBe(false); // inside the ⋯ menu
  await menu(app, s1b.id, "connection-make-default");
  await app.waitUntil(() => f.state.connections.get(s1b.id)!.is_default);
  await app.waitFor(`id:connection:${s1b.id}:default`);
  expect(app.shows(`id:connection:${s1.id}:default`)).toBe(false);
  expect(f.state.connections.get(chat.id)!.is_default).toBe(true);
  expect(app.shows(`id:connection:${chat.id}:default`)).toBe(true);
});

test("the provider list filters by capability; an embeddings endpoint that can't list models needs a model ID", async () => {
  const { f } = routingWorld();
  const app = await signIn(f, "alice");
  await settings(app, "providers");
  // The capability filter lives in the Add connection picker.
  await app.press("id:provider-picker");
  await app.waitFor("id:provider-capability");
  await app.press("id:provider-capability:embeddings");
  await app.press("id:provider-picker"); // pressing Add connection again keeps the filter
  // Only providers with an embeddings way are offered; OpenAI keeps just that way.
  await app.waitFor("id:provider-picker:custom");
  expect(app.shows("id:provider-picker:openai")).toBe(true);
  expect(app.shows("id:provider-picker:systemone")).toBe(false);
  expect(app.shows("id:provider-picker:anthropic")).toBe(false);
  await app.press("id:provider-picker:custom");
  await app.waitFor("id:provider:custom-embeddings");
  expect(app.shows("id:provider:custom")).toBe(false); // the chat way is filtered out
  expect(app.shows("id:provider:device-embeddings")).toBe(true);
  await app.press("id:provider:custom-embeddings");
  await app.waitFor("id:server-form");
  expect(app.shows("id:provider-save >> text:Save")).toBe(true); // nothing to list
  expect(app.shows("id:provider-model-thinking:toggle")).toBe(false); // thinking options are for chat models
  await app.press("id:provider-url:http://127.0.0.1:11434/v1");
  const before = f.posts().length;
  await app.press("id:provider-save");
  await app.waitFor("text:This provider can't list its models: add the model ID it documents.");
  expect(f.posts().length).toBe(before);
  await app.type("id:provider-model-id", "nomic-embed-text");
  await app.press("id:provider-model-save");
  await app.waitFor("id:provider-model-draft:nomic-embed-text");
  await app.press("id:provider-save");
  await app.waitUntil(() => [...f.state.connections.values()].some((c) => c.name === "Self-hosted embeddings (OpenAI-compatible)" && c.capability === "embeddings"));
});

test("the owner shares a connection with chosen Spaces, others can use it without seeing its key, and the owner revokes it", async () => {
  const { f, chat } = routingWorld();
  // Profiles are visible between people who share a Space: the disclosure names the owner and keeps the id.
  const app = await signIn(f, "alice", undefined, withProfiles(f).network);
  await settings(app, "providers");
  await menu(app, chat.id, "connection-sharing");
  await app.waitFor(`id:sharing-visibility:${chat.id}`);
  expect(text(app)).toContain("Only you can use it. This is the default.");
  await app.press(`id:sharing-visibility:${chat.id}:spaces`);
  await app.waitFor(`id:sharing-space:${chat.id}:acme`);
  expect(app.shows(`id:sharing-space:${chat.id}:side`)).toBe(true); // only Spaces I'm in
  await app.press(`id:sharing-save:${chat.id}`);
  await app.waitFor("text:Pick at least one Space, or choose Only me.");
  await app.press(`id:sharing-space:${chat.id}:acme`);
  expect(text(app)).toContain("You See Their Requests and May Pay for Them");
  expect(text(app)).toContain("As the owner of the endpoint, you can see what they send, and you may pay for their use. They never see its base URL, key, sign-in or device token, and can't manage it.");
  await app.press(`id:sharing-save:${chat.id}`);
  await app.waitFor(`id:sharing-notice:${chat.id}`);
  expect(puts(f, `/v1/providers/${chat.id}/sharing`).at(-1)?.body).toEqual({ visibility: "spaces", space_ids: ["acme"] });
  expect(text(app)).toContain("Members of Acme can now use “Alice OpenAI”.");
  await app.waitFor(`id:connection-heading:${chat.id}:status >> text:/Shared with Spaces/`);
  expect(text(app)).not.toContain("sk-fixture-not-real");

  // Bob (in Acme) can pick it, never read it; Carol (in no Space with Alice) can't see it.
  await signOut(app);
  await signIn(f, "bob", app);
  await settings(app, "routing");
  await app.press("id:routing-add-case");
  await app.press("id:case-model:0");
  await app.waitFor(`id:case-model:0:${chat.id}`);
  expect(app.shows(`id:case-model:0:${chat.id} >> text:gpt-fixture-2 · Shared by Alice Moreno (alice), who can see these requests · Shared Spaces only, not personal Chat`)).toBe(true);
  expect(text(app)).not.toContain("sk-fixture-not-real");
  await signOut(app);
  await signIn(f, "carol", app);
  await settings(app, "routing");
  await app.press("id:routing-add-case");
  await app.press("id:case-model:0");
  expect(app.shows(`id:case-model:0:${chat.id}`)).toBe(false);

  // Alice makes it private again.
  await signOut(app);
  await signIn(f, "alice", app);
  await settings(app, "providers");
  await menu(app, chat.id, "connection-sharing");
  await app.waitFor(`id:sharing-visibility:${chat.id}`);
  await app.press(`id:sharing-visibility:${chat.id}:personal`);
  await app.press(`id:sharing-save:${chat.id}`);
  await app.waitFor(`id:sharing-notice:${chat.id}`);
  expect(text(app)).toContain("“Alice OpenAI” is private again. Nobody else can use it from now on.");
  expect(f.state.connections.get(chat.id)!.share.visibility).toBe("personal");
  await app.press(`id:sharing-close:${chat.id}`);
  await app.waitFor(`id:sharing-section:${chat.id} >> text:Only you can use it.`);
});

test("a ChatGPT sign-in is shared only as a bring-your-own preset; a device share says it runs on the owner's computer", async () => {
  const f = world();
  const oauth = f.addConnection("alice", "device-openai-oauth", "My ChatGPT", "gpt-sub");
  const gpu = f.addConnection("alice", "device-openai-compatible", "Desk GPU", "qwen-fixture");
  const app = await signIn(f, "alice");
  await settings(app, "providers");
  await menu(app, oauth.id, "connection-sharing");
  await app.waitFor(`id:sharing-preset:${oauth.id}`);
  expect(text(app)).toContain("Your ChatGPT sign-in and plan can't be shared or lent.");
  await app.press(`id:sharing-visibility:${oauth.id}:organization`);
  expect(app.shows(`id:sharing-save:${oauth.id} >> text:Share Preset with the Organization`)).toBe(true);
  expect(text(app)).toContain("Their requests go to their own sign-in, never through yours.");

  await app.press("id:connection-back");
  await menu(app, gpu.id, "connection-sharing"); // one panel at a time
  await app.waitFor(`id:sharing-visibility:${gpu.id}`);
  expect(app.shows(`id:sharing:${oauth.id}`)).toBe(false);
  await app.press(`id:sharing-visibility:${gpu.id}:organization`);
  expect(text(app)).toContain("your computer and your metro-connector (their requests fail while it's offline)");
  expect(text(app)).toContain("As the owner of the device, you can see what they send, and you may pay for their use.");
});

// ------------------------------------------------------------------ navigation

test("Search is at the top of every page and Scheduled Prompts is a sidebar destination, both with no Space", async () => {
  const f = world();
  const app = await signIn(f, "carol");
  expect(app.shows("id:nav-search")).toBe(false); // no second way into Search
  await app.waitFor("id:top-search");
  await app.type("id:top-search", "pricing");
  await app.wait(300);
  // Typing may ask Metro for literal quick matches (/v1/search/quick); it never runs the semantic search or indexing.
  expect(f.posts().some((p) => p.path === "/v1/search" || p.path === "/v1/search/index")).toBe(false);
  await app.submit("id:top-search"); // Return opens Search
  await app.waitFor("id:search-view");
  expect(app.shows("id:nav-schedules >> text:Scheduled Prompts")).toBe(true);
  await app.press("id:nav-schedules");
  await app.waitFor("id:schedules-page >> text:Scheduled Prompts");
  await app.waitFor("id:search-view", { state: "gone" });
  expect(app.shows("id:top-search")).toBe(true);
  expect(app.value("id:top-search")).toBe("pricing");
  await app.press("id:nav-chat");
  await app.waitFor("id:onboarding");
  expect(app.shows("id:top-search")).toBe(true);
});

test("in the narrowest window routing consent, Save and the runner controls stay reachable", async () => {
  const { f } = routingWorld();
  const app = await open("../../App.tsx", { modules: launched(), network: f.network as any, platform: "linux", width: 720, height: 560 });
  await signIn(f, "alice", app);
  await settings(app, "routing");
  await app.waitFor("id:routing-enabled");
  // Consent sits beside the routing toggle, not behind hover or a disclosure.
  expect(app.shows("text:Send eligible agent requests to Decisions to pick an answering model. Off by default.")).toBe(true);
  await app.press("id:routing-enabled");
  expect(app.shows("id:routing-save")).toBe(true); // the fixed footer
  expect(app.enabled("id:routing-save")).toBe(true);
  expect(app.shows("id:dataflow-addressing >> text:/This never applies to personal Chat/")).toBe(true);
  await app.press("id:routing-revert");
  expect(app.shows("id:dataflow-websearch >> text:/your most recently seen online web device on this server, regardless of the model connection/")).toBe(true);
  expect(app.shows("id:dataflow-websearch >> text:/Contacted providers may receive queries, page URLs and options like keywords or page focus/")).toBe(true);
  await app.press("id:dataflow-websearch >> label:Open Web Search");
  await app.waitFor("id:websearch-settings");
  await settings(app, "runners");
  await app.press("id:runner-add-toggle");
  await app.waitFor("id:runner-name");
  expect(app.shows("id:add-runner")).toBe(true);
  expect(app.shows("text:You'll get its token once, with the steps to start it.")).toBe(true);
});

test("switching tabs or closing Settings asks before discarding an unsaved Model Choices draft", async () => {
  const { f } = routingWorld();
  const app = await signIn(f, "alice");
  await settings(app, "routing");
  await app.waitFor("id:routing-enabled");
  await app.press("id:routing-enabled");
  await app.waitFor("id:routing-unsaved");

  // Switching to another Settings tab asks first; Keep Editing preserves the draft.
  await app.press("id:nav-settings:profile");
  await app.waitFor("id:settings-unsaved-guard");
  await app.press("id:settings-unsaved-keep");
  await app.waitFor("id:settings-unsaved-guard", { state: "gone" });
  expect(app.shows("id:routing-settings")).toBe(true);
  expect(app.shows("id:routing-unsaved")).toBe(true);

  // Closing Settings also asks; Discard Changes leaves and drops the draft.
  await app.press("id:settings-close");
  await app.waitFor("id:settings-unsaved-guard");
  await app.press("id:settings-unsaved-discard");
  await app.waitFor("id:settings-dialog", { state: "gone" });
});
