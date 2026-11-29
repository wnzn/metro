import { cleanup, signal } from "nsh";
import { describe, saveRoomIcon, sessionGuard } from "../../store";
import { Action, ActionBar, Column, IconPicker, Label, Modal, MoreMenu, ProblemNote } from "../../ui";

export function RoomIconMenu(props: { spaceId: string; roomId: string; icon?: string | null; thread?: boolean }) {
  const edit = signal<{ sid: string; rid: string; before: string | null } | null>(null);
  const draft = signal<string | null>(null);
  const busy = signal(false);
  const error = signal("");
  const kind = () => props.thread ? "thread" : "room";
  const current = () => edit()?.sid === props.spaceId && edit()?.rid === props.roomId;
  let mounted = true;
  cleanup(() => { mounted = false; });
  const close = () => { if (!busy()) edit.set(null); };
  const begin = () => {
    if (busy()) return;
    const before = props.icon ?? null;
    draft.set(before);
    error.set("");
    edit.set({ sid: props.spaceId, rid: props.roomId, before });
  };
  const save = async () => {
    const target = edit();
    if (busy() || !target || !current() || draft() === target.before) return;
    const valid = sessionGuard(target.sid);
    const live = () => mounted && valid() && current();
    busy.set(true);
    error.set("");
    try {
      if (await saveRoomIcon(target.sid, target.rid, draft())) {
        if (mounted) edit.set(null);
      } else if (live()) error.set("This conversation is no longer available.");
    } catch (e) {
      if (live()) error.set(describe(e, `Couldn’t save the ${kind()} icon`));
    } finally {
      if (mounted) busy.set(false);
    }
  };
  return <>
    <MoreMenu testID={`${kind()}-icon-menu`} accessibilityLabel={`More ${kind()} actions`} disabled={busy()}
      items={[{ id: `edit-${kind()}-icon`, label: "Change icon…", onPress: begin }]} />
    <Modal testID={`${kind()}-icon-dialog`} title={`Change ${kind()} icon`} size="compact" open={current()} onClose={close}>
      <Column pad={4} gap={3}>
        <Label heading variant="title">{`Change ${kind()} icon`}</Label>
        <IconPicker testID={`${kind()}-icon`} accessibilityLabel={`${kind()} icon`} value={draft()} onChange={draft.set} disabled={busy()} />
        <If when={error()}><ProblemNote text={error()} /></If>
        <ActionBar>
          <Action label="Cancel" variant="ghost" disabled={busy()} onPress={close} />
          <Action label="Save icon" testID={`${kind()}-icon-save`} variant="primary" busy={busy()}
            disabled={draft() === edit()?.before} onPress={() => void save()} />
        </ActionBar>
      </Column>
    </Modal>
  </>;
}
