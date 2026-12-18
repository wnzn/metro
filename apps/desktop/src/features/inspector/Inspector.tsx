// The inspector: a panel that floats over the Chat or a Space conversation,
// docked right; while it's open the conversation keeps its width free (no
// line runs under it) when at least 360 points stay for reading. Tabs: Context, Tools, Web, Files
// and Tasks (Spaces), Usage and Runs; a checklist in its header chooses which this
// device shows, and which facts the minimized strip shows (context used,
// active runs, tokens today, runner or web device online). It starts
// minimized. The header's toggle and mod+shift+b open and minimize it.
// Escape closes one thing at a time, innermost first: the inspector's
// checklist, then an open thread pane, then the inspector itself (outside a
// text field). Windows too narrow to float it beside the conversation open
// it as a sheet instead (an in-window panel on Linux).
//
// Width: its handle drags it from 320 points to all but a small part of the
// conversation (INSPECTOR_REMAINDER). The conversation keeps its lines clear
// of the panel while at least 360 points stay for reading; wider, the panel
// floats over it. The Web tab's Expand (saved on this device) fills the
// transcript area with the inspector until Restore; the composer and a
// thread pane stay. Expanded, the transcript is covered exactly as by the
// narrow Linux sheet (inspectorCoversConversation): it isn't on screen for
// read marks, notifications or automatic speech. The browser's native views
// live at the Shell's level (BrowserLayer), so no size change remounts them.
//
// Reads: an open tab refreshes on a timer; the minimized strip reads once
// as the conversation opens, then context after new messages (at most every
// 10 s) and after a run ends, usage after a run ends, and the runner or web
// device again only as the app comes back into use. Nothing refreshes while
// the app isn't in use.

import { sentence } from "../../ui/titleCase";
import { cleanup, effect, keymap, signal, untracked, windowSize } from "nsh";
import type { ViewRef } from "nsh";
import { CHAT_SCOPE } from "../../api/chatRunner";
import type { ContextBreakdown, PersonalUsage, SpaceCapabilities, SpaceUsage, WebDevices } from "../../api/inspector";
import { activeChatThread, activeEvents, isActiveRun, mainPlace, recordRoomRuns, replyPane, rooms, settingsOpen as appSettingsOpen, switchingSpace, watchRuns } from "../../store";
import { AnchoredPopover, Checkbox, Column, inspectorExpanded, inspectorPanel, Label, Modal, modalOpen, PanelToggle, ResizeHandle, Row } from "../../ui";
import { inspectorCoversConversation, inspectorExpandedShown, inspectorSheetOpen as sheetOpen, sidePanelFits } from "../../conversationLayout";
import { INSPECTOR_REMAINDER, inspectorHostWidth, InspectorButton, InspectorFloat, InspectorHeader, InspectorNote, InspectorStrip, InspectorTabs, StripFact } from "../../ui/inspector";
import type { Tone } from "../../ui";
import { loadSpaceAccess } from "../meta/state";
import { chatHasRunner, chatRunnerView, chatTasksSeen, loadChatRunner } from "../chatRunner/state";
import { ensureSpaceAgents } from "../space/agents";
import { contextPercent, ContextTab } from "./ContextTab";
import { FilesTab, unsavedFiles } from "./FilesTab";
import { activeRuns, roomRunCount, RunsTab } from "./RunsTab";
import { TasksTab } from "./TasksTab";
import { taskInspector, taskRoomId, taskScopeId } from "./taskState";
import { taskInspectorNavigation } from "./taskNavigation";
import type { TaskInspectorRegistration } from "./taskNavigation";
import {
  appInUse,
  chooseTab,
  currentTab,
  deviceTimeZone,
  inspectorConfig,
  inspectorTarget,
  resource,
  setFactShown,
  setTabShown,
  STRIP_FACTS,
  TABS,
  targetKey,
  visibleTabs,
  runnerPresence,
  tabOffered,
} from "./state";
import type { InspectorPlace, InspectorTab, InspectorTarget } from "./state";
import { ChatToolsTab, SpaceToolsTab } from "./ToolsTab";
import { tokensText, UsageTab } from "./UsageTab";
import { WebTab } from "./WebTab";
import { setRevealer } from "./browser";
import "./browserHost";

