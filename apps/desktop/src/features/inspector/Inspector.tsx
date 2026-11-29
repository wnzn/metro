// The inspector: a panel that floats over the Chat or a Space conversation,
// docked right, without narrowing it. Tabs: Context, Tools, Web, Files
// (Spaces), Usage and Runs; a checklist in its header chooses which this
// device shows, and which facts the minimized strip shows (context used,
// active runs, tokens today, runner or web device online). It starts
// minimized. The header's toggle and mod+shift+b open and minimize it;
// Escape minimizes it. Windows too narrow to float it beside the
// conversation open it as a sheet instead.

import { cleanup, effect, keymap, signal, untracked } from "nsh";
import type { ViewRef } from "nsh";
import type { ContextBreakdown, PersonalUsage, SpaceCapabilities, SpaceUsage, WebDevices } from "../../api/inspector";
import { activeChatThread, activeEvents, isActiveRun, rooms, runs, watchRuns } from "../../store";
import { AnchoredPopover, Checkbox, Column, inspectorPanel, Label, Modal, modalOpen, PanelToggle, ResizeHandle, Row } from "../../ui";
import { sidePanelFits } from "../../ui/activity";
import { InspectorButton, InspectorFloat, InspectorHeader, InspectorNote, InspectorStrip, InspectorTabs, StripFact } from "../../ui/inspector";
import type { Tone } from "../../ui";
import { loadSpaceAccess } from "../meta/state";
import { ensureSpaceAgents } from "../space/agents";
import { contextPercent, ContextTab } from "./ContextTab";
import { FilesTab } from "./FilesTab";
import { activeRunCount, RunsTab } from "./RunsTab";
import {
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
} from "./state";
import type { InspectorPlace, InspectorTab, InspectorTarget } from "./state";
import { ChatToolsTab, SpaceToolsTab } from "./ToolsTab";
import { tokensText, UsageTab } from "./UsageTab";
import { WebTab } from "./WebTab";

/** The sheet is open (narrow windows only; it never opens by itself). */
const sheetOpen = signal(false);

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

