// A Space's runner folder (Settings › Runner): the row for the owner and for a
// member, Change Folder… with its folder browser, and Use Default, against the
// shared fake server plus this lane's folder routes (./test/folderFake.ts).
// Fake tokens and paths only.

import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import { ApiError } from "../../api/client";
import { FOLDER_ASSIGNMENT_CHANGED, FOLDER_UPDATE_REQUIRED, folderRefusal, parseFolderListing, parseFolderView } from "../../api/spaces";
import { BASE, TOKENS } from "../../../test/fakeServer";
import { launched } from "../../../test/launched";
import { spaceWorld } from "./test/fixtures";
import { folderFake } from "./test/folderFake";
import type { FakeFolder } from "./test/folderFake";
import { FOLDER_CHANGE_EFFECT, FOLDER_ORGANIZATION_NOTE, folderRowModel, joinPath, pathCrumbs } from "./folderState";

type Init = { folder?: FakeFolder; support?: string; organization?: boolean; holds?: boolean };

async function runnerPage(user: "alice" | "bob", init: Init = {}, manual = false) {
  const w = spaceWorld();
  const fake = folderFake(w.f as any, "acme", init);
  w.network = { ...fake.net, ...w.network };
  const app = await open("./test/Harness.tsx", { modules: launched(), network: w.network as any, platform: "linux", width: 1280, height: 900, ...(manual ? { clock: {} } : {}) });
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS[user]!);
  await app.press("id:connect");
  await app.waitFor("id:h-space-settings");
  await app.waitFor("id:space:acme");
  await app.press("id:space:acme");
  await app.waitFor("id:room-title");
  await app.press("id:h-space-settings");
  await app.waitFor("id:space-settings");
  await app.press("id:space-settings-tab:runner");
  await app.waitFor("id:space-runner-folder-summary");
  return { w, fake, app };
}

const ids = {
  summary: "id:space-runner-folder-summary", path: "id:space-runner-folder-path", change: "id:space-runner-folder-change",
  use: "id:space-runner-folder-default", problem: "id:space-runner-folder-problem",
  dialog: "id:space-runner-folder-dialog", input: "id:space-runner-folder-dialog-input", choose: "id:space-runner-folder-dialog-choose",
  refusal: "id:space-runner-folder-dialog-refusal",
};
const words = (app: App) => app.texts().join(" | ");

test("the owner sees Default, with Change Folder… and no Use Default", async () => {
  const { app } = await runnerPage("alice");
  expect(app.texts()).toContain("Default");
  expect(app.shows(ids.path)).toBe(false);
  expect(app.enabled(ids.change)).toBe(true);
  expect(app.shows(ids.use)).toBe(false);
  expect(app.texts()).toContain("Change Folder…");
});

test("the owner sees a custom folder's path, with Use Default; a member sees only Custom folder", async () => {
  const folder = { custom: true as const, path: "/home/me/projects/metro" };
  const owner = await runnerPage("alice", { folder });
  expect(owner.app.texts()).toContain("Custom folder");
  expect(owner.app.texts()).toContain("/home/me/projects/metro");
  expect(owner.app.shows(ids.use)).toBe(true);
  expect(owner.app.texts()).toContain("Use Default");
  const member = await runnerPage("bob", { folder });
  expect(member.app.texts()).toContain("Custom folder");
  expect(words(member.app)).not.toContain("/home/me");
  expect(member.app.shows(ids.change)).toBe(false);
  expect(member.app.shows(ids.use)).toBe(false);
});

test("a member of a Space on the default folder sees Default and no buttons", async () => {
  const { app } = await runnerPage("bob");
  expect(app.texts()).toContain("Default");
  expect(app.shows(ids.change)).toBe(false);
});