/** A thread pane shows beside the room (it takes Escape before the inspector). */
const threadPaneShown = () => !!replyPane() && sidePanelFits();

/** The inspector's checklist popover is open: Escape closes it before anything else. */
export const inspectorSettingsOpen = signal(false);

/**
 * Opens the inspector on its Web tab wherever a conversation is on screen
 * (the agent browser shows itself there); false when none is.
 */
export function revealWebTab(): boolean {
  const where = untracked(mainPlace);
  if (where !== "chat" && where !== "space") return false;
  if (!untracked(inspectorConfig).tabs.web) setTabShown("web", true, where);
  chooseTab(where, "web");
  if (untracked(sidePanelFits)) inspectorPanel.expand();
  else sheetOpen.set(true);
  return true;
}
setRevealer(revealWebTab);

/** The inspector shows its tabs: floating on a wide window, as a sheet on a narrow one. */
export const inspectorOpen = () => sidePanelFits() ? inspectorPanel.open() : sheetOpen();

export function toggleInspector() {
  if (sidePanelFits()) inspectorPanel.toggle();
  else sheetOpen.set(!untracked(sheetOpen));
}

export function minimizeInspector() {
  if (untracked(sidePanelFits)) inspectorPanel.collapse();
  sheetOpen.set(false);
}

/** Points the conversation keeps free at its right for the open, floating panel (its width and margin); 0 otherwise. */
export const inspectorReserve = () => sidePanelFits() && inspectorPanel.open() ? inspectorPanel.width() + 16 : 0;

/** The header's button for the inspector: it says how many runs are active, with a dot. */
export function InspectorToggle(props: { place: InspectorPlace }) {
  const active = activeRuns;
  return (
    <PanelToggle side="right" name="inspector" testID="inspector-toggle"
      status={active() ? `${active()} active ${active() === 1 ? "run" : "runs"}` : undefined}
      attention={active() > 0} expanded={inspectorOpen()} shortcut="Shift+B" onPress={toggleInspector} />
  );
}

