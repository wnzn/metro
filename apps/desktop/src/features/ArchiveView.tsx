import { cleanup, effect, lifecycle, signal, untracked } from "nsh";
import type { ArchiveKind, ArchivedItem } from "../api/archive";
import { loadErrorText } from "../api/client";
import { archiveKey } from "../api/archive";
import { goPages, spaceGrants } from "../pagesState";
import { apiClient, mainPlace, openExactChatThread, openExactRoom, openVerifiedSpace, readHostedAccess, sessionGuard, spaces, startupReadGuard } from "../store";
import { Action, Banner, Label, PageHeader, PageLayout, Row, SettingsGroup, SettingsItemRow, Surface } from "../ui";
import { archiveBusy, archiveProblem, changeArchive } from "./archiveState";
import { ConnectionBanner } from "./Conversation";
import { visiblePolling } from "./pages/refresh";
import { sentence } from "../ui/titleCase";

const groups: { title: string; kinds: readonly ArchiveKind[] }[] = [
  { title: "Threads", kinds: ["thread", "chat_thread"] },
  { title: "Rooms", kinds: ["room"] },
  { title: "Spaces", kinds: ["space"] },
  { title: "Pages", kinds: ["page"] },
];
const scope = (item: ArchivedItem) => item.kind === "space" ? item.id : item.spaceId;
const description = (item: ArchivedItem) => item.kind === "thread"
  ? [item.spaceName, item.parentRoomName ? `# ${item.parentRoomName}` : undefined].filter(Boolean).join(" · ")
  : item.kind === "room" ? item.spaceName : item.kind === "chat_thread" ? "Personal Chat" : item.kind === "page" ? item.spaceName ?? "Personal" : undefined;

export function ArchiveView() {
  const entries = signal<{ item: ArchivedItem; granted: () => boolean }[]>([]);
  const loading = signal(true), listError = signal(""), actionError = signal("");
  const opening = signal<string | null>(null);
  const current = sessionGuard();
  let latest = 0, mounted = true, reading = false;
  const visible = () => mounted && current() && mainPlace() === "archive";
  const list = () => {
    const membership = new Set(spaces().map(space => space.id));
    return entries().filter(({ item, granted }) => granted() && (!scope(item) || membership.has(scope(item)!))).map(({ item }) => item);
  };
  cleanup(() => { mounted = false; });

  async function refresh(force = false) {
    const client = apiClient();
    if (!client || !visible() || (reading && !force)) return;
    const request = ++latest, grants = spaceGrants();
    const valid = () => visible() && request === latest;
    reading = true;
    try {
      const items = await readHostedAccess(client, () => client.listArchive());
      if (valid()) {
        entries.set(items.flatMap(item => {
          const sid = scope(item);
          const granted = sid ? grants.get(sid) : current;
          return granted?.() ? [{ item, granted }] : [];
        }));
        listError.set("");
      }
    } catch (error) {
      if (valid()) {
        entries.set([]);
        listError.set(loadErrorText(error, "Archive"));
      }
    } finally {
      if (valid()) {
        reading = false;
        loading.set(false);
      }
    }
  }
  // A visible window can open Archive before the host reports it as active.
  // Load the list once on entry; only the foreground starts periodic refresh.
  effect(() => {
    if (lifecycle() === "inactive" && visible() && loading()) untracked(() => void refresh());
  });
  visiblePolling(visible, () => 10_000, () => void refresh(), true);

  async function open(item: ArchivedItem) {
    const client = apiClient();
    if (!client || opening() || !list().includes(item)) return;
    const nav = startupReadGuard(scope(item));
    const stillHere = () => visible() && nav();
    actionError.set("");
    opening.set(archiveKey(item));
    try {
      const opened = await readHostedAccess(client, async () => {
        if (item.kind === "space") return openVerifiedSpace(item.id, stillHere);
        if ((item.kind === "thread" || item.kind === "room") && item.spaceId) return openExactRoom(item.spaceId, item.id, stillHere);
        if (item.kind === "chat_thread") return openExactChatThread(item.id, stillHere);
        if (item.kind === "page" && stillHere()) {
          // The Page view reads and verifies this exact ID before showing it.
          goPages({ kind: "page", id: item.id, spaceId: item.spaceId });
          return true;
        }
        return false;
      });
      if (!opened && stillHere()) { actionError.set("This item is no longer available."); void refresh(true); }
    } catch (error) {
      if (visible()) { actionError.set(archiveProblem(error)); void refresh(true); }
    } finally {
      if (visible()) opening.set(null);
    }
  }

  async function restore(item: ArchivedItem) {
    actionError.set("");
    try {
      if (await changeArchive(item, false) && visible()) {
        entries.set(entries().filter(e => archiveKey(e.item) !== archiveKey(item)));
      }
    } catch (error) {
      if (visible()) actionError.set(archiveProblem(error));
    } finally {
      if (visible()) void refresh(true);
    }
  }

  return <Surface variant="panel" grow testID="archive-view">
    <ConnectionBanner />
    <PageLayout width="list" gap={6} testID="archive-page">
      <PageHeader title="Archive" subtitle="Items hidden from your lists. New messages bring archived rooms and threads back." />
      <If when={listError()}>{message => <Banner tone="danger" variant="inline" testID="archive-load-error" title={sentence("Couldn't load Archive")} message={message()}
        action={<Action compact label="Try Again" onPress={() => void refresh(true)} />} />}</If>
      <If when={actionError()}>{message => <Banner tone="danger" variant="inline" message={message()} />}</If>
      <If when={loading()}><Label color="muted">Loading Archive…</Label></If>
      <If when={!loading() && !listError() && !list().length}><Label color="muted" testID="archive-empty">Nothing archived.</Label></If>
      <Each of={groups} key={group => group.title}>{group => {
        const rows = () => list().filter(item => group().kinds.includes(item.kind));
        return <If when={rows().length}>
          <SettingsGroup flat title={group().title}>
            <Each of={rows()} key={archiveKey}>{item => <SettingsItemRow
              icon={item().kind === "space" ? "archive" : item().kind === "page" ? "file" : item().kind === "room" ? "hash" : "thread"}
              mark={item().icon} label={item().name} description={description(item())}>
              <Row gap={1} wrap justify="end">
                <Action compact label="Open" accessibilityLabel={`Open ${item().name}`} testID={`archive-open:${archiveKey(item())}`}
                  disabled={!!opening()} onPress={() => void open(item())} />
                <Action compact label="Unarchive" icon="archive-restore" accessibilityLabel={`Unarchive ${item().name}`}
                  testID={`archive-restore:${archiveKey(item())}`} busy={archiveBusy(item())} onPress={() => void restore(item())} />
              </Row>
            </SettingsItemRow>}</Each>
          </SettingsGroup>
        </If>;
      }}</Each>
    </PageLayout>
  </Surface>;
}
