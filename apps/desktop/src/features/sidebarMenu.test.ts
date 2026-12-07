import { expect, test } from "nsh/test";
import { sidebarMenu } from "./sidebarMenu";

const action = (id: string) => ({ id, onPress: () => {} });
const actions = {
  rename: action("rename"), icon: action("icon"), mute: { ...action("mute"), active: false },
  archive: { ...action("archive"), active: false }, settings: action("settings"),
  delete: action("delete"), leave: action("leave"), hide: action("hide"),
};
const labels = (target: Parameters<typeof sidebarMenu>[0]) => sidebarMenu(target, actions).map(a => a.label);

test("Space owners manage metadata and delete; members can leave", () => {
  expect(labels({ kind: "space", owner: true })).toEqual(["Rename…", "Change Icon…", "Mute", "Archive", "Space Settings", "Delete…"]);
  expect(labels({ kind: "space", owner: false })).toEqual(["Mute", "Archive", "Space Settings", "Leave Space…"]);
});

test("Space room and thread menus share the permission rules, except for the last room", () => {
  for (const kind of ["room", "thread"] as const) {
    expect(labels({ kind, owner: true })).toEqual(["Rename…", "Change Icon…", "Mute", "Archive", "Delete…"]);
    expect(labels({ kind, owner: false })).toEqual(["Mute", "Archive"]);
  }
  expect(labels({ kind: "room", owner: true, lastRoom: true })).toEqual(["Rename…", "Change Icon…", "Mute", "Archive"]);
});

test("Chat threads, DMs and Pages expose only their supported actions", () => {
  expect(labels({ kind: "chat_thread" })).toEqual(["Rename…", "Mute", "Archive", "Delete…"]);
  expect(labels({ kind: "dm" })).toEqual(["Mute", "Hide Conversation"]);
  expect(labels({ kind: "page", canEdit: true, canDelete: true })).toEqual(["Rename…", "Change Icon…", "Archive", "Delete…"]);
  expect(labels({ kind: "page", canEdit: true })).toEqual(["Rename…", "Change Icon…", "Archive"]);
  expect(labels({ kind: "page" })).toEqual(["Archive"]);
});

test("active preferences reverse their wording and destructive items are marked", () => {
  const items = sidebarMenu({ kind: "room", owner: true }, {
    ...actions, mute: { ...actions.mute, active: true }, archive: { ...actions.archive, active: true },
  });
  expect(items.map(a => a.label)).toEqual(["Rename…", "Change Icon…", "Unmute", "Unarchive", "Delete…"]);
  expect(items.filter(a => a.destructive).map(a => a.id)).toEqual(["delete"]);
});
