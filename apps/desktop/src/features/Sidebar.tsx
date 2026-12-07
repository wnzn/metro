import { announce, cleanup, Clipboard, signal } from "nsh";
import { webNotSecure } from "../platform";
import { onLocalWorkspace } from "../localWorkspace";
import {
  activeChatThreadId,
  activeRoomId,
  activeSpaceId,
  apiClient,
  connectedTo,
  createRoom,
  creatingRoom,
  creatingSpace,
  isActiveRun,
  mainPlace,
  me,
  openChat as openChatNow,
  openPlace as openPlaceNow,
  openSettings as openSettingsNow,
  rooms,
  runs,
  roomsOf,
  saveRoomMetadata,
  selectRoom as selectRoomNow,
  selectSpace as selectSpaceNow,
  settingsOpen,
  sessionGuard,
  spaces,
  status,
  updateSpaceMetadata,
  view,
} from "../store";
import type { Room, Space } from "../store";
import { goPages as goPagesNow, pages, pagesRoute } from "../pagesState";
import { dismissRunnerOffer, runnerOfferCount, watchInstalledRunner } from "../runnersState";
import { AccountMenu, Action, Banner, Column, Drawer, Field, Label, MetroMark, NavGroup, NavItem, navigationPanel, RailBrand, RailButton, ResizeHandle, Row, ScrollArea, SectionHeader, SidebarBrand, spaceInitial, Surface } from "../ui";
import { closeNavigationDrawer, expandNavigation, navigationDrawerOpen } from "./navigation";
import type { NavigationMode } from "./navigation";
import type { AccountMenuItem, Tone } from "../ui";
import { loadSavedServers, signOut } from "../savedWorkspaces";
import { settingsPageDot } from "./SettingsView";
import { WorkspaceDialogs, workspaceItems, WorkspaceNotice } from "./WorkspaceSwitcher";
import { PersonAvatar } from "./profile/PersonAvatar";
import { profileName } from "./profile/profileState";
import { askDanger, openSpaceSettings } from "./space/spaceSettingsState";
import { CreateSpaceForm } from "./CreateSpaceForm";
import { ChatThreadsNav } from "./chatThreads/ChatThreads";
import { DirectMessagesSection } from "./dms/DirectMessages";
import { activeDm, openMessages } from "./dms/state";
import { archiveAction, archiveError, archiveErrorOrigin, clearArchiveError } from "./archiveState";
import { DeleteThreadDialog, deleteThreadAction } from "./space/DeleteThreadDialog";
import { chatUnread, clearMuteError, dmUnreadUnmuted, muteError, muteErrorOrigin, muteItem, roomUnread, spaceUnread } from "../notifications";
import { editSidebarItem, SidebarDialogs } from "./SidebarDialogs";
import { sidebarMenu } from "./sidebarMenu";
import { pageMenu } from "./pages/pageMenu";

/**
 * The app's navigation: Chat, Library, Scheduled tasks, the Spaces and their
 * rooms, and Settings (a modal). Search is the box at the top of the main
 * panel. Who is signed in, where, and whether the connection is up, is the
 * account menu at the bottom.
 *
 * `mode`: the whole panel; collapsed to an icon `rail` (the same places,
 * each Space as its initial, the account at the bottom); `hidden` (a
 * narrow window); or a `drawer` over the page (the web app in a narrow
 * browser; ./navigation opens it). The panel stays mounted while collapsed
 * to the rail or hidden, so a half-typed Space name is still there when it
 * opens again. The drawer mounts its own copy each time it opens, and
 * crossing 720 wide swaps one for the other, so a draft there doesn't survive.
 */
