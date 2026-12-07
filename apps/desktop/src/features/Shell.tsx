import { announce, cleanup, effect, keymap, untracked } from "nsh";
import { actionError, activeChatThreadId, activeRoom, activeRoomId, activeSpaceId, mainPlace, me, notice, openSettings, replyPane, settingsOpen, spaces, status } from "../store";
import { refreshPages } from "../pagesState";
import { Action, AppTopBar, Banner, Column, compactWidth, modalOpen, PanelToggle, Surface } from "../ui";
import { ChatHeaderActions, ChatHeaderTitle, ChatView } from "./ChatView";
import { ArchiveView } from "./ArchiveView";
import { LibraryHome } from "./library/LibraryView";
import { PagesView } from "./pages/PagesView";
import { ScheduledTasksView } from "./ScheduledTasksView";
import { SearchView } from "./SearchView";
import { SettingsModal } from "./SettingsView";
import { VoicePlayer } from "./voice/VoiceControls";
import { SpaceSettingsModal } from "./space/SpaceSettings";
import { Sidebar } from "./Sidebar";
import { RoomHeaderActions, RoomHeaderTitle, SpaceView } from "./SpaceView";
import { TopSearch } from "./TopSearch";
import { ForwardEntry } from "./forward/ForwardEntry";
import { DmHeader, DmView } from "./dms/DmView";
import { activeDm, dmDraftPending, watchDmFocus } from "./dms/state";
import { registerUnsentCheck } from "../savedWorkspaces";
import { clearMuteError, muteError, muteErrorOrigin, watchNotifications } from "../notifications";
import { archiveError, archiveErrorOrigin, clearArchiveError } from "./archiveState";
import { closeNavigationDrawer, navigationDrawerOpen, navigationMode, navigationShown, toggleNavigation } from "./navigation";
import { BridgeProbe } from "./inspector/BridgeProbe";
import { UnsavedFilesGuard } from "./inspector/UnsavedGuard";
import { unsavedCount } from "./inspector/filesState";
import { BrowserLayer } from "./inspector/WebTab";

registerUnsentCheck(dmDraftPending);
registerUnsentCheck(() => unsavedCount() > 0);

/**
 * The signed-in app: the sidebar (its icon rail while collapsed; nothing on
 * a narrow window; a drawer in a narrow browser), then the main panel: one
 * header row (the sidebar's toggle, the place's title and actions, the
 * search box, which mod+k focuses), under it the Chat, Library, Search,
 * Scheduled tasks, or a Space's room. Settings opens as a modal over all of
 * it and leaves the main panel mounted, so closing it returns to the same
 * place, draft and scroll.
 */