/** The inspector of the conversation the composer writes to; mount it in that conversation's InspectorHost. */
export function Inspector(props: { place: InspectorPlace }) {
  effect(() => { if (sidePanelFits()) sheetOpen.set(false); });
  cleanup(() => sheetOpen.set(false));
  try {
    cleanup(keymap.bind("mod+shift+b", () => { if (!modalOpen() || sheetOpen()) toggleInspector(); }, { when: "always" }));
  } catch { /* The header button works on hosts that reserve this shortcut. */ }
  const floating = () => sidePanelFits() && inspectorPanel.open();
  const sheet = () => !sidePanelFits() && sheetOpen();
  // As wide as the conversation allows, leaving a small part of it showing.
  effect(() => {
    // Before the host is laid out, the window's width stands in (always a finite limit).
    const w = inspectorHostWidth() ?? windowSize().width;
    inspectorPanel.setLimit(w - INSPECTOR_REMAINDER);
  });
  // GTK draws a native dialog over the Shell, including the persistent
  // WebViews. Keep the narrow inspector in the same window layer as those
  // views, without remounting a tab or changing its document on resize.
  const inWindowSheet = () => !sidePanelFits() && inspectorCoversConversation();
  const tab = () => currentTab(props.place);
  /** Expanded over the transcript: a wide window, open on the Web or Files tab, and the person's saved Expand. */
  const expanded = () => floating() && inspectorExpanded.on() && (tab() === "web" || tab() === "files");
  effect(() => { const on = expanded(); untracked(() => { if (inspectorExpandedShown() !== on) inspectorExpandedShown.set(on); }); });
  cleanup(() => inspectorExpandedShown.set(false));
  const panel = () => floating() || inWindowSheet();
  const modalSheet = () => sheet() && !inWindowSheet();
  // Escape: the checklist closes itself, a thread pane beside the room goes
  // next (SpaceView binds that), and only then does the inspector minimize.
  effect(() => {
    if (!panel() || modalOpen() || inspectorSettingsOpen() || threadPaneShown()) return;
    return keymap.bind("escape", minimizeInspector, { when: "notEditing" });
  });
  const target = inspectorTarget;
  const facts = () => inspectorConfig().facts;
  /** A native dialog covers the strip; an in-window panel replaces it. */
  const strip = () => !panel();
  const wants = (t: InspectorTab) => (floating() || sheet()) && tab() === t;
  const key = () => targetKey(target());
  const room = () => { const t = target(); return t?.kind === "room" ? t : null; };
  const chat = () => { const t = target(); return t?.kind === "chat" ? t : null; };

  const agentId = signal<string | null>(null);
  let agentSpace: string | null = null;
  effect(() => {
    const sid = room()?.spaceId ?? null;
    if (sid !== agentSpace) { agentSpace = sid; agentId.set(null); }
  });

  // What the strip waits for: new messages here, and the end of a run.
  const messages = () => activeEvents().filter(e => e.kind !== "activity").length;
  const runsEnded = signal(0);
  let runningBefore = 0;
  effect(() => {
    const n = activeRuns();
    if (n < runningBefore) untracked(() => runsEnded.set(runsEnded() + 1));
    runningBefore = n;
  });
  /** Counts the times tab `t` opened (a read reason; closing it isn't one). */
  const opened = (t: InspectorTab) => {
    const n = signal(0);
    let was = false;
    effect(() => {
      const now = wants(t);
      if (now && !was) untracked(() => n.set(n() + 1));
      was = now;
    });
    return n;
  };
  const tasksOpened = opened("tasks");
  const toolsOpened = opened("tools"), filesOpened = opened("files"), contextOpened = opened("context"), usageOpened = opened("usage");

  const context = resource<ContextBreakdown>({
    key: () => key() && (wants("context") || strip() && facts().context) ? `ctx:${key()}:${agentId() ?? ""}` : null,
    load: (c, s) => {
      const t = untracked(target)!;
      return t.kind === "chat" ? c.chatContext(t.thread, s) : c.roomContext(t.spaceId, t.roomId, untracked(agentId), s);
    },
    refreshMs: () => wants("context") ? 30_000 : null,
    triggers: [
      { on: messages, delayMs: () => untracked(() => wants("context")) ? 1_200 : 10_000 },
      { on: runsEnded, delayMs: () => 1_200 },
    ],
  });
  const caps = resource<SpaceCapabilities>({
    key: () => { const r = room(); return r && (wants("tools") || wants("files") || wants("context") || strip() && facts().presence) ? `caps:${r.spaceId}` : null; },
    load: (c, s) => c.spaceCapabilities(untracked(room)!.spaceId, s),
    refreshMs: () => wants("tools") || wants("files") || wants("context") ? 30_000 : null,
    returnMs: 30_000,
    // Opening one of its tabs reads it again (the strip's answer may be old).
    triggers: [{ on: () => toolsOpened() + filesOpened() + contextOpened(), delayMs: () => 0 }],
  });
  // The Chat's runner (what Files and Tasks can use): read as the Chat opens,
  // when a tab opens and as the app comes back into use.
  effect(() => {
    if (!chat()) return;
    untracked(() => void loadChatRunner());
  });
  // Back in use: what was read while away may be old (no read while the app isn't in use).
  effect(() => {
    if (chat() && appInUse()) untracked(() => void loadChatRunner());
  });
  effect(() => {
    if (chat() && (filesOpened() || tasksOpened())) untracked(() => void loadChatRunner(true));
  });
  const taskRoom = () => switchingSpace() ? null : room() ?? (chat() && chatHasRunner() ? chat() : null);
  const tasks = taskInspector({
    room: taskRoom, events: activeEvents, runsEnded,
    mode: () => appSettingsOpen() ? null : wants("tasks") ? "tab"
      : facts().tasks && (chat() ? !inspectorOpen() || !tabOffered("tasks", "chat") : !inspectorOpen()) ? "strip" : null,
  });
  // Tasks that exist keep the Chat's tab even when the tasks tool is off now.
  effect(() => {
    if (!chat()) return;
    const seen = (tasks.count()?.running ?? 0) > 0 || (tasks.page()?.tasks.length ?? 0) > 0;
    untracked(() => { if (chatTasksSeen() !== seen) chatTasksSeen.set(seen); });
  });
  effect(() => {
    const r = taskRoom();
    if (!r || appSettingsOpen() || !appInUse()) return;
    const registration: TaskInspectorRegistration = {
      spaceId: taskScopeId(r), roomId: taskRoomId(r),
      show(t) {
        untracked(() => {
          if (taskInspectorNavigation() !== registration || t.spaceId !== taskScopeId(r) || t.roomId !== taskRoomId(r) ||
              !appInUse() || !tasks.requestReveal(t)) return;
          if (!inspectorConfig().tabs.tasks) setTabShown("tasks", true, props.place);
          chooseTab(props.place, "tasks");
          if (sidePanelFits()) inspectorPanel.expand();
          else sheetOpen.set(true);
        });
      },
    };
    taskInspectorNavigation.set(registration);
    return () => {
      if (untracked(taskInspectorNavigation) === registration) taskInspectorNavigation.set(null);
    };
  });
  const taskCaps = resource<SpaceCapabilities>({
    key: () => { const r = room(); return r && !switchingSpace() && wants("tasks") && !appSettingsOpen() ? `task-caps:${r.spaceId}` : null; },
    load: (c, s) => c.spaceCapabilities(untracked(room)!.spaceId, s),
    activeOnly: true,
    refreshMs: () => 30_000,
  });
  effect(() => {
    const v = caps.value(), r = room();
    if (!r || !v || v.key !== `caps:${r.spaceId}` || !v.data) return;
    const online = v.data.runner ? v.data.runner.online : null;
    untracked(() => {
      const before = runnerPresence();
      if (before?.spaceId !== r.spaceId || before.online !== online) runnerPresence.set({ spaceId: r.spaceId, online });
    });
  });
  const usage = resource<PersonalUsage>({
    key: () => key() && (wants("usage") || strip() && facts().tokens) ? `usage:${key()}:${deviceTimeZone()}` : null,
    load: (c, s) => c.personalUsage(untracked(deviceTimeZone), usageConversation(untracked(target)!), s),
    refreshMs: () => wants("usage") ? 60_000 : null,
    triggers: [{ on: runsEnded, delayMs: () => 1_200 }, { on: usageOpened, delayMs: () => 0 }],
  });
  const spaceUsage = resource<SpaceUsage>({
    key: () => { const r = room(); return r?.owner && wants("usage") ? `space-usage:${r.spaceId}` : null; },
    load: (c, s) => c.spaceUsage(untracked(room)!.spaceId, s),
    refreshMs: () => 60_000,
  });
  const devices = resource<WebDevices>({
    key: () => chat() && (wants("tools") || strip() && facts().presence) ? "web-devices" : null,
    load: (c, s) => c.webDevices(s),
    refreshMs: () => wants("tools") ? 30_000 : null,
    returnMs: 30_000,
    triggers: [{ on: toolsOpened, delayMs: () => 0 }],
  });
  // A room's active runs, which its loaded events may not all show: read as
  // the room opens, after its events change (at most every 5 s) and as the
  // app comes back into use; never on a timer.
  const roomRuns = resource<number>({
    key: () => { const r = room(); return r ? `${r.spaceId}:${r.roomId}` : null; },
    load: async (c, s) => {
      const r = untracked(room)!;
      const list = await c.listRuns({ spaceId: r.spaceId, roomId: r.roomId }, s);
      recordRoomRuns(r.spaceId, r.roomId, list);
      return list.filter(isActiveRun).length;
    },
    returnMs: 30_000,
    triggers: [{ on: () => activeEvents().length, delayMs: () => 5_000 }, { on: runsEnded, delayMs: () => 250 }],
  });
  effect(() => {
    const v = roomRuns.value();
    roomRunCount.set(v?.data !== undefined ? { key: v.key, count: v.data } : null);
  });
  cleanup(() => roomRunCount.set(null));
  const webChat = resource<boolean | null>({
    key: () => chat() && wants("tools") ? "web-chat" : null,
    load: c => c.webSearchChatPref(),
  });
  effect(() => { if (chat() && wants("tools")) untracked(() => void loadSpaceAccess()); });
  effect(() => {
    const r = room();
    if (r && (wants("context") || room() && wants("tasks") && !appSettingsOpen() && appInUse())) untracked(() => void ensureSpaceAgents(r.spaceId).catch(() => {}));
  });
  // A Space's runs list is read only while its Runs tab shows (the Chat reads it anyway).
  effect(() => {
    if (!room() || !wants("runs")) return;
    return untracked(watchRuns);
  });

  const unsupported = (v: { state: string; problem?: { status: number | null } } | null | undefined) => v?.state === "error" && v.problem?.status === 404;
  const stripFacts = () => {
    const f = facts();
    // A phone-width window keeps the strip on one line with shorter words; the spoken label stays whole.
    const narrow = windowSize().width < 600;
    const out: { key: string; text: string; dot?: Tone; attention?: boolean; label: string }[] = [];
    if (f.context) {
      const c = context.value()?.data;
      const p = c ? contextPercent(c) : null;
      // While it loads (or after another failure) the fact is omitted; only a server without it says N/A.
      if (p !== null) out.push({ key: "context", text: `Context ${p}%`, label: sentence(`context ${p}% used`) });
      else if (unsupported(context.value())) out.push({ key: "context", text: "Context N/A", label: sentence("context not available on this server") });
    }
    if (f.runs) {
      const n = activeRuns();
      out.push({ key: "runs", text: n ? `${n} running` : narrow ? "No runs" : "No active runs", attention: n > 0, label: n ? sentence(`${n} active ${n === 1 ? "run" : "runs"}`) : sentence("no active runs") });
    }
    const taskCount = (room() || chat() && chatHasRunner()) && f.tasks ? tasks.count()?.running : undefined;
    if (taskCount !== undefined) {
      out.push({ key: "tasks", text: taskCount === 0 ? "No tasks" : `${taskCount} ${taskCount === 1 ? "task" : "tasks"}`,
        label: taskCount === 0 ? sentence("no background tasks running") : sentence(`${taskCount} background ${taskCount === 1 ? "task" : "tasks"} running`) });
    }
    if (f.tokens) {
      const today = usage.value()?.data?.today;
      if (today) out.push({ key: "tokens", text: `${tokensText(today)} tokens${narrow ? "" : " today"}`, label: sentence(`${tokensText(today)} tokens today`) });
      else if (unsupported(usage.value())) out.push({ key: "tokens", text: narrow ? "Tokens N/A" : "Tokens today N/A", label: sentence("tokens today not available on this server") });
    }
    if (f.presence) {
      if (room()) {
        const k = caps.value()?.data;
        if (k) out.push(k.runner
          ? { key: "presence", text: k.runner.online ? "Runner online" : "Runner offline", dot: k.runner.online ? "success" : "neutral", label: sentence(`runner ${k.runner.online ? "online" : "offline"}`) }
          : { key: "presence", text: "No runner", dot: "neutral", label: sentence("no runner") });
      } else {
        const d = devices.value()?.data;
        if (d?.paired) out.push({ key: "presence", text: d.online ? "Web online" : "Web offline", dot: d.online ? "success" : "neutral", label: sentence(`web search computer ${d.online ? "online" : "offline"}`) });
      }
    }
    return out;
  };

  const content = (onClose: () => void, inDialog = false) => (
    <InspectorContent place={props.place} target={target()} tab={tab()} onClose={onClose}
      closeGlyph={inDialog || inWindowSheet() ? "close" : "minimize"}
      context={context} caps={caps} usage={usage} spaceUsage={spaceUsage} devices={devices} webChat={webChat}
      tasks={tasks} taskRunner={chat() ? chatRunnerView()?.runner : taskCaps.value()?.data?.runner}
      agentId={agentId()} onAgent={agentId.set} visible={floating() || sheet()} inDialog={inDialog}
      expand={!inDialog && floating() ? { on: expanded(), set: inspectorExpanded.set } : null} />
  );

  return (
    <>
      <If when={panel()} else={
        <InspectorStrip testID="inspector-strip" onPress={toggleInspector} tooltip={sentence("Show the inspector")}
          accessibilityLabel={`Show the inspector${stripFacts().length ? `: ${stripFacts().map(f => f.label).join(", ")}` : ""}`}>
          <If when={stripFacts().length > 0} else={<Label variant="caption">Inspector</Label>}>
            <Each of={stripFacts()} key={f => f.key}>
              {(f, i) => <StripFact testID={`inspector-fact:${f().key}`} text={f().text} dot={f().dot} attention={f().attention} separated={i() > 0} />}
            </Each>
          </If>
        </InspectorStrip>
      }>
        <InspectorFloat testID={inWindowSheet() ? "inspector-sheet" : "inspector"} accessibilityLabel={subjectLabel(target())}
          width={inWindowSheet() || expanded() ? "fill" : inspectorPanel.width()}
          handle={<If when={floating() && !expanded()}><ResizeHandle panel={inspectorPanel} edge="start" name="inspector" testID="resize-inspector" /></If>}>
          {content(minimizeInspector)}
        </InspectorFloat>
      </If>
      <Modal testID="inspector-sheet" title={subjectLabel(target())} size="form" open={modalSheet()} onClose={() => sheetOpen.set(false)}>
        <If when={modalSheet()}>{content(() => sheetOpen.set(false), true)}</If>
      </Modal>
    </>
  );
}

