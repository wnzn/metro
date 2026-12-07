// Sharing disclosures name who sees a person's requests and files: with no
// profile shown to this user they fall back to the stable id, never to a
// vaguer word. (With a visible profile, the screens' own tests assert the
// display name followed by the id.)

import { expect, test } from "nsh/test";
import { disclosedName, nameOf } from "./profileState";
import { spaceModelOptions } from "../space/modelOptions";
import { dataFlowText } from "../library/LibraryView";
import { authorLabel } from "./profileState";

test("a disclosure with no visible profile names the stable id", () => {
  expect(disclosedName("bob", "its owner")).toBe("bob");
  expect(disclosedName(null, "its owner")).toBe("its owner");
  // Reactions, Runs and Usage may be neutral instead.
  expect(nameOf("bob")).toBe("Someone");
});

test("search authors fall back to the name stored with the event", () => {
  expect(authorLabel({ actor: "Bob Tan", actorId: "bob" })).toBe("Bob Tan");
  expect(authorLabel({ actor: "agent" })).toBe("agent");
});

test("model-sharing and data-flow disclosures keep naming the owner", () => {
  const catalog = {
    models: [], chatProviders: [{ providerId: "openai", providerName: "OpenAI", connections: [{
      connectionId: "c1", name: "Bob GPU", ownerId: "bob", owned: false, runsOn: "owner_connection", operator: false, ready: true,
      models: [{ id: "gpt", displayName: "GPT", reasoningEfforts: [], isDefault: true, available: true }],
    }] }],
  } as any;
  const rows = spaceModelOptions(catalog, "none");
  expect(rows[1]!.detail).toContain("Shared by bob: they can see these requests and may pay for them");
  const m = { runsOn: "owner_connection", execution: "device", ownerId: "bob" } as any;
  expect(dataFlowText(m)).toContain("Shared by bob: it runs on the device of bob, so bob can see the files and queries sent and pays for it.");
  expect(dataFlowText({ ...m, execution: "server" })).toContain("whoever runs that endpoint can see the files and queries sent, and bob may pay for it.");
});