test("a stale folder shows the server's problem and offers Change Folder… and Use Default", async () => {
  const problem = "The folder chosen for this Space can't be used any more. Choose another one.";
  const { app } = await runnerPage("alice", { folder: { custom: true, stale: true, problem } });
  expect(app.texts()).toContain(`Jobs fail until this is fixed: ${problem}`);
  expect(app.enabled(ids.change)).toBe(true);
  expect(app.shows(ids.use)).toBe(true);
  expect(app.texts()).not.toContain("Default");
  const member = await runnerPage("bob", { folder: { custom: true, stale: true, problem } });
  expect(member.app.texts()).toContain(`Jobs fail until this is fixed: ${problem}`);
  expect(member.app.shows(ids.change)).toBe(false);
});

test("a runner that can't serve folders says to update it and disables both buttons", async () => {
  const { app } = await runnerPage("alice", { support: "unsupported", folder: { custom: true, path: "/home/me/projects" } });
  expect(app.texts()).toContain("Update this runner to choose a folder.");
  expect(app.enabled(ids.change)).toBe(false);
  expect(app.enabled(ids.use)).toBe(false);
});

test("a server that holds no folders shows no folder row", async () => {
  const w = spaceWorld();
  const fake = folderFake(w.f as any, "acme", { holds: false });
  w.network = { ...fake.net, ...w.network };
  const app = await open("./test/Harness.tsx", { modules: launched(), network: w.network as any, platform: "linux", width: 1280, height: 900 });
  await app.clear("id:server-url");
  await app.type("id:server-url", BASE);
  await app.type("id:access-token", TOKENS.alice!);
  await app.press("id:connect");
  await app.waitFor("id:space:acme");
  await app.press("id:space:acme");
  await app.waitFor("id:room-title");
  await app.press("id:h-space-settings");
  await app.press("id:space-settings-tab:runner");
  await app.waitFor("id:space-runner-status >> text:/Attached/");
  expect(app.shows(ids.summary)).toBe(false);
});

test("Change Folder… browses directories only, disables unusable ones, and Choose names the revision read when it opened", async () => {
  const { app, fake } = await runnerPage("alice", {}, true);
  const before = fake.calls("GET").length;
  expect(fake.calls("POST", "/folders/browse")).toEqual([]);
  await app.press(ids.change);
  await app.clock!.runFor(600);
  await app.waitFor("id:space-runner-folder-dialog-entry:projects");
  // The dialog read the assignment once, and listed the starting folder once.
  expect(fake.calls("GET").length).toBe(before + 1);
  expect(fake.calls("POST", "/folders/browse").map((l) => l.body)).toEqual([{}]);
  expect(app.texts()).toContain("projects/");
  expect(app.texts()).toContain("Library/");
  expect(app.shows("id:space-runner-folder-dialog-entry:Library")).toBe(true);
  // Unusable: shown with its reason, and pressing it lists nothing.
  expect(app.texts()).toContain("Metro can't use this folder.");
  await app.press("id:space-runner-folder-dialog-entry:Library").catch(() => {});
  expect(fake.calls("POST", "/folders/browse").length).toBe(1);
  expect(app.shows("id:space-runner-folder-dialog-entry:notes")).toBe(true);
  expect(words(app)).toContain("Changing the folder moves no files");
  expect(words(app)).toContain(FOLDER_CHANGE_EFFECT);
  // Opening a directory lists it and puts its path in the field.
  await app.press("id:space-runner-folder-dialog-entry:projects");
  await app.waitFor("id:space-runner-folder-dialog-entry:metro");
  expect(app.value(ids.input)).toBe("/home/me/projects");
  expect(fake.calls("POST", "/folders/browse").map((l) => l.body)).toEqual([{}, { path: "/home/me/projects" }]);
  await app.press("id:space-runner-folder-dialog-entry:metro");
  await app.waitFor("id:space-runner-folder-dialog-empty");
  expect(app.value(ids.input)).toBe("/home/me/projects/metro");
  // A breadcrumb goes back up.
  await app.press("id:space-runner-folder-dialog-crumb:2");
  await app.waitFor("id:space-runner-folder-dialog-entry:projects");
  // Nothing polls: minutes pass with no more reads.
  const reads = fake.st.log.length;
  await app.clock!.runFor(120_000);
  expect(fake.st.log.length).toBe(reads);
  // Choose.
  await app.press("id:space-runner-folder-dialog-entry:projects");
  await app.waitFor("id:space-runner-folder-dialog-entry:metro");
  await app.press(ids.choose);
  await app.waitFor(ids.dialog, { state: "gone" });
  expect(fake.calls("POST", "/folder").map((l) => l.body)).toEqual([{ folder: "/home/me/projects", assignment_revision: "5" }]);
  await app.waitFor(ids.path);
  expect(app.texts()).toContain("/home/me/projects");
  expect(app.texts()).toContain("Custom folder");
  expect(app.shows(ids.use)).toBe(true);
});