export function Sidebar(props: { mode: NavigationMode }) {
  watchInstalledRunner();
  const shown = () => props.mode === "full" || navigationDrawerOpen();
  const panel = () => (
    <>
      <SidebarBrand>
        <MetroMark />
      </SidebarBrand>

      <ScrollArea padX={2} padY={3} gap={1}>
        <NavItem
          testID="nav-chat"
          label="Chat"
          icon="chat"
          emphasis
          trailing={activeRunCount() ? `${activeRunCount()} running` : undefined}
          unread={chatRow()}
          muted={chatRow().muted}
          selected={mainPlace() === "chat" && !activeChatThreadId()}
          onPress={openChat}
        />
        <ChatThreadsNav />
        <NavItem testID="nav-library" label="Library" icon="library" selected={mainPlace() === "library"} onPress={() => openPlace("library")} />
        <NavItem testID="nav-pages" label="Pages" icon="file" selected={selectedPages()} onPress={() => goPages()} />
        <PinnedPages />
        <NavItem testID="nav-schedules" label="Scheduled tasks" icon="clock" selected={mainPlace() === "schedules"} onPress={() => openPlace("schedules")} />
        <NavItem testID="nav-archive" label="Archive" icon="archive" selected={mainPlace() === "archive"} onPress={() => openPlace("archive")} />
        <If when={archiveError() && archiveErrorOrigin() === "sidebar" ? archiveError() : ""}>{message => <Banner testID="sidebar-archive-error" tone="danger" variant="inline" message={message()}
          action={<Action compact label="Dismiss" onPress={clearArchiveError} />} />}</If>
        <If when={muteError() && muteErrorOrigin() === "sidebar" ? muteError() : ""}>{message => <Banner testID="sidebar-mute-error" tone="danger" variant="inline" message={message()}
          action={<Action compact label="Dismiss" onPress={clearMuteError} />} />}</If>
        <DirectMessagesSection visible={shown()} />
        <SpacesSection visible={shown()} />
      </ScrollArea>

      <Column padX={2} padY={2} gap={1}>
        <NavItem testID="nav-settings" label="Settings" icon="settings" dot={settingsPageDot("about")}
          selected={settingsOpen()} onPress={() => openSettings()} />
      </Column>
      <AccountFooter />
    </>
  );
  return (
    <>
      <If when={props.mode === "drawer"} else={
        <Surface variant="sidebar" testID="sidebar" hidden={props.mode !== "full"} width={navigationPanel.width()}>
          {panel()}
        </Surface>
      }>
        <Drawer testID="navigation-drawer" title="Workspace navigation" open={navigationDrawerOpen()} onClose={closeNavigationDrawer}>
          <Column grow testID="sidebar">{panel()}</Column>
        </Drawer>
      </If>
      <If when={props.mode === "full"}>
        <ResizeHandle panel={navigationPanel} edge="end" name="workspace navigation" collapsible testID="resize-navigation" />
      </If>
      <If when={props.mode === "rail"}>
        <SidebarRail />
      </If>
      {/* Once, whichever form the navigation has: the account menu in either opens them. */}
      <WorkspaceDialogs />
      <DeleteThreadDialog />
      <SidebarDialogs />
    </>
  );
}

/** The Chat row: its threads' counts too while they aren't listed under it. */
const chatRow = () => chatUnread(mainPlace() !== "chat");
const unreadDot = (n: number) => n ? `${n >= 99 ? "99 or more" : n} unread` : undefined;