function usageConversation(t: InspectorTarget) {
  if (t.kind === "chat") return t.thread ? { scope: "chat_thread" as const, threadId: t.thread } : { scope: "chat" as const };
  return { scope: t.thread ? "thread" as const : "room" as const, spaceId: t.spaceId, roomId: t.roomId };
}

type Res<T> = ReturnType<typeof resource<T>>;

/** The panel's accessible name: "Inspector", then what it describes (the header row already shows it). */
function subjectLabel(t: InspectorTarget | null): string {
  const name = targetName(t);
  return name ? `Inspector, ${name}` : "Inspector";
}

/** What the inspector describes, in words: "Your Chat", "# lobby", "Thread in # lobby". */
function targetName(t: InspectorTarget | null): string | null {
  if (!t) return null;
  if (t.kind === "chat") return t.thread ? `Chat thread: ${activeChatThread()?.title ?? "untitled"}` : "Your Chat";
  const list = rooms();
  const room = list.find(r => r.id === t.roomId);
  const parent = list.find(r => r.id === room?.parentRoomId);
  if (!t.thread) return room ? `# ${room.name}` : null;
  return parent ? `Thread in # ${parent.name}` : room ? `Thread: ${room.name}` : "Thread";
}

function InspectorContent(props: {
  place: InspectorPlace;
  target: InspectorTarget | null;
  tab: InspectorTab | null;
  visible: boolean;
  onClose: () => void;
  closeGlyph: "minimize" | "close";
  inDialog: boolean;
  context: Res<ContextBreakdown>;
  caps: Res<SpaceCapabilities>;
  usage: Res<PersonalUsage>;
  spaceUsage: Res<SpaceUsage>;
  devices: Res<WebDevices>;
  webChat: Res<boolean | null>;
  tasks: ReturnType<typeof taskInspector>;
  taskRunner?: { name: string; platform: import("../../api/runnerPlatform").RunnerPlatform | null } | null;
  agentId: string | null;
  onAgent: (id: string | null) => void;
  /** Expand and Restore (a floating inspector only). */
  expand: { on: boolean; set: (on: boolean) => void } | null;
}) {
  const settingsOpen = inspectorSettingsOpen;
  cleanup(() => settingsOpen.set(false));
  let settingsButton: ViewRef | undefined;
  const tabs = () => visibleTabs(props.place).map(t => ({
    value: t.value, label: t.label, testID: `inspector-tab:${t.value}`,
    attention: t.value === "runs" && activeRuns() > 0 || t.value === "files" && !!props.target && unsavedFiles(props.target.kind === "room" ? props.target.spaceId : CHAT_SCOPE) > 0,
  }));
  const choose = (t: InspectorTab) => chooseTab(props.place, t);
  const room = () => props.target?.kind === "room" ? props.target : null;
  return (
    <Column grow>
      <InspectorHeader>
        <InspectorTabs accessibilityLabel="Inspector tabs" testID="inspector-tabs" tabs={tabs()} value={props.tab} onChange={choose} />
        <InspectorButton glyph="settings" testID="inspector-settings-open" accessibilityLabel="Choose what the inspector shows"
          tooltip={sentence("Choose tabs")} expanded={settingsOpen()} viewRef={n => { settingsButton = n; }} onPress={() => settingsOpen.set(!settingsOpen())} />
        <InspectorButton glyph={props.closeGlyph} testID={props.closeGlyph === "close" ? "inspector-sheet-close" : "inspector-minimize"}
          accessibilityLabel={props.closeGlyph === "close" ? "Close the inspector" : "Minimize the inspector"}
          tooltip={props.closeGlyph === "close" ? "Close" : "Minimize (Escape)"} onPress={props.onClose} />
      </InspectorHeader>
      <If when={settingsOpen()}>
        <AnchoredPopover anchor={settingsButton} placement="bottom" align="end" testID="inspector-settings"
          accessibilityLabel="What the inspector shows" onClose={() => settingsOpen.set(false)}>
          <InspectorSettings place={props.place} />
        </AnchoredPopover>
      </If>
      <If when={props.target} else={<InspectorNote title="Nothing to inspect" text="Open a conversation first." />}>
        {t => (
          <>
            <If when={props.tab === "context"}>
              <ContextTab target={t()} context={props.context.value()} caps={props.caps.value()} agentId={props.agentId}
                onAgent={props.onAgent} onRetry={props.context.refresh} onTools={() => choose("tools")} />
            </If>
            <If when={props.tab === "tools"}>
              <If when={room()} else={<ChatToolsTab webChat={props.webChat.value()} devices={props.devices.value()} />}>
                {r => <SpaceToolsTab target={r()} caps={props.caps.value()} onRetry={props.caps.refresh} onSaved={props.caps.set} />}
              </If>
            </If>
            <If when={props.tab === "web"}>
              <WebTab events={activeEvents()} covered={appSettingsOpen() || inspectorSettingsOpen()
                || !props.inDialog && modalOpen()} expand={props.expand} />
            </If>
            <If when={props.tab === "files" ? t() : null}>
              {f => <FilesTab target={f()} caps={props.caps.value()} expand={props.expand} />}
            </If>
            <If when={props.tab === "tasks" ? t() : null}>
              {r => <TasksTab target={r()} store={props.tasks} runner={props.taskRunner} visible={props.visible && !appSettingsOpen()}
                onLeave={props.closeGlyph === "close" ? props.onClose : undefined} />}
            </If>
            <If when={props.tab === "usage"}>
              <UsageTab target={t()} usage={props.usage.value()} spaceUsage={props.spaceUsage.value()} onRetry={props.usage.refresh} />
            </If>
            <If when={props.tab === "runs"}>
              <RunsTab target={t()} visible={props.visible && props.tab === "runs"} onLeave={props.closeGlyph === "close" ? props.onClose : undefined} />
            </If>
          </>
        )}
      </If>
    </Column>
  );
}