test("the server's refusal is shown as it said it, and the dialog stays open", async () => {
  const { app, fake } = await runnerPage("alice");
  fake.st.refuse.set("/home/me/projects", "That folder overlaps another assignment's folder.");
  await app.press(ids.change);
  await app.waitFor("id:space-runner-folder-dialog-entry:projects");
  await app.press("id:space-runner-folder-dialog-entry:projects");
  await app.waitFor("id:space-runner-folder-dialog-entry:metro");
  await app.press(ids.choose);
  await app.waitFor(ids.refusal);
  expect(app.texts()).toContain("That folder overlaps another assignment's folder.");
  expect(app.shows(ids.dialog)).toBe(true);
  expect(app.shows("id:space-runner-folder-dialog-refresh")).toBe(false);
  // Nothing changed, and it didn't fall back to the default.
  expect(fake.st.folder).toEqual({ custom: false });
  // Typing another path and choosing again works, and clears the refusal.
  await app.clear(ids.input);
  await app.type(ids.input, "/home/me/notes");
  await app.press(ids.choose);
  await app.waitFor(ids.dialog, { state: "gone" });
  expect(fake.st.folder).toEqual({ custom: true, path: "/home/me/notes" });
});

test("a changed assignment says nothing was changed, and Refresh reads the new revision", async () => {
  const { app, fake } = await runnerPage("alice");
  await app.press(ids.change);
  await app.waitFor("id:space-runner-folder-dialog-entry:projects");
  fake.st.revision = 9; // Someone else changed the assignment while the dialog was open.
  await app.clear(ids.input);
  await app.type(ids.input, "/home/me/notes");
  await app.press(ids.choose);
  await app.waitFor(ids.refusal);
  expect(app.texts()).toContain(FOLDER_ASSIGNMENT_CHANGED);
  expect(fake.st.folder).toEqual({ custom: false });
  expect(fake.calls("POST", "/folder").map((l) => l.body.assignment_revision)).toEqual(["5"]);
  await app.press("id:space-runner-folder-dialog-refresh");
  await app.waitFor(ids.refusal, { state: "gone" });
  await app.waitFor("id:space-runner-folder-dialog-entry:projects");
  await app.clear(ids.input);
  await app.type(ids.input, "/home/me/notes");
  await app.press(ids.choose);
  await app.waitFor(ids.dialog, { state: "gone" });
  expect(fake.calls("POST", "/folder").map((l) => l.body.assignment_revision)).toEqual(["5", "9"]);
  expect(fake.st.folder).toEqual({ custom: true, path: "/home/me/notes" });
});

test("browse shows the update prompt when a runner loses folder support", async () => {
  const { app, fake } = await runnerPage("alice");
  await app.press(ids.change);
  await app.waitFor("id:space-runner-folder-dialog-entry:projects");
  fake.st.support = "unsupported";
  await app.press("id:space-runner-folder-dialog-entry:projects");
  await app.waitFor("id:space-runner-folder-dialog-browse-error");
  expect(app.texts()).toContain(FOLDER_UPDATE_REQUIRED);
});

