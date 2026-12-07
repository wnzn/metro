import { announce, effect, signal, untracked } from "nsh";
import type { ViewRef } from "nsh";
import type { DirectoryPerson } from "../../api/directory";
import type { ForwardDestination } from "../../api/dms";
import { ApiError, activeSpaceId, apiClient, openExactRoom, readHostedAccess, spaces } from "../../store";
import type { Room } from "../../store";
import { Action, Banner, Column, Field, FormRow, Label, Modal, Picker, Row, ScrollArea, SegmentedControl, Toast } from "../../ui";
import { DirectorySearch } from "../dms/DirectorySearch";
import { refreshDmList, startDm } from "../dms/state";
import { MentionedBody } from "../mentions/MentionedBody";
import { closeForward, forwardSelection, forwardedNotice } from "./state";

/** How long the "Forwarded to …" notice stays unless it is being used. */
const NOTICE_MS = 10_000;

export function ForwardEntry() {
  const held = signal(false);
  effect(() => {
    const note = forwardedNotice();
    held.set(false);
    if (!note) return;
    const timer = setInterval(() => { if (!untracked(held) && forwardedNotice() === note) forwardedNotice.set(null); }, NOTICE_MS);
    return () => clearInterval(timer);
  });
  effect(() => {
    const selection = forwardSelection();
    if (selection && !selection.current()) forwardSelection.set(null);
  });
  return (
    <>
      <Modal testID="forward-dialog" title="Forward Message" open={!!forwardSelection()?.current()}
        onClose={closeForward} size="compact">
        <If when={forwardSelection()?.current() ? forwardSelection() : null}>
          {selection => <ForwardForm selection={selection()} />}
        </If>
      </Modal>
      <If when={forwardedNotice()}>
        {note => (
          <Toast testID="forward-notice" message={note().text} onHold={held.set} action={<>
            <Action compact variant="ghost" testID="forward-notice-open" label="Open" onPress={() => { const open = note().open; forwardedNotice.set(null); open(); }} />
            <Action compact variant="ghost" testID="forward-notice-dismiss" label="Dismiss" onPress={() => forwardedNotice.set(null)} />
          </>} />
        )}
      </If>
    </>
  );
}

const THREAD_EXCERPT = 40;
/** At most this many reply threads get an excerpt, read this many at a time. */
const EXCERPT_THREADS = 20;
const EXCERPT_CONCURRENCY = 3;
/** The preview scrolls inside this height, so the destination stays in view. */
const PREVIEW_MAX = 160;
/** One short line of an anchor message for a thread label. */
export function excerpt(text: string): string {
  const flat = text.replace(/\s+/g, " ").trim();
  const chars = Array.from(flat);
  return chars.length > THREAD_EXCERPT ? `${chars.slice(0, THREAD_EXCERPT - 1).join("")}…` : flat;
}

/** "Parent room › anchor excerpt" for a reply thread; delegated threads keep their name. */
export function threadLabel(room: Room, all: readonly Room[], anchors: ReadonlyMap<string, string>): string {
  if (room.anchorEventId === undefined) return room.name;
  const parent = all.find(r => r.id === room.parentRoomId)?.name ?? "Room";
  const quote = anchors.get(room.id);
  return quote ? `${parent} › “${quote}”` : `${parent} › Reply Thread`;
}

type Selection = NonNullable<ReturnType<typeof forwardSelection>>;
const groups = [
  { value: "rooms", label: "Rooms" },
  { value: "threads", label: "Threads" },
  { value: "people", label: "People" },
] as const;
const fileCount = (n: number) => `${n} ${n === 1 ? "file" : "files"}`;