/** The collapsed navigation: the same places as icons, each with its name as tooltip and accessible name. */
function SidebarRail() {
  const runs = () => activeRunCount();
  return (
    <Surface variant="rail" testID="sidebar-rail" accessibilityLabel="Workspace navigation">
      <RailBrand>
        <MetroMark symbolOnly size="sm" />
      </RailBrand>
      <RailButton testID="rail-chat" label={runs() ? `Chat, ${runs()} running` : "Chat"} icon="chat" selected={mainPlace() === "chat"}
        dot={unreadDot(chatUnread(true).count)} onPress={openChat} />
      <RailButton testID="rail-library" label="Library" icon="library" selected={mainPlace() === "library"} onPress={() => openPlace("library")} />
      <RailButton testID="rail-pages" label="Pages" icon="file" selected={mainPlace() === "pages"} onPress={() => goPages()} />
      <RailButton testID="rail-schedules" label="Scheduled tasks" icon="clock" selected={mainPlace() === "schedules"} onPress={() => openPlace("schedules")} />
      <RailButton testID="rail-archive" label="Archive" icon="archive" selected={mainPlace() === "archive"} onPress={() => openPlace("archive")} />
      <RailButton testID="rail-messages" label="Messages" icon="chat" selected={mainPlace() === "dm"}
        dot={unreadDot(dmUnreadUnmuted())}
        onPress={() => { if (mainPlace() !== "dm" || activeDm()) openMessages(); }} />
      <ScrollArea gap={1} align="center" padY={2}>
        <Each of={listedSpaces()} key={(space) => space.id}>
          {(space) => (
            <RailButton
              testID={`rail-space:${space().id}`}
              label={`Space ${space().name}`}
              initial={spaceInitial(space().name)}
              seed={space().id}
              mark={space().icon}
              selected={space().id === activeSpaceId() && mainPlace() === "space"}
              dot={unreadDot(spaceUnread(space().id).muted ? 0 : spaceUnread(space().id).count)}
              onPress={() => void selectSpace(space().id)}
              menu={spaceMenu(space(), "rail-space")}
            />
          )}
        </Each>
        <RailButton
          testID="rail-new-space"
          label="New Space"
          icon="plus"
          onPress={() => {
            addingSpace.set(true);
            expandNavigation();
          }}
        />
      </ScrollArea>
      <RailButton testID="rail-settings" label="Settings" icon="settings" dot={settingsPageDot("about")} dotTestID="settings-update-dot"
        selected={settingsOpen()} onPress={() => openSettings()} />
      <AccountFooter compact />
    </Surface>
  );
}

export { spaceInitial };

/** Every place chosen here closes the drawer (a narrow browser), the one already open too. */
const closing = <A extends unknown[], R>(go: (...args: A) => R) => (...args: A): R => {
  closeNavigationDrawer();
  return go(...args);
};
const openChat = closing(openChatNow);
const openPlace = closing(openPlaceNow);
const openSettings = closing(openSettingsNow);
const selectRoom = closing(selectRoomNow);
const selectSpace = closing(selectSpaceNow);
const goPages = closing(goPagesNow);

/** The new-Space form is open (the rail's New Space opens the panel on it). */
const addingSpace = signal(false);

const activeRunCount = () => runs().filter(isActiveRun).length;
const listedSpaces = () => spaces().filter(space => !space.archived);
/** An agent run is going on in this Space (from the runs the app already loaded). */
const spaceRunning = (sid: string) => runs().some((r) => r.spaceId === sid && isActiveRun(r));

function spaceMenu(space: Space, prefix: "space" | "rail-space") {
  const sid = space.id;
  const id = (action: string) => `${prefix}-${action}:${sid}`;
  const settings = () => { closeNavigationDrawer(); openSpaceSettings(sid); };
  const danger = (action: "delete" | "leave") => { settings(); askDanger(action); };
  const edit = (operation: "rename" | "icon") => {
    const grant = sessionGuard(sid);
    const valid = () => grant() && spaces().some(s => s.id === sid && s.role === "owner");
    closeNavigationDrawer();
    editSidebarItem({ operation, kind: "Space", name: space.name, icon: space.icon, valid, save: async patch => {
      const client = apiClient();
      if (!client || !valid()) return false;
      const saved = await client.updateSpace(sid, patch);
      if (!valid()) return false;
      updateSpaceMetadata(sid, { name: saved.name, ...(saved.icon !== undefined && { icon: saved.icon }) });
      return true;
    } });
  };
  const origin = prefix === "rail-space" ? "rail" : "sidebar";
  return sidebarMenu({ kind: "space", owner: space.role === "owner" }, {
    rename: { id: id("rename"), onPress: () => edit("rename") },
    icon: { id: id("icon"), onPress: () => edit("icon") },
    mute: muteItem(id("mute"), { kind: "space", space_id: sid }, spaceUnread(sid).muted, origin),
    archive: archiveAction({ kind: "space", id: sid }, id("archive"), space.archived, origin),
    settings: { id: id("settings"), onPress: settings },
    extra: [...(prefix === "space" ? [
      { id: id("agents"), label: "Agents", onPress: () => openSpaceSettings(sid, "agents") },
      { id: id("prefs"), label: "Your preferences", onPress: () => openSpaceSettings(sid, "preferences") },
    ] : []), { id: prefix === "space" ? id("menu-pages") : id("pages"), label: "Pages", onPress: () => goPages({ kind: "home", spaceId: sid }) }],
    delete: { id: id("delete"), onPress: () => danger("delete") },
    leave: { id: id("leave"), onPress: () => danger("leave") },
  });
}

