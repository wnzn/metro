import type { ActionsMenuItem } from "../ui";

type Action = Pick<ActionsMenuItem, "id" | "onPress" | "disabled">;
type StateAction = Action & { active: boolean };
type Target = {
  kind: "space" | "room" | "thread" | "chat_thread" | "dm" | "page";
  /** The caller's verified role for this item, never the active item's role. */
  owner?: boolean;
  canEdit?: boolean;
  canDelete?: boolean;
  lastRoom?: boolean;
};
type Actions = {
  rename?: Action; icon?: Action; mute?: StateAction; archive?: StateAction;
  delete?: Action; leave?: Action; hide?: Action;
  settings?: Action;
  extra?: readonly ActionsMenuItem[];
};

/** One order and vocabulary for row menus. Targets must already be readable. */
export function sidebarMenu(target: Target, actions: Actions): ActionsMenuItem[] {
  const { kind, owner, lastRoom } = target;
  const { rename, icon, mute, archive, settings } = actions;
  const edit = kind === "page" ? target.canEdit : kind === "chat_thread" || (kind !== "dm" && owner);
  const remove = kind === "page" ? target.canDelete
    : kind === "chat_thread" || (owner && (kind === "space" || kind === "thread" || kind === "room" && !lastRoom));
  const items: ActionsMenuItem[] = [];
  const add = (action: Action | undefined, label: string, destructive?: true) => {
    if (action) items.push({ id: action.id, onPress: action.onPress, disabled: action.disabled, label, destructive });
  };
  if (edit) {
    add(rename, "Rename…");
    if (kind !== "chat_thread") add(icon, "Change icon…");
  }
  if (kind !== "page") add(mute, mute?.active ? "Unmute" : "Mute");
  if (kind !== "dm") add(archive, archive?.active ? "Unarchive" : "Archive");
  if (kind === "space") add(settings, "Space settings");
  if (actions.extra) items.push(...actions.extra);
  if (remove) add(actions.delete, "Delete…", true);
  if (kind === "space" && !owner) add(actions.leave, "Leave Space…", true);
  if (kind === "dm") add(actions.hide, "Hide conversation", true);
  return items;
}