/** The header's button for the inspector: it says how many runs are active, with a dot. */
export function InspectorToggle(props: { place: InspectorPlace }) {
  const active = () => activeRunCount(inspectorTarget());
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
  effect(() => {
    if (!floating() || modalOpen()) return;
    return keymap.bind("escape", () => inspectorPanel.collapse(), { when: "notEditing" });
  });
  const target = inspectorTarget;
  const tab = () => currentTab(props.place);
  const facts = () => inspectorConfig().facts;
  /** The strip shows while the panel doesn't float (under a sheet too: it is back as the sheet closes). */
  const strip = () => !floating();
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

  const context = resource<ContextBreakdown>({
    key: () => key() && (wants("context") || strip() && facts().context) ? `ctx:${key()}:${agentId() ?? ""}` : null,
    load: (c, s) => {
      const t = untracked(target)!;
      return t.kind === "chat" ? c.chatContext(t.thread, s) : c.roomContext(t.spaceId, t.roomId, untracked(agentId), s);
    },
    refreshMs: 30_000,
    changes: () => activeEvents().length,
  });
  const caps = resource<SpaceCapabilities>({
    key: () => { const r = room(); return r && (wants("tools") || wants("files") || wants("context") || strip() && facts().presence) ? `caps:${r.spaceId}` : null; },
    load: (c, s) => c.spaceCapabilities(untracked(room)!.spaceId, s),
    refreshMs: 30_000,
  });
  const usage = resource<PersonalUsage>({
    key: () => key() && (wants("usage") || strip() && facts().tokens) ? `usage:${key()}:${deviceTimeZone()}` : null,
    load: (c, s) => c.personalUsage(untracked(deviceTimeZone), usageConversation(untracked(target)!), s),
    refreshMs: 60_000,
    changes: () => runs().filter(isActiveRun).length,
  });
  const spaceUsage = resource<SpaceUsage>({
    key: () => { const r = room(); return r?.owner && wants("usage") ? `space-usage:${r.spaceId}` : null; },
    load: (c, s) => c.spaceUsage(untracked(room)!.spaceId, s),
    refreshMs: 60_000,
  });
  const devices = resource<WebDevices>({
    key: () => chat() && (wants("tools") || strip() && facts().presence) ? "web-devices" : null,
    load: (c, s) => c.webDevices(s),
    refreshMs: 30_000,
  });
  const webChat = resource<boolean | null>({
    key: () => chat() && wants("tools") ? "web-chat" : null,
    load: c => c.webSearchChatPref(),
  });
  effect(() => { if (chat() && wants("tools")) untracked(() => void loadSpaceAccess()); });
  effect(() => {
    const r = room();
    if (r && wants("context")) untracked(() => void ensureSpaceAgents(r.spaceId).catch(() => {}));
  });
  // A Space's runs list is read only while its Runs tab shows (the Chat reads it anyway).
  effect(() => {
    if (!room() || !wants("runs")) return;
    return untracked(watchRuns);
  });

  const stripFacts = () => {
    const f = facts();
    const out: { key: string; text: string; dot?: Tone; attention?: boolean; label: string }[] = [];
    if (f.context) {
      const c = context.value()?.data;
      const p = c ? contextPercent(c) : null;
      out.push({ key: "context", text: p === null ? "Context –" : `Context ${p}%`, label: p === null ? "context not known" : `context ${p}% used` });
    }
    if (f.runs) {
      const n = activeRunCount(target());
      out.push({ key: "runs", text: n ? `${n} running` : "No runs", attention: n > 0, label: n ? `${n} active ${n === 1 ? "run" : "runs"}` : "no active runs" });
    }
    if (f.tokens) {
      const today = usage.value()?.data?.today;
      out.push({ key: "tokens", text: today ? `${tokensText(today)} today` : "– today", label: today ? `${tokensText(today)} tokens today` : "tokens today not known" });
    }
    if (f.presence) {
      if (room()) {
        const k = caps.value()?.data;
        if (k) out.push(k.runner
          ? { key: "presence", text: "Runner", dot: k.runner.online ? "success" : "neutral", label: `runner ${k.runner.online ? "online" : "offline"}` }
          : { key: "presence", text: "No runner", dot: "neutral", label: "no runner" });
      } else {
        const d = devices.value()?.data;
        if (d?.paired) out.push({ key: "presence", text: "Web", dot: d.online ? "success" : "neutral", label: `web search computer ${d.online ? "online" : "offline"}` });
      }
    }
    return out;
  };

  const content = (onClose: () => void, closeGlyph: "minimize" | "close") => (
    <InspectorContent place={props.place} target={target()} tab={tab()} onClose={onClose} closeGlyph={closeGlyph}
      context={context} caps={caps} usage={usage} spaceUsage={spaceUsage} devices={devices} webChat={webChat}
      agentId={agentId()} onAgent={agentId.set} visible={floating() || sheet()} />
  );

  return (
    <>
      <If when={floating()} else={
        <InspectorStrip testID="inspector-strip" onPress={toggleInspector} tooltip="Show the inspector"
          accessibilityLabel={`Show the inspector${stripFacts().length ? `: ${stripFacts().map(f => f.label).join(", ")}` : ""}`}>
          <If when={stripFacts().length > 0} else={<Label variant="caption">Inspector</Label>}>
            <Each of={stripFacts()} key={f => f.key}>
              {f => <StripFact testID={`inspector-fact:${f().key}`} text={f().text} dot={f().dot} attention={f().attention} />}
            </Each>
          </If>
        </InspectorStrip>
      }>
        <InspectorFloat testID="inspector" accessibilityLabel="Inspector" width={inspectorPanel.width()}
          handle={<ResizeHandle panel={inspectorPanel} edge="start" name="inspector" testID="resize-inspector" />}>
          {content(() => inspectorPanel.collapse(), "minimize")}
        </InspectorFloat>
      </If>
      <Modal testID="inspector-sheet" title="Inspector" size="form" open={sheet()} onClose={() => sheetOpen.set(false)}>
        <If when={sheet()}>{content(() => sheetOpen.set(false), "close")}</If>
      </Modal>
    </>
  );
}