function SpacesSection(props: { visible: boolean }) {
  const adding = addingSpace;
  const name = signal("");
  const spaceExpanded = (sid: string) => (mainPlace() === "space" && activeSpaceId() === sid)
    || (mainPlace() === "pages" && pagesRoute().spaceId === sid);
  return (
    <Column gap={1} padY={2}>
      {/* The same 12-point inset as the rows' icons; + shows on hover and focus. */}
      <SectionHeader
        label="Spaces"
        action={{
          icon: adding() ? "close" : "plus",
          label: adding() ? "Cancel new Space" : "New Space",
          tooltip: adding() ? "Cancel" : "New Space",
          testID: "new-space-toggle",
          shown: adding() || spaces().length === 0,
          onPress: () => adding.set(!adding()),
        }}
      />
      <If when={!creatingSpace() && runnerOfferCount()}>
        {(count) => (
          <Banner testID="runner-offer" tone="neutral" variant="inline" title="Use this computer's runner?"
            message={`${count()} of your Spaces ${count() === 1 ? "has" : "have"} no runner. Attaching lets their agents list and read files in a folder on this computer.`}>
            <Row gap={1} wrap>
              <Action compact testID="runner-offer-choose" label="Choose Spaces…" variant="ghost"
                onPress={() => { if (!creatingSpace() && runnerOfferCount()) openSettings("runners"); }} />
              <Action compact testID="runner-offer-dismiss" label="Not now" variant="ghost"
                onPress={() => { if (!creatingSpace() && runnerOfferCount()) dismissRunnerOffer(); }} />
            </Row>
          </Banner>
        )}
      </If>
      <If when={adding()}>
        <Column padX={2} padY={1} gap={2}>
          <CreateSpaceForm name={name} setName={name.set} visible={props.visible}
            onCreated={() => { name.set(""); adding.set(false); }} />
        </Column>
      </If>
      <Each of={listedSpaces()} key={(space) => space.id}>
        {(space) => (
          <Column gap={1}>
            <NavItem
              testID={`space:${space().id}`}
              label={space().name}
              tile={{ initial: spaceInitial(space().name), seed: space().id, mark: space().icon }}
              expanded={spaceExpanded(space().id)}
              dot={spaceRunning(space().id) ? "the agent is working here" : undefined}
              unread={spaceUnread(space().id)}
              muted={spaceUnread(space().id).muted}
              tooltip={space().role === "owner" ? `${space().name} · you own this Space` : undefined}
              emphasis={space().id === activeSpaceId()}
              selected={false}
              onPress={() => void selectSpace(space().id)}
              menu={{
                testID: `space-menu:${space().id}`,
                accessibilityLabel: `More for ${space().name}`,
                items: spaceMenu(space(), "space"),
              }}
            />
            <If when={spaceExpanded(space().id)}>
              <If when={space().id === activeSpaceId()}><RoomTree /></If>
              <NavGroup>
                <NavItem testID={`space-pages:${space().id}`} label="Pages" icon="file" depth={1}
                  selected={selectedPages(space().id)}
                  onPress={() => goPages({ kind: "home", spaceId: space().id })} />
                <If when={mainPlace() === "pages" && pagesRoute().spaceId === space().id}>
                  <Each of={pages().filter(page => page.space_id === space().id)} key={page => page.id}>
                    {page => <NavItem testID={`space-page:${page().id}`} label={page().title} mark={page().icon}
                      icon="file" depth={2} selected={selectedPage(page().id)}
                      menu={{ testID: `space-page-menu:${page().id}`, accessibilityLabel: `More for ${page().title}`, items: pageMenu(page(), "space-page") }}
                      onPress={() => goPages({ kind: "page", id: page().id, spaceId: space().id })} />}
                  </Each>
                </If>
              </NavGroup>
            </If>
          </Column>
        )}
      </Each>
      <If when={spaces().length === 0 && !adding()}>
        <Column padX={2} padY={1}>
          <Label variant="caption" color="muted">
            No Spaces yet. Create one, or ask a Space owner to add you.
          </Label>
        </Column>
      </If>
    </Column>
  );
}

