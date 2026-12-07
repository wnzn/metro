import { roomsOf, saveRoomMetadata, sessionGuard, spaces } from "../../store";
import type { Room } from "../../store";
import type { ActionsMenuItem, NavQuickAction } from "../../ui";
import { muteItem, roomUnread } from "../../notifications";
import type { MuteErrorOrigin } from "../../notifications";
import { archiveAction } from "../archiveState";
import type { ArchiveErrorOrigin } from "../archiveState";
import { closeNavigationDrawer } from "../navigation";
import { editSidebarItem } from "../SidebarDialogs";
import { sidebarMenu } from "../sidebarMenu";
import { deleteThreadAction } from "./DeleteThreadDialog";

/**
 * Shared menu items for a Space room or thread (sidebar rows, room header,
 * and reply thread pane), built from `sidebarMenu` so permissions and order
 * stay identical everywhere.
 */
export function roomMenuItems(
  sid: string,
  room: Room,
  prefix: string,
  options?: { rename?: boolean; muteId?: string; archiveOrigin?: ArchiveErrorOrigin; muteOrigin?: MuteErrorOrigin },
): { menu: ActionsMenuItem[]; quick?: NavQuickAction[] } {
  const kind = room.parentRoomId ? "thread" : "room";
  const id = (verb: string) => `${prefix}-${verb}:${room.id}`;
  const owner = spaces().find(s => s.id === sid)?.role === "owner";
  const edit = (operation: "rename" | "icon") => {
    const grant = sessionGuard(sid);
    const valid = () => grant() && spaces().some(s => s.id === sid && s.role === "owner")
      && roomsOf(sid).some(r => r.id === room.id);
    closeNavigationDrawer();
    editSidebarItem({
      operation, kind, name: room.name, icon: room.icon, valid,
      save: patch => saveRoomMetadata(sid, room.id, patch),
    });
  };
  const archive = archiveAction({ kind, id: room.id, spaceId: sid }, id("archive"), room.archived, options?.archiveOrigin);
  const [remove] = deleteThreadAction(sid, room, id("delete"));
  const muted = roomUnread(sid, room.id).muted;
  const menu = sidebarMenu({ kind, owner, lastRoom: !remove }, {
    rename: options?.rename === false ? undefined : { id: id("rename"), onPress: () => edit("rename") },
    icon: { id: id("icon"), onPress: () => edit("icon") },
    mute: muteItem(options?.muteId ?? id("mute"), { kind: "room", space_id: sid, room_id: room.id }, muted, options?.muteOrigin),
    archive,
    delete: remove,
  });
  return {
    menu,
    quick: kind === "thread" ? [archive, ...(remove ? [remove] : [])] : undefined,
  };
}