function usageConversation(t: InspectorTarget) {
  if (t.kind === "chat") return t.thread ? { scope: "chat_thread" as const, threadId: t.thread } : { scope: "chat" as const };
  return { scope: t.thread ? "thread" as const : "room" as const, spaceId: t.spaceId, roomId: t.roomId };
}

type Res<T> = ReturnType<typeof resource<T>>;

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
  context: Res<ContextBreakdown>;
  caps: Res<SpaceCapabilities>;
  usage: Res<PersonalUsage>;
  spaceUsage: Res<SpaceUsage>;
  devices: Res<WebDevices>;
  webChat: Res<boolean | null>;
  agentId: string | null;
  onAgent: (id: string | null) => void;
}) {
  const settingsOpen = signal(false);
  let settingsButton: ViewRef | undefined;
  const tabs = () => visibleTabs(props.place).map(t => ({
    value: t.value, label: t.label, testID: `inspector-tab:${t.value}`,
    attention: t.value === "runs" && activeRunCount(props.target) > 0,
  }));
  const choose = (t: InspectorTab) => chooseTab(props.place, t);
  const room = () => props.target?.kind === "room" ? props.target : null;
  return (
    <Column grow>
      <InspectorHeader>
        <InspectorTabs accessibilityLabel="Inspector tabs" testID="inspector-tabs" tabs={tabs()} value={props.tab} onChange={choose} />
        <InspectorButton glyph="settings" testID="inspector-settings-open" accessibilityLabel="Choose what the inspector shows"
          tooltip="Choose tabs" expanded={settingsOpen()} viewRef={n => { settingsButton = n; }} onPress={() => settingsOpen.set(!settingsOpen())} />
        <InspectorButton glyph={props.closeGlyph} testID={props.closeGlyph === "close" ? "inspector-sheet-close" : "inspector-minimize"}
          accessibilityLabel={props.closeGlyph === "close" ? "Close the inspector" : "Minimize the inspector"}
          tooltip={props.closeGlyph === "close" ? "Close" : "Minimize (Escape)"} onPress={props.onClose} />
      </InspectorHeader>
      <If when={targetName(props.target)}>
        {name => <Row padX={3} padY={1}><Label variant="caption" color="muted" lines={1} testID="inspector-subject">{name()}</Label></Row>}
      </If>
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
              <WebTab conversation={targetKey(t()) ?? ""} events={activeEvents()} />
            </If>
            <If when={props.tab === "files" ? room() : null}>
              {r => <FilesTab target={r()} caps={props.caps.value()} />}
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
        <Each of={[...TABS]} key={t => t.value}>
          {t => (
            <Checkbox testID={`inspector-tab-toggle:${t().value}`} label={t().label}
              hint={last(t().value) ? "Keep at least one tab" : t().places.includes("chat") ? undefined : "In Spaces only"}
              checked={config().tabs[t().value]} disabled={last(t().value)}
              onChange={on => setTabShown(t().value, on, props.place)} />
          )}
        </Each>
      </Column>
      <Column gap={1}>
        <Label variant="strong" heading>When minimized, show</Label>
        <Each of={[...STRIP_FACTS]} key={f => f.value}>
          {f => <Checkbox testID={`inspector-fact-toggle:${f().value}`} label={f().label} checked={config().facts[f().value]}
            onChange={on => setFactShown(f().value, on)} />}
        </Each>
      </Column>
      <Label variant="caption" color="muted">Saved on this device.</Label>
    </Column>
  );
}