function selectedPages(spaceId?: string) {
  const route = pagesRoute();
  return mainPlace() === "pages" && route.spaceId === spaceId
    && (route.kind !== "page" || !pages().some(p => p.id === route.id && p.pinned));
}

function selectedPage(id: string) {
  const route = pagesRoute();
  return mainPlace() === "pages" && route.kind === "page" && route.id === id;
}

function PinnedPages() {
  const pinned = () => {
    const names = new Map(spaces().map(s => [s.id, s.name]));
    return pages().filter(p => p.pinned).sort((a, b) =>
      Number(!!a.space_id) - Number(!!b.space_id)
      || (names.get(a.space_id ?? "") ?? "").localeCompare(names.get(b.space_id ?? "") ?? "")
      || (a.position ?? Number.MAX_SAFE_INTEGER) - (b.position ?? Number.MAX_SAFE_INTEGER)
      || a.title.localeCompare(b.title));
  };
  return <If when={pinned().length}>
    <NavGroup testID="pinned-pages">
      <Each of={pinned()} key={p => p.id}>{p =>
        <NavItem depth={1} icon="file" label={p().title} mark={p().icon}
          testID={`pinned-page:${p().id}`} selected={selectedPage(p().id)}
          menu={{ testID: `pinned-page-menu:${p().id}`, accessibilityLabel: `More for ${p().title}`, items: pageMenu(p(), "pinned-page") }}
          onPress={() => goPages({ kind: "page", id: p().id, spaceId: p().space_id ?? undefined })} />
      }</Each>
    </NavGroup>
  </If>;
}

type TreeRow = { room: Room; depth: number };

/** Rooms in server order, each thread right under the room it was delegated from. */
export function roomTree(list: readonly Room[]): TreeRow[] {
  list = list.filter(room => !room.archived && room.anchorEventId === undefined);
  const ids = new Set(list.map((r) => r.id));
  const children = new Map<string, Room[]>();
  const roots: Room[] = [];
  for (const room of list) {
    if (room.parentRoomId && ids.has(room.parentRoomId) && room.parentRoomId !== room.id) {
      children.set(room.parentRoomId, [...(children.get(room.parentRoomId) ?? []), room]);
    } else roots.push(room);
  }
  const out: TreeRow[] = [];
  const seen = new Set<string>();
  const walk = (room: Room, depth: number) => {
    if (seen.has(room.id)) return; // guards against cycles
    seen.add(room.id);
    out.push({ room, depth });
    for (const child of children.get(room.id) ?? []) walk(child, depth + 1);
  };
  for (const root of roots) walk(root, 1);
  for (const room of list) if (!seen.has(room.id)) walk(room, 1); // members of a cycle
  return out;
}

