// Deleting a Space room or thread: owner only, permanent, after a confirmation. The
// dialog keeps the exact item it was opened for, never the one on
// screen at confirm, and closes by itself once that item is gone or the
// person no longer owns the Space.

import { signal } from "nsh";
import { deleteSpaceRoom, deletingRoom, describe, onSessionEnd, roomsOf, spaces } from "../../store";
import type { Room } from "../../store";
import { Action, ActionBar, Banner, Column, Label, Modal } from "../../ui";
import type { NavQuickAction } from "../../ui/primitives";

type Target = { spaceId: string; roomId: string };
const target = signal<Target | null>(null);
const problem = signal("");

onSessionEnd(() => { target.set(null); problem.set(""); });

const isOwner = (spaceId: string) => spaces().find(s => s.id === spaceId)?.role === "owner";

/** Only the Space owner can delete a room or thread. The last room stays. */
export function deleteThreadAction(spaceId: string | null | undefined, room: Room, id = `space-thread-delete:${room.id}`): NavQuickAction[] {
  if (!spaceId || !isOwner(spaceId) || (!room.parentRoomId && !roomsOf(spaceId).some(r => !r.parentRoomId && r.id !== room.id))) return [];
  return [{
    id,
    label: "Delete…",
    icon: "trash",
    destructive: true,
    onPress: () => {
      problem.set("");
      target.set({ spaceId, roomId: room.id });
    },
  }];
}

export function DeleteThreadDialog() {
  // Still listed, still the owner's: else there's nothing to confirm.
  const live = () => {
    const t = target();
    const room = t && roomsOf(t.spaceId).find(r => r.id === t.roomId);
    return t && room && isOwner(t.spaceId)
      ? { ...t, name: room.name, thread: !!room.parentRoomId, reply: room.anchorEventId !== undefined } : null;
  };
  const close = () => { if (!deletingRoom()) target.set(null); };
  const confirm = (t: Target & { thread: boolean }) => {
    const opened = target();
    problem.set("");
    void deleteSpaceRoom(t.spaceId, t.roomId).then(
      done => { if (done && target() === opened) target.set(null); },
      error => { if (target() === opened) problem.set(describe(error, t.thread ? "Couldn't delete the thread" : "Couldn't delete the room")); },
    );
  };
  return (
    <If when={live()}>
      {(t) => {
        const kind = () => t().thread ? "thread" : "room";
        const id = () => `delete-space-${kind()}`;
        return <Modal open size="compact" title={`Delete ${kind()}`} testID={id()} onClose={close}>
          <Column pad={4} gap={3}>
            {/* A reply thread's name is generated; the message it replies to names it better. */}
            <Label heading variant="title">{t().reply ? "Delete This Thread?" : `Delete "${t().name}"?`}</Label>
            {/* What the parent room already holds stays, so this never claims agents can't see it again. */}
            <Label>{t().thread
              ? `Its messages, replies and summaries are removed for everyone in this Space, and its agent work stops. ${t().reply ? "The message it replies to stays" : "What it already reported in its room stays"}, and so do Library files. This can't be undone.`
              : "This room and all its threads are removed for everyone in this Space, and their agent work stops. Library files stay. This can't be undone."}</Label>
            <If when={problem()}>{message => <Banner testID={`${id()}-error`} tone="danger" variant="inline" message={message()} />}</If>
            <ActionBar>
              <Action label="Cancel" testID={`${id()}-cancel`} variant="ghost" disabled={deletingRoom()} onPress={close} />
              <Action label={`Delete ${kind()}`} testID={`${id()}-confirm`} variant="danger" busy={deletingRoom()} busyLabel="Deleting…"
                onPress={() => confirm(t())} />
            </ActionBar>
          </Column>
        </Modal>;
      }}
    </If>
  );
}