test("an organization runner's dialog says its operator sees the folder; a personal runner's doesn't", async () => {
  const org = await runnerPage("alice", { organization: true });
  await org.app.press(ids.change);
  await org.app.waitFor("id:space-runner-folder-dialog-organization");
  expect(org.app.texts()).toContain(FOLDER_ORGANIZATION_NOTE);
  expect(FOLDER_ORGANIZATION_NOTE).toContain("operator can see everything in the folder");
  expect(FOLDER_ORGANIZATION_NOTE).toContain("may limit which folders can be chosen");
  const personal = await runnerPage("alice");
  await personal.app.press(ids.change);
  await personal.app.waitFor("id:space-runner-folder-dialog-entry:projects");
  expect(personal.app.shows("id:space-runner-folder-dialog-organization")).toBe(false);
});

test("Use Default confirms with what it does, then clears with the revision it read", async () => {
  const { app, fake } = await runnerPage("alice", { folder: { custom: true, path: "/home/me/notes" } });
  await app.press(ids.use);
  expect(words(app)).toContain(FOLDER_CHANGE_EFFECT);
  expect(fake.calls("POST", "/folder/clear")).toEqual([]);
  await app.press(`${ids.use}:confirm`);
  await app.waitFor(ids.path, { state: "gone" });
  expect(fake.calls("POST", "/folder/clear").map((l) => l.body)).toEqual([{ assignment_revision: "5" }]);
  expect(app.texts()).toContain("Default");
  expect(app.shows(ids.use)).toBe(false);
});

test("Use Default against a changed assignment says nothing was changed", async () => {
  const { app, fake } = await runnerPage("alice", { folder: { custom: true, path: "/home/me/notes" } });
  fake.st.revision = 8;
  await app.press(ids.use);
  await app.press(`${ids.use}:confirm`);
  await app.waitFor(`text:${FOLDER_ASSIGNMENT_CHANGED}`);
  expect(fake.st.folder).toEqual({ custom: true, path: "/home/me/notes" });
});

test("a folder change refreshes the runner so Detach uses the new revision", async () => {
  const { app, fake } = await runnerPage("alice");
  await app.press(ids.change);
  await app.waitFor("id:space-runner-folder-dialog-entry:notes");
  const reads = fake.calls("GET").length;
  await app.clear(ids.input);
  await app.type(ids.input, "/home/me/notes");
  await app.press(ids.choose);
  await app.waitFor(ids.dialog, { state: "gone" });
  // The page read the assignment again after the change (its own read, and the row's).
  await app.waitUntil(() => fake.calls("GET").length >= reads + 2);
  expect(app.texts()).toContain("Custom folder");
});

// ---------------------------------------------------------------- pure

test("the row model: owner, member, stale, update required and a server without folders", () => {
  const view = (folder: any, extra: any = {}) => parseFolderView({ runner: { id: "r", name: "Laptop", visibility: "personal" }, assignment_revision: "5", folder_support: "supported", folder, ...extra });
  expect(folderRowModel(view(undefined), true)).toBeNull();
  expect(folderRowModel(null, true)).toBeNull();
  expect(folderRowModel(view({ custom: false }), true)).toMatchObject({ summary: "Default", path: null, canChange: true, offerUseDefault: false });
  expect(folderRowModel(view({ custom: true, path: "/a/b" }), true)).toMatchObject({ summary: "Custom folder", path: "/a/b", canUseDefault: true });
  // A member never gets a path or buttons, even if one were sent.
  expect(folderRowModel(view({ custom: true, path: "/a/b" }), false)).toMatchObject({ summary: "Custom folder", path: null, canChange: false, offerUseDefault: false });
  expect(folderRowModel(view({ custom: true, stale: true, problem: "gone" }), true)).toMatchObject({ problem: "gone", canChange: true, canUseDefault: true });
  expect(folderRowModel(view({ custom: true, path: "/a/b" }, { folder_support: "unsupported" }), true)).toMatchObject({
    summary: "Update this runner to choose a folder.", updateRequired: true, canChange: false, canUseDefault: false, offerUseDefault: true,
  });
  // A Chat goes back to its default folder like a Space (the Chat's row passes the same model).
  expect(folderRowModel(view({ custom: true, path: "/a/b" }), true)).toMatchObject({ offerUseDefault: true, canUseDefault: true });
  expect(folderRowModel(view({ custom: true, path: "/a/b" }), true, false)).toMatchObject({ offerUseDefault: false });
  expect(folderRowModel(view({ custom: false }, { runner: null }), true)).toBeNull();
});