const roomCount = (rid: string) => roomUnread(activeSpaceId() ?? "", rid);
const roomMuted = (rid: string) => roomCount(rid).muted;
function roomActions(sid: string, room: Room) {
  const kind = room.parentRoomId ? "thread" : "room";
  const prefix = kind === "thread" ? "space-thread" : "room";
  const id = (verb: string) => `${prefix}-${verb}:${room.id}`;
  const owner = spaces().find(s => s.id === sid)?.role === "owner";
  const edit = (operation: "rename" | "icon") => {
    const grant = sessionGuard(sid);
    const valid = () => grant() && spaces().some(s => s.id === sid && s.role === "owner")
      && roomsOf(sid).some(r => r.id === room.id);
    closeNavigationDrawer();
    editSidebarItem({ operation, kind, name: room.name, icon: room.icon, valid,
      save: patch => saveRoomMetadata(sid, room.id, patch) });
  };
  const archive = archiveAction({ kind, id: room.id, spaceId: sid }, id("archive"), room.archived);
  const [remove] = deleteThreadAction(sid, room, id("delete"));
  return {
    menu: sidebarMenu({ kind, owner, lastRoom: !remove }, {
      rename: { id: id("rename"), onPress: () => edit("rename") },
      icon: { id: id("icon"), onPress: () => edit("icon") },
      mute: muteItem(`room-mute:${room.id}`, { kind: "room", space_id: sid, room_id: room.id }, roomMuted(room.id)),
      archive, delete: remove,
    }),
    quick: kind === "thread" ? [archive, ...(remove ? [remove] : [])] : undefined,
  };
}

function RoomTree() {
  const adding = signal(false);
  const name = signal("");
  const formError = signal("");
  const submit = async () => {
    if (!name().trim()) {
      formError.set("Room name can't be empty.");
      announce("Room name can't be empty.");
      return;
    }
    formError.set("");
    if (await createRoom(name(), { onError: (msg) => { formError.set(msg); announce(msg); } })) {
      name.set("");
      formError.set("");
      adding.set(false);
    }
  };
  return (
    <NavGroup testID="room-list">
      <Each of={roomTree(rooms())} key={(row) => row.room.id}>
        {(row) => {
          const actions = () => roomActions(activeSpaceId() ?? "", row().room);
          return <NavItem
            testID={`room:${row().room.id}`}
            label={row().room.name}
            icon={row().room.parentRoomId ? "thread" : "hash"}
            mark={row().room.icon}
            depth={row().depth}
            unread={roomCount(row().room.id)}
            muted={roomMuted(row().room.id)}
            selected={row().room.id === activeRoomId() && view() === "room" && mainPlace() === "space"}
            onPress={() => selectRoom(row().room.id)}
            menu={{
              testID: row().room.parentRoomId ? `space-thread-menu:${row().room.id}` : `room-menu:${row().room.id}`,
              accessibilityLabel: `More for ${row().room.name}`,
              items: actions().menu,
            }}
            quickActions={actions().quick}
          />;
        }}
      </Each>
      <If
        when={adding()}
        else={
          // In line with the rooms: the plus where their # is.
          <NavItem testID="new-room-toggle" label="New room" icon="plus" depth={1} selected={false} onPress={() => adding.set(true)} />
        }
      >
        <Column padX={2} padY={1} gap={2}>
          <Field testID="new-room-name" accessibilityLabel="New room name" value={name()}
            onChange={(next) => { formError.set(""); name.set(next); }} placeholder="Room name" autoFocus maxLength={80} onSubmit={() => void submit()} />
          <If when={formError()}>
            {(message) => <Label variant="caption" color="danger" testID="new-room-error">{message()}</Label>}
          </If>
          <Row gap={2}>
            <Action testID="create-room" label="Create room" busyLabel="Creating…" busy={creatingRoom()}
              disabled={!name().trim()} variant="primary" onPress={() => void submit()} />
            <Action label="Cancel" variant="ghost" onPress={() => { formError.set(""); adding.set(false); }} />
          </Row>
        </Column>
      </If>
    </NavGroup>
  );
}

/**
 * Where this session is connected. "On this device" only for the workspace
 * this app itself hosts (`hosted`: src/localWorkspace.ts `onLocalWorkspace`),
 * never from the URL: a loopback address may be a port forward to another
 * computer. Every other session shows the host and URL it connected to.
 */