function ForwardForm(props: { selection: Selection }) {
  const group = signal<(typeof groups)[number]["value"]>("rooms");
  // Start on the Space the message is in (or the one being viewed, or the only one).
  const initialSpace = () => {
    const source = props.selection.source;
    const known = (id: string | null | undefined) => (id && spaces().some(s => s.id === id) ? id : null);
    return known(source.kind === "space" ? source.space_id : null) ?? known(activeSpaceId())
      ?? (spaces().length === 1 ? spaces()[0]!.id : null);
  };
  const spaceId = signal<string | null>(initialSpace());
  const roomId = signal<string | null>(null);
  const person = signal<DirectoryPerson | null>(null);
  const rooms = signal<Room[]>([]);
  const everyRoom = signal<Room[]>([]);
  const anchors = signal<ReadonlyMap<string, string>>(new Map());
  const comment = signal("");
  const busy = signal(false);
  const loading = signal(false);
  const loadError = signal(false);
  const reload = signal(0);
  const error = signal("");
  const sourceLost = signal(false);
  let cancelControl: ViewRef | undefined;
  const activeSpace = () => spaces().find(s => s.id === spaceId());
  const current = (selection: Selection) => forwardSelection() === selection && selection.current();
  effect(() => {
    const section = group();
    const sid = activeSpace()?.id;
    reload();
    rooms.set([]);
    everyRoom.set([]);
    anchors.set(new Map());
    roomId.set(null);
    loadError.set(false);
    loading.set(false);
    const api = apiClient();
    if (!api || !sid || section === "people") return;
    const selection = props.selection;
    const run = new AbortController();
    const alive = () => !run.signal.aborted && current(selection);
    loading.set(true);
    void readHostedAccess(api, () => api.listRooms(sid, section === "rooms", run.signal)).then(list => {
      if (!alive()) return;
      const source = selection.source;
      everyRoom.set(list);
      rooms.set(list.filter(r => (section === "threads" ? !!r.parentRoomId : !r.parentRoomId)
        && !(source.kind === "space" && source.space_id === sid && source.room_id === r.id)));
      if (section !== "threads") return;
      // A reply thread is named by its parent room and the start of the message it answers.
      // The excerpt is only a label: past the first EXCERPT_THREADS reply threads, or when it
      // can't be read, the label says "Reply thread". The reads are few at a time and abort
      // with this run.
      const queue = rooms().filter(t => t.anchorEventId !== undefined && t.parentRoomId).slice(0, EXCERPT_THREADS);
      const next = async (): Promise<void> => {
        const thread = queue.shift();
        if (!thread || !alive()) return;
        const anchor = thread.anchorEventId!;
        try {
          const events = await api.listEvents(sid, thread.parentRoomId!, anchor - 1, run.signal);
          const quote = alive() ? excerpt(events.find(e => e.id === anchor)?.text ?? "") : "";
          if (quote) anchors.set(new Map(untracked(anchors)).set(thread.id, quote));
        } catch { /* label stays "Reply thread" */ }
        return next();
      };
      for (let i = 0; i < EXCERPT_CONCURRENCY; i++) void next();
    }).catch(() => { if (alive()) loadError.set(true); })
      .finally(() => { if (alive()) loading.set(false); });
    return () => run.abort();
  });
  const destination = (): { wire: ForwardDestination; name: string } | null => {
    if (group() === "people") {
      const selected = person();
      return selected ? { wire: { kind: "dm", user_id: selected.id }, name: selected.name } : null;
    }
    const space = activeSpace(), room = rooms().find(r => r.id === roomId());
    return space && room ? { wire: { kind: "space", space_id: space.id, room_id: room.id },
      name: `${space.name} › ${threadLabel(room, everyRoom(), anchors())}` } : null;
  };
  const submit = async () => {
    const api = apiClient(), target = destination(), selection = props.selection;
    if (!api || !target || !current(selection) || busy() || sourceLost()) return;
    busy.set(true);
    error.set("");
    try {
      const result = await readHostedAccess(api, () => api.forwardMessage(selection.source, target.wire, comment().trim() || undefined));
      if (apiClient() !== api) return;
      if (target.wire.kind === "dm") refreshDmList();
      const text = `Forwarded to ${target.name}${result.omittedAttachments ? `. ${fileCount(result.omittedAttachments)} ${
        result.omittedAttachments === 1 ? "wasn't" : "weren't"} forwarded.` : ""}`;
      announce(text);
      const wire = target.wire;
      // Open rechecks access: the destination is reached through the same
      // membership-checked routes as any other navigation.
      forwardedNotice.set({ text, open: () => {
        if (wire.kind === "dm") void startDm(wire.user_id, () => true).catch(() => {});
        else void openExactRoom(wire.space_id, wire.room_id, () => true).catch(() => {});
      } });
      if (current(selection)) closeForward();
    } catch (failure) {
      if (!current(selection)) return;
      const code = failure instanceof ApiError ? (failure.details as { code?: string } | undefined)?.code : undefined;
      if (code === "forward_source_not_found") {
        sourceLost.set(true);
        error.set("You can no longer read this message.");
      } else if (code === "forward_destination_not_found") {
        roomId.set(null);
        person.set(null);
        reload.set(untracked(reload) + 1);
        error.set("You can't post there anymore.");
      } else error.set("Couldn't forward. Try again.");
      // The button that launched the request was disabled while it worked.
      // Keep the keyboard inside the dialog even after a permanent refusal.
      queueMicrotask(() => { if (current(selection)) cancelControl?.focus(); });
    } finally {
      if (current(selection)) busy.set(false);
    }
  };
  const attachments = () => props.selection.event.attachments?.length ?? 0;
  const previewKey = `forward:${JSON.stringify(props.selection.source)}`;
  return <>
    <Column padX={4} padY={3}><Label variant="heading" heading>Forward Message</Label></Column>
    <ScrollArea fit padX={4} padY={1} gap={3} testID="forward-body">
      <If when={!sourceLost()}>
        <FormRow label="Preview">
          <ScrollArea fit maxHeight={PREVIEW_MAX} testID="forward-preview">
            <MentionedBody event={props.selection.event} pieces={[]} stateKey={previewKey} />
          </ScrollArea>
          <If when={attachments()}>
            <Label color="muted" variant="caption" testID="forward-omitted">{`${fileCount(attachments())} won't be forwarded.`}</Label>
          </If>
        </FormRow>
      </If>
      <FormRow label="Destination">
        <SegmentedControl accessibilityLabel="Destination type" testID="forward-target" options={groups} value={group()}
          disabled={busy() || sourceLost()} onChange={value => {
            group.set(value);
            person.set(null);
            error.set("");
          }} />
        <If when={group() === "people"} else={
          <>
            <Picker testID="forward-space" accessibilityLabel="Destination Space" placeholder="Choose a Space"
              items={spaces().map(s => ({ value: s.id, label: s.name }))} value={activeSpace()?.id ?? null}
              disabled={busy() || sourceLost() || !spaces().length} onChange={value => { spaceId.set(value); error.set(""); }} />
            <If when={!spaces().length}><Label color="muted" variant="caption">No Spaces available</Label></If>
            <If when={activeSpace()}>
              <Picker testID="forward-room" accessibilityLabel={group() === "threads" ? "Destination thread" : "Destination room"}
                placeholder={group() === "threads" ? "Choose a thread" : "Choose a room"}
                items={rooms().map(r => ({ value: r.id, label: threadLabel(r, everyRoom(), anchors()) }))}
                value={roomId()} disabled={busy() || sourceLost() || !rooms().length}
                onChange={value => { roomId.set(value); error.set(""); }} searchable />
              <If when={loading()}><Label color="muted" variant="caption">Loading destinations…</Label></If>
              <If when={loadError()}>
                <Label color="warning" variant="caption">Couldn't load destinations.</Label>
                <Row><Action compact variant="ghost" label="Retry Rooms" onPress={() => reload.set(untracked(reload) + 1)} /></Row>
              </If>
              <If when={!rooms().length && !loading() && !loadError()}>
                <Label color="muted" variant="caption">{group() === "threads" ? "No other threads" : "No other rooms"}</Label>
              </If>
            </If>
          </>
        }>
          <DirectorySearch placeholder="Search people…" selectedId={person()?.id} disabled={busy() || sourceLost()} onPick={p => {
            person.set(p);
            error.set("");
          }} />
        </If>
      </FormRow>
      <Field testID="forward-comment" value={comment()} onChange={comment.set} placeholder="Add a comment (optional)"
        multiline disabled={busy() || sourceLost()} />
      <If when={error()}><Banner tone="warning" variant="inline" testID="forward-error" message={error()} /></If>
    </ScrollArea>
    <Column padX={4} padY={3} gap={1}>
      <If when={destination()}>{target => <Label variant="caption" color="muted" lines={1}>{`To ${target().name}`}</Label>}</If>
      <Row gap={2} wrap justify="end">
        <Action testID="forward-cancel" label={busy() ? "Close" : "Cancel"} variant="ghost" onPress={closeForward}
          onEscape={closeForward} viewRef={node => { cancelControl = node; }} />
        <Action testID="forward-submit" label="Forward" variant="primary" busyLabel="Forwarding…" busy={busy()}
          disabled={!destination() || sourceLost()} onPress={() => void submit()} />
      </Row>
    </Column>
  </>;
}
