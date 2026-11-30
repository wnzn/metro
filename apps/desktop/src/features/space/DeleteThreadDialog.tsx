// Deleting a Space thread: owner only, permanent, after a confirmation. The
// dialog keeps the exact Space and thread it was opened for, never the one on
// screen at confirm, and closes by itself once that thread is gone or the
// person no longer owns the Space.

import { signal } from "nsh";
import { deleteSpaceThread, deletingRoom, describe, onSessionEnd, roomsOf, spaces } from "../../store";
import type { Room } from "../../store";
import { Action, ActionBar, Banner, Column, Label, Modal } from "../../ui";
import type { NavQuickAction } from "../../ui/primitives";

type Target = { spaceId: string; roomId: string };
const target = signal<Target | null>(null);
const problem = signal("");

onSessionEnd(() => { target.set(null); problem.set(""); });

const isOwner = (spaceId: string) => spaces().find(s => s.id === spaceId)?.role === "owner";

/**
 * A thread's Delete, for its row or the reply pane's Thread options: only a
 * Space owner gets one, and never for a top-level room.
 */
export function deleteThreadAction(spaceId: string | null | undefined, room: Room, id = `space-thread-delete:${room.id}`): NavQuickAction[] {
  if (!spaceId || !room.parentRoomId || !isOwner(spaceId)) return [];
  return [{
    id,
    label: "Delete",
    icon: "trash",
    destructive: true,
    onPress: () => {
      problem.set("");
      target.set({ spaceId, roomId: room.id });
    },
  }];
}

export function DeleteThreadDialog() {
  // Still listed, still a thread, still the owner's: else there's nothing to confirm.
  const live = () => {
    const t = target();
    const room = t && roomsOf(t.spaceId).find(r => r.id === t.roomId && r.parentRoomId);
    return t && room && isOwner(t.spaceId) ? { ...t, name: room.name, reply: room.anchorEventId !== undefined } : null;
  };
  const close = () => { if (!deletingRoom()) target.set(null); };
  const confirm = (t: Target) => {
    const opened = target();
    problem.set("");
    void deleteSpaceThread(t.spaceId, t.roomId).then(
      done => { if (done && target() === opened) target.set(null); },
      error => { if (target() === opened) problem.set(describe(error, "Couldn't delete the thread")); },
    );
  };
  return (
    <If when={live()}>
      {(t) => (
        <Modal open size="compact" title="Delete thread" testID="delete-space-thread" onClose={close}>
          <Column pad={4} gap={3}>
            {/* A reply thread's name is generated; the message it replies to names it better. */}
            <Label heading variant="title">{t().reply ? "Delete this thread?" : `Delete "${t().name}"?`}</Label>
            {/* What the parent room already holds stays, so this never claims agents can't see it again. */}
            <Label>{`Its messages, replies and summaries are removed for everyone in this Space, and its agent work stops. ${t().reply ? "The message it replies to stays" : "What it already reported in its room stays"}, and so do Library files. This can't be undone.`}</Label>
            <If when={problem()}>{message => <Banner testID="delete-space-thread-error" tone="danger" variant="inline" message={message()} />}</If>
            <ActionBar>
              <Action label="Cancel" testID="delete-space-thread-cancel" variant="ghost" disabled={deletingRoom()} onPress={close} />
              <Action label="Delete thread" testID="delete-space-thread-confirm" variant="danger" busy={deletingRoom()} busyLabel="Deleting…"
                onPress={() => confirm(t())} />
            </ActionBar>
          </Column>
        </Modal>
      )}
    </If>
  );
}