export function serverPlace(url: string | null, hosted: boolean): { local: boolean; title: string; detail: string } {
  if (!url) return { local: false, title: "Not connected", detail: "" };
  if (hosted) return { local: true, title: "On this device", detail: url };
  try {
    return { local: false, title: new URL(url).host, detail: url };
  } catch {
    return { local: false, title: url, detail: url };
  }
}

/** The connection as the account line shows it: a dot, words only when not online. */
export function connectionStatus(phase: "online" | "retrying" | string): { tone: Tone; label: string; text?: string } {
  if (phase === "online") return { tone: "success", label: "Connection: Online" };
  if (phase === "retrying") return { tone: "warning", label: "Connection: Reconnecting", text: "Reconnecting" };
  return { tone: "neutral", label: "Connection: Connecting", text: "Connecting" };
}

/**
 * Who is signed in (picture, profile name), and where, once: "On this
 * device" for the app-hosted workspace, else the server's host, with the
 * connection's dot beside it. The menu copies the server URL or the user's
 * stable ID (what Space owners add), and signs out. `compact`: only the
 * picture, for the rail.
 */
function AccountFooter(props: { compact?: boolean }) {
  const copied = signal<string | null>(null);
  let timer: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => timer && clearTimeout(timer));
  const copy = (value: string | null, done: string) => {
    if (!value) return;
    Clipboard.writeText(value)
      .then(() => {
        copied.set(done);
        announce(done);
        if (timer) clearTimeout(timer);
        timer = setTimeout(() => copied.set(null), 1500);
      })
      .catch(() => {});
  };
  const server = () => serverPlace(connectedTo(), onLocalWorkspace());
  const name = () => profileName(me()) ?? me() ?? "";
  const connection = () => connectionStatus(status().phase);
  void loadSavedServers();
  // Item ids are the testIDs: account-menu opens them. The Workspaces group
  // switches straight to this computer's workspace or a saved server. Sign
  // out ends this session and forgets its server's token in memory.
  const items = (): readonly AccountMenuItem[] => [
    ...workspaceItems(),
    ...(settingsPageDot("about") ? [{ id: "account-update", label: "Update available", onPress: () => openSettings("about") }] : []),
    { id: "copy-server-url", label: "Copy server URL", icon: "copy", onPress: () => copy(connectedTo(), "Server URL copied") },
    { id: "copy-id", label: "Copy ID", icon: "copy", onPress: () => copy(me(), "ID copied") },
    { id: "disconnect", label: "Sign out", icon: "logout", destructive: true, onPress: () => signOut() },
  ];
  const where = () => (server().local ? "on this device" : `connected to ${server().title}`);
  // The accessible name ends with "<where>. Account menu": screen readers and
  // the native packaged-app checks (UI Automation, release.yml) rely on it, so
  // the connection goes before the place, never after it.
  return (
    <Column padX={props.compact ? 0 : 2} padY={2} gap={1} testID={props.compact ? "rail-account" : "active-server"}>
      <AccountMenu
        testID={props.compact ? "rail-account-menu" : "account-menu"}
        compact={props.compact}
        accessibilityLabel={`${name()}, ${connection().label}, ${where()}. Account menu`}
        avatar={<PersonAvatar userId={me()} name={name()} size={props.compact ? "md" : "sm"} />}
        name={name()}
        detail={webNotSecure() ? `${server().title} · Not secure` : server().title}
        detailIcon={server().local ? "device" : "server"}
        status={{ ...connection(), testID: props.compact ? "rail-connection-state" : "connection-state" }}
        note={me() ?? undefined}
        items={items()}
      />
      <If when={!props.compact}>
        <WorkspaceNotice />
      </If>
      <If when={props.compact ? null : copied()}>
        {(message) => (
          <Row padX={2}>
            <Label variant="caption" color="success" testID="account-copied">
              {message()}
            </Label>
          </Row>
        )}
      </If>
    </Column>
  );
}