/** The checklist: which tabs this device shows, and the strip's facts. Saved on this device only. */
function InspectorSettings(props: { place: InspectorPlace }) {
  const config = inspectorConfig;
  const last = (tab: InspectorTab) => config().tabs[tab] && visibleTabs(props.place).every(t => t.value === tab);
  return (
    <Column pad={2} gap={3}>
      <Column gap={1}>
        <Label variant="strong" heading>Tabs</Label>
        <Each of={TABS.filter(t => t.places.includes(props.place) && tabOffered(t.value, props.place))} key={t => t.value}>
          {t => (
            <Checkbox testID={`inspector-tab-toggle:${t().value}`} label={t().label}
              hint={last(t().value) ? "Keep at least one tab" : undefined}
              checked={config().tabs[t().value]} disabled={last(t().value)}
              onChange={on => setTabShown(t().value, on, props.place)} />
          )}
        </Each>
      </Column>
      <Column gap={1}>
        <Label variant="strong" heading>{sentence("When minimized, show")}</Label>
        <Each of={STRIP_FACTS.filter(f => f.places.includes(props.place) && (f.value !== "tasks" || tabOffered("tasks", props.place)))} key={f => f.value}>
          {f => <Checkbox testID={`inspector-fact-toggle:${f().value}`} label={f().label} checked={config().facts[f().value]}
            onChange={on => setFactShown(f().value, on)} />}
        </Each>
      </Column>
      <Label variant="caption" color="muted">Saved on this device.</Label>
    </Column>
  );
}