export function Shell() {
  watchDmFocus();
  watchNotifications();
  try {
    // Removed with the Shell: signing out and in again never stacks it.
    cleanup(keymap.bind("mod+,", () => openSettings()));
    cleanup(keymap.bind("mod+b", () => { if (!modalOpen()) toggleNavigation(); }, { when: "always" }));
  } catch {
    /* a platform that keeps this keystroke: the sidebar's Settings still opens it */
  }
  let lastPagesScope = "";
  effect(() => {
    const scope = JSON.stringify([me(), mainPlace() === "pages", ...spaces().map(s => s.id).sort()]);
    if (scope !== lastPagesScope) {
      lastPagesScope = scope;
      if (me()) untracked(() => void refreshPages());
    }
  });
  // The drawer (a narrow browser) closes once a place is chosen, or Settings opens over it.
  effect(() => {
    void [mainPlace(), activeSpaceId(), activeRoomId(), activeChatThreadId(), activeDm()?.id, settingsOpen()];
    untracked(closeNavigationDrawer);
  });
  // A Space's room and the Chat put their title and actions in the same header row.
  const inRoom = () => mainPlace() === "space";
  const inChat = () => mainPlace() === "chat";
  const title = () => inRoom() ? <RoomHeaderTitle /> : inChat() ? <ChatHeaderTitle />
    : mainPlace() === "dm" && !compactWidth() ? <DmHeader /> : undefined;
  // The search box turns into an icon first, before the title and the actions give way.
  const searchRoom = () => inRoom() ? 680 : inChat() || mainPlace() === "dm" ? 520 : 360;
  // Construct one Pages route owner. The owner mounts just the active slot.
  const pagesPane = <PagesView />;
  // Errors from Mute/Archive controls whose inline host isn't on screen (rail,
  // chat header, collapsed sidebar, or closed drawer) surface right under the top bar.
  const sidebarPanelVisible = () => navigationMode() === "full" || navigationDrawerOpen();
  const topMuteError = () => {
    const msg = muteError();
    if (!msg) return "";
    const origin = muteErrorOrigin();
    if (origin === "sidebar" && sidebarPanelVisible()) return "";
    if (origin === "dm-inbox" && mainPlace() === "dm" && !activeDm()) return "";
    return msg;
  };
  const topArchiveError = () => {
    const msg = archiveError();
    if (!msg) return "";
    const origin = archiveErrorOrigin();
    if (origin === "sidebar" && sidebarPanelVisible()) return "";
    if (origin === "thread-pane" && mainPlace() === "space" && !!replyPane()) return "";
    if (origin === "pages-home" && mainPlace() === "pages") return "";
    return msg;
  };
  // Screens without a composer (Library, Pages, Archive, Scheduled tasks, DM,
  // Search, and a Space with no active room) surface actionError/notice here.
  const composerVisible = () => mainPlace() === "chat" || (mainPlace() === "space" && !!activeRoom());
  const topActionError = () => !composerVisible() && mainPlace() !== "space" && status().phase !== "retrying" ? actionError() : null;
  const topNotice = () => !composerVisible() && !topActionError() ? notice() : null;
  let lastAnnounced = "";
  effect(() => {
    const msg = topActionError() ?? topNotice() ?? "";
    if (msg && msg !== lastAnnounced) announce(msg);
    lastAnnounced = msg;
  });
  return (
    <Surface variant="app" testID="workspace">
      <Sidebar mode={navigationMode()} />
      <Column grow testID="main-panel">
        <AppTopBar
          testID="top-bar"
          leading={
            <PanelToggle side="left" name="workspace navigation" expanded={navigationShown()}
              shortcut="B" testID="toggle-navigation" onPress={toggleNavigation} />
          }
          title={title()}
          trailing={inRoom() ? <RoomHeaderActions /> : inChat() ? <ChatHeaderActions /> : undefined}
          search={<TopSearch />}
          collapseSearchBelow={searchRoom()}
        />
        <If when={topActionError()}>
          {message => <Banner testID="action-error" tone="danger" message={message()}
            action={<Action compact label="Dismiss" onPress={() => actionError.set(null)} />} />}
        </If>
        <If when={topNotice()}>
          {message => <Banner testID="notice" tone="system" message={message()}
            action={<Action compact label="Dismiss" onPress={() => notice.set(null)} />} />}
        </If>
        <If when={topMuteError()}>
          {message => <Banner testID="app-mute-error" tone="danger" message={message()}
            action={<Action compact label="Dismiss" onPress={clearMuteError} />} />}
        </If>
        <If when={topArchiveError()}>
          {message => <Banner testID="app-archive-error" tone="danger" message={message()}
            action={<Action compact label="Dismiss" onPress={clearArchiveError} />} />}
        </If>
        <If when={mainPlace() === "chat"}>
          <ChatView />
        </If>
        <If when={mainPlace() === "library"}>
          <LibraryHome />
        </If>
        <If when={mainPlace() === "search"}>
          <SearchView />
        </If>
        {pagesPane}
        <If when={mainPlace() === "schedules"}>
          <ScheduledTasksView />
        </If>
        <If when={mainPlace() === "archive"}>
          <ArchiveView />
        </If>
        <If when={mainPlace() === "space"}>
          <SpaceView />
        </If>
        <If when={mainPlace() === "dm"}>
          <DmView />
        </If>
      </Column>
      <BrowserLayer />
      <BridgeProbe />
      <UnsavedFilesGuard />
      <SettingsModal />
      <SpaceSettingsModal />
      <VoicePlayer />
      <ForwardEntry />
    </Surface>
  );
}