test("paths: crumbs and joins for POSIX and Windows paths", () => {
  expect(pathCrumbs("/home/me")).toEqual([{ label: "Root", path: "/" }, { label: "home", path: "/home" }, { label: "me", path: "/home/me" }]);
  expect(pathCrumbs("/")).toEqual([{ label: "Root", path: "/" }]);
  expect(pathCrumbs("C:\\Users\\me")).toEqual([{ label: "C:\\", path: "C:\\" }, { label: "Users", path: "C:\\Users" }, { label: "me", path: "C:\\Users\\me" }]);
  expect(pathCrumbs("")).toEqual([]);
  expect(joinPath("/home/me", "x")).toBe("/home/me/x");
  expect(joinPath("/", "x")).toBe("/x");
  expect(joinPath("C:\\Users", "x")).toBe("C:\\Users\\x");
  expect(joinPath("C:\\", "x")).toBe("C:\\x");
});

test("refusals use the 409 code for recovery and otherwise keep the server's text", () => {
  const http = (status: number, text: string, code?: string) =>
    new ApiError("http", `POST /v1/spaces/a/runner/folder failed with HTTP ${status}${text ? `: ${text}` : ""}`, status, code ? { code } : undefined);
  expect(folderRefusal(http(422, "That folder is your home folder.", "folder_is_home"))).toEqual({ status: 422, text: "That folder is your home folder.", code: null });
  expect(folderRefusal(http(409, "Read the current revision.", "assignment_changed"))).toEqual({ status: 409, text: FOLDER_ASSIGNMENT_CHANGED, code: "assignment_changed" });
  expect(folderRefusal(http(409, "A newer version is needed.", "runner_update_required"))).toEqual({ status: 409, text: FOLDER_UPDATE_REQUIRED, code: "runner_update_required" });
  expect(folderRefusal(http(409, "The assignment changed.", "runner_changed")).code).toBeNull();
  expect(folderRefusal(http(409, FOLDER_UPDATE_REQUIRED)).code).toBeNull();
  expect(folderRefusal(http(502, "")).text).toBe("The server didn't say why. Nothing was changed.");
  expect(folderRefusal(new ApiError("forbidden", "x", 403)).text).toBe("Only the owner can change this folder.");
  expect(folderRefusal(new ApiError("network", "Cannot reach the server.")).text).toBe("Cannot reach the server.");
});

test("parsing: a listing keeps names and usability only; a server without folders sends none", () => {
  expect(parseFolderListing({ path: "/a", parent: "/", entries: [{ name: "x", usable: true }, { name: "y", usable: false, secret: 1 }], truncated: true })).toEqual({
    path: "/a", parent: "/", entries: [{ name: "x", usable: true }, { name: "y", usable: false }], truncated: true,
  });
  expect(() => parseFolderListing({ path: "/a", entries: [{ usable: true }] })).toThrow();
  expect(parseFolderView({ runner: null })).toMatchObject({ folder: null, attached: false, organization: false });
  expect(parseFolderView({ runner: { visibility: "organization" }, folder: { custom: true, path: "/p" } })).toMatchObject({
    folder: { custom: true, stale: false, path: "/p" }, organization: true, attached: true,
  });
});
