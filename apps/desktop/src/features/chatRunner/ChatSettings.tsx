// Settings → Chat: the workspace of your personal Chat. One runner (your own,
// or an organization's); attaching it is an explicit press, and the Chat then
// works at once in its own default folder on it. Choosing another folder is
// optional (Use Default goes back). Then which tools the Chat's
// agent may use, and the runner's MCP servers and skills. Commands (and
// background tasks) wait for your approval in Chat, where the shell mode asks.
// Everything here is yours alone: no admin or runner owner can change it.
// Reads happen when the page opens and after each action, never on a timer.

import { computed, effect, signal } from "nsh";
import type { ViewRef } from "nsh";
import type { BrowserPrefs } from "../../api/browser";
import { loadErrorText } from "../../api/client";
import type { RegisteredRunner } from "../../api/client";
import { DESKTOP_ONLY, isWebApp } from "../../platform";
import { settingsAccountScope } from "../../settings";
import { apiClient, connectedTo, me, openSettings, settingsExtensionAvailable } from "../../store";
import { Action, Badge, Banner, Column, Label, PageHeader, ProblemNote, Row, SettingRow, SettingsGroup, SettingsPageLayout, SettingsStack, Toggle, ConfirmInline } from "../../ui";
import { createWebSearchChatPref } from "../../webSearch";
import { browserPolicyChanging } from "../inspector/browserHost";
import { MetaSettingsGroups } from "../meta/MetaSettings";
import { runnerPlatformLabel } from "../runnerPlatformLabel";
import { FolderDialog } from "../space/FolderDialog";
import { createFolderController, folderRowModel } from "../space/folderState";
import {
  BACKGROUND_TASKS_NOTE, BUILTIN_ATTACH_NOTE, DEFAULT_FOLDER_NOTE, DOCKER_NOTE, RISK_NOTE, USE_DEFAULT_EFFECT, attachRunner, busy, caps, capsError, chatRunnerError, chatRunnerKnown,
  detachRunner, folderChanged, folderViewOf, loadChatSettings, orderedTools, problem, runnerCandidates, setCapability, setProjectInstructions, setProjectSkill, setTool,
  shellModeText, toolAbout, toolLabel, toolReason, workspace,
} from "./chatSettingsState";
import { chatRunnerView } from "./state";
import { ProjectSettingsGroup } from "../project/ProjectSettings";
import { sentence } from "../../ui/titleCase";

/** A line under a row, wrapping inside the group (a long reason never clips). */
function Note(props: { text: string; tone?: "warning" | "muted"; testID?: string }) {
  return (
    <Column padX={4} padY={2} testID={props.testID}>
      <Label variant="caption" color={props.tone ?? "muted"}>{props.text}</Label>
    </Column>
  );
}

const ENDS = "Live background tasks end, and the folder choice is removed.";

export function ChatSettings() {
  void loadChatSettings();
  const folder = createFolderController(() => apiClient()!.chatFolderRoutes(), () => folderChanged());
  const targets = computed(() => {
    const server = connectedTo();
    const account = me();
    return server && account ? [{ server, account }] : [];
  });
  return (
    <SettingsPageLayout testID="chat-settings" footer={problem() ? <Banner variant="inline" tone="danger" testID="chat-error" message={problem()!} /> : undefined}>
      <SettingsStack>
        <PageHeader title="Personal Chat" scope={settingsAccountScope()}
          subtitle="Your personal Chat's Spaces access, web and browser opt-ins, and workspace." />
        <MetaSettingsGroups />
        <Each of={targets()} key={(t) => JSON.stringify([t.server, t.account])}>
          {(t) => <ChatWebBrowserOptIns server={t().server} account={t().account} />}
        </Each>
        <Banner variant="inline" tone="warning" testID="chat-risk" message={RISK_NOTE} />
        <If when={chatRunnerView()} else={<Loading />}>
          {() => (
            <>
              <WorkspaceGroup folder={folder} />
              <ToolsGroup />
              <CapabilitiesGroup />
              <ProjectGroup />
            </>
          )}
        </If>
      </SettingsStack>
    </SettingsPageLayout>
  );
}

function ChatWebBrowserOptIns(props: { server: string; account: string }) {
  const web = createWebSearchChatPref(props.server, props.account);
  const webSetting = () => { const pref = web.chat(); return pref.phase === "ready" ? pref : null; };
  const browserPrefs = signal<BrowserPrefs | null>(null);
  const browserBusy = signal(false);
  const browserError = signal<string | null>(null);
  const loadBrowser = async () => {
    const c = apiClient();
    if (!c) return;
    browserError.set(null);
    try { browserPrefs.set(await c.browserPrefs()); }
    catch (e) { browserError.set(loadErrorText(e, "the agent browser")); }
  };
  const setBrowserChat = async (personalChat: boolean) => {
    const c = apiClient();
    if (!c || browserBusy()) return;
    browserBusy.set(true);
    browserError.set(null);
    browserPolicyChanging(true);
    let saved: BrowserPrefs | undefined;
    try { saved = await c.setBrowserPrefs({ personalChat }); browserPrefs.set(saved); }
    catch { browserError.set("Couldn't save that. Try again."); }
    finally { browserPolicyChanging(false, saved); browserBusy.set(false); }
  };
  void loadBrowser();
  return (
    <SettingsGroup title="Web and Browser" testID="chat-web-browser"
      description="Control whether your personal Chat agent can use web search and the agent browser.">
      <SettingRow label="Allow Web Search in Personal Chat"
        description="Off by default. Lets your Chat agent search and read pages through your online web devices. It doesn't change the computer switch or Space permissions.">
        <If when={webSetting()} else={<Badge label={web.chat().phase === "loading" ? "Loading" : "Unavailable"} tone="neutral" />}>
          {(pref) => <Toggle label="Allow Web Search in Personal Chat" testID="websearch-chat-opt-in"
            checked={pref().enabled} disabled={web.chatBusy()} onChange={(on) => void web.setChat(on)} />}
        </If>
      </SettingRow>
      <If when={web.chat().phase === "unsupported"}>
        <ProblemNote flush tone="warning" text="This Metro server doesn't support web search in personal Chat yet." testID="websearch-chat-unsupported" />
      </If>
      <If when={web.chat().phase === "error"}>
        <Column padX={4} padY={2}>
          <Banner variant="inline" tone="danger" testID="websearch-chat-error"
            title={web.chatError() ? undefined : sentence("Couldn't load the web search setting")}
            message={web.chatError() ?? "Metro couldn't read this setting from the server."}
            action={<Action compact label="Try Again" testID="websearch-chat-reload" onPress={() => void web.readChat()} />} />
        </Column>
      </If>
      <SettingRow label="Allow the Browser in Personal Chat"
        description="On by default. The Chat agent follows your Agent Browser policy.">
        <If when={browserPrefs()} else={
          <If when={browserError()} else={<Badge label="Loading" tone="neutral" />}>
            <Badge label="Unavailable" tone="neutral" />
          </If>
        }>
          {(p) => <Toggle label="Allow the Browser in Personal Chat" testID="browser-chat-opt-in"
            checked={p().personalChat} disabled={browserBusy()} onChange={(on) => void setBrowserChat(on)} />}
        </If>
      </SettingRow>
      <If when={browserError()}>
        {(m) => <Column padX={4} padY={2}>
          <Banner variant="inline" tone="danger" testID="browser-chat-error"
            title={browserPrefs() ? undefined : sentence("Couldn't load browser settings")} message={m()}
            action={<Action compact label="Try Again" onPress={() => void loadBrowser()} />} />
        </Column>}
      </If>
      <Row padX={4} padY={2} gap={2} wrap>
        <If when={settingsExtensionAvailable("websearch")}>
          <Action variant="ghost" label="Open Web Search" testID="chat-open-websearch" onPress={() => openSettings("websearch")} />
        </If>
        <Action variant="ghost" label="Open Agent Browser" testID="chat-open-browser" onPress={() => openSettings("browser")} />
      </Row>
    </SettingsGroup>
  );
}

function Loading() {
  return (
    <If when={chatRunnerKnown() ? null : chatRunnerError()} else={<Badge label="Loading" tone="neutral" testID="chat-loading" />}>
      {(text) => <Banner variant="inline" tone="danger" testID="chat-load-error" title={sentence("Couldn't load your Chat's workspace")}
        message={loadErrorText(text(), "Chat runners")}
        action={<Action compact label="Try Again" testID="chat-reload" onPress={() => void loadChatSettings()} />} />}
    </If>
  );
}

// ---------------------------------------------------------------- workspace

function WorkspaceGroup(props: { folder: ReturnType<typeof createFolderController> }) {
  const view = () => chatRunnerView()!;
  const attached = () => view().runner;
  const builtIn = () => runnerCandidates().find((r) => r.builtIn) ?? null;
  // With no runner on the Chat, this computer's own runner is the first, primary choice; the others follow.
  const prompt = () => (attached() ? null : builtIn());
  const others = () => runnerCandidates().filter((r) => r.id !== attached()?.id && r.id !== prompt()?.id);
  const hasBuiltIn = () => builtIn() !== null;
  const locked = () => !!busy();
  return (
    <SettingsGroup title="Workspace" testID="chat-workspace"
      description="The runner is the computer whose files and commands your Chat's agent uses. It must be your own runner or your organization's.">
      <If when={attached()} else={
        <SettingRow label="Runner" description="No runner attached" testID="chat-no-runner" />
      }>
        {(r) => <AttachedRunner runner={r()} locked={locked()} />}
      </If>
      <If when={prompt()}>
        {(r) => <BuiltInPrompt runner={r()} locked={locked()} />}
      </If>
      <If when={attached()}>
        <FolderRow folder={props.folder} locked={locked()} />
      </If>
      <Each of={others()} key={(r) => r.id}>
        {(r) => <Candidate runner={r()} replaces={!!attached()} locked={locked()} />}
      </Each>
      <If when={others().length === 0 && !attached() && !prompt()}>
        <SettingRow label="Runners You Can Attach" testID="chat-no-candidates"
          description="You have no runner yet. Add one in Settings, then attach it here." >
          <Action label="Open Runners" testID="chat-open-runners" variant="secondary" compact onPress={() => openSettings("runners")} />
        </SettingRow>
      </If>
      <If when={!hasBuiltIn()}>
        <SettingRow label="This Computer's Runner" testID="chat-builtin"
          description={isWebApp() ? `${DESKTOP_ONLY}. The built-in runner belongs to the Metro desktop app.`
            : "The built-in runner isn't set up on this computer. Set it up in Settings, then attach it here. Metro never sets it up for you."}>
          <If when={!isWebApp()}>
            <Action label="Open Runners" testID="chat-builtin-open" variant="secondary" compact onPress={() => openSettings("runners")} />
          </If>
        </SettingRow>
      </If>
    </SettingsGroup>
  );
}

/** This computer's built-in runner, offered first while the Chat has none: one clear press attaches it. */
function BuiltInPrompt(props: { runner: RegisteredRunner; locked: boolean }) {
  const r = () => props.runner;
  return (
    <SettingRow label="This Computer's Runner" stacked testID="chat-builtin-prompt" description={BUILTIN_ATTACH_NOTE}>
      <Row gap={2} wrap align="center">
        <Badge label="Built-In" tone="neutral" variant="outline" />
        <Badge label={r().presence?.online ? "Online" : "Offline"} tone={r().presence?.online ? "success" : "neutral"} />
        <Action label="Attach This Computer's Runner" testID={`chat-attach:${r().id}`} variant="primary" disabled={props.locked}
          busy={busy() === `attach:${r().id}`} busyLabel="Attaching…" onPress={() => void attachRunner(r().id, false)} />
      </Row>
    </SettingRow>
  );
}

function AttachedRunner(props: { runner: NonNullable<ReturnType<typeof chatRunnerView>>["runner"] & {}; locked: boolean }) {
  let opener: ViewRef | undefined;
  const confirming = signal(false);
  const r = () => props.runner;
  return (
    <SettingRow label={r().name} stacked testID="chat-runner"
      description={runnerPlatformLabel(r().platform)}>
      <Row gap={2} wrap align="center">
        <Badge label={r().visibility === "organization" ? "Organization" : "Personal"} tone="neutral" variant="outline" testID="chat-runner-owner" />
        <If when={r().builtIn}><Badge label="Built-In" tone="neutral" variant="outline" testID="chat-runner-builtin" /></If>
        <Badge label={r().online ? "Online" : "Offline"} tone={r().online ? "success" : "neutral"} testID="chat-runner-online" />
        <Action label="Detach" testID="chat-detach" variant="secondary" compact disabled={props.locked}
          viewRef={(node) => { opener = node; }} onPress={() => confirming.set(true)} />
      </Row>
      <ConfirmInline testID="chat-detach" confirmLabel="Detach" busyLabel="Detaching…" open={confirming()} onOpenChange={confirming.set}
        returnFocus={() => opener} busy={busy() === "detach"} disabled={props.locked} variant="destructive"
        message={`Your Chat loses this runner. ${ENDS}`} scopeKey={chatRunnerView()?.assignmentRevision ?? ""}
        onConfirm={() => { confirming.set(false); void detachRunner(); }} />
    </SettingRow>
  );
}

function Candidate(props: { runner: RegisteredRunner; replaces: boolean; locked: boolean }) {
  let opener: ViewRef | undefined;
  const confirming = signal(false);
  const r = () => props.runner;
  const id = (name: string) => `chat-attach:${r().id}${name}`;
  const org = () => r().visibility === "organization";
  return (
    <SettingRow label={r().name} stacked testID={`chat-candidate:${r().id}`}
      description={[runnerPlatformLabel(r().platform), org() ? "An organization runner: its operator can see what your Chat does there." : null].filter(Boolean).join(" ")}>
      <Row gap={2} wrap align="center">
        <Badge label={org() ? "Organization" : "Personal"} tone="neutral" variant="outline" />
        <If when={r().builtIn}><Badge label="Built-In" tone="neutral" variant="outline" /></If>
        <Badge label={r().presence?.online ? "Online" : "Offline"} tone={r().presence?.online ? "success" : "neutral"} />
        <If when={props.replaces} else={
          <Action label="Attach" testID={id("")} variant="primary" compact disabled={props.locked}
            busy={busy() === `attach:${r().id}`} busyLabel="Attaching…" onPress={() => void attachRunner(r().id, false)} />
        }>
          <Action label="Replace" testID={id("")} variant="secondary" compact disabled={props.locked}
            viewRef={(node) => { opener = node; }} onPress={() => confirming.set(true)} />
        </If>
      </Row>
      <If when={props.replaces}>
        <ConfirmInline testID={id("-replace")} confirmLabel="Replace" busyLabel="Replacing…" open={confirming()} onOpenChange={confirming.set}
          returnFocus={() => opener} busy={busy() === `attach:${r().id}`} disabled={props.locked} variant="destructive"
          message={`Your Chat uses ${r().name} instead of its current runner. ${ENDS}`} scopeKey={chatRunnerView()?.assignmentRevision ?? ""}
          onConfirm={() => { confirming.set(false); void attachRunner(r().id, true); }} />
      </If>
    </SettingRow>
  );
}

function FolderRow(props: { folder: ReturnType<typeof createFolderController>; locked: boolean }) {
  const c = props.folder;
  const model = () => folderRowModel(folderViewOf(chatRunnerView()), true, true);
  const m = () => model()!;
  const isDefault = () => chatRunnerView()?.folder.kind === "default";
  const refused = signal<string | null>(null);
  const confirming = signal(false);
  let opener: ViewRef | undefined;
  // Use Default names the revision this page last read, so it always matches what the row shows.
  effect(() => { c.view.set(folderViewOf(chatRunnerView())); });
  const busy_ = () => props.locked || c.dialog() || c.clearing();
  const note = () => {
    const v = chatRunnerView();
    if (!v || m().updateRequired || m().problem) return null;
    if (v.workspace.state === "waiting_for_runner") return v.workspace.reason ?? "Waiting for the runner to report.";
    return null;
  };
  return (
    <If when={model() !== null}>
      <>
        <SettingRow label="Folder" stacked testID="chat-folder"
          description="The folder on the runner's computer where your Chat's agent works.">
          <Column gap={1}>
            <If when={!m().updateRequired}>
              <Label variant="strong" testID="chat-folder-summary">{isDefault() ? "Default Folder" : m().summary}</Label>
            </If>
            <If when={isDefault() && !m().updateRequired}>
              <Label variant="caption" color="muted" testID="chat-folder-default-note">{DEFAULT_FOLDER_NOTE}</Label>
            </If>
            <If when={m().path}>{(path) => <Label variant="mono" lines={2} testID="chat-folder-path">{path()}</Label>}</If>
            <If when={m().problem}>
              {(text) => <Label variant="caption" color="danger" testID="chat-folder-problem">{`Your Chat's tools are off until this is fixed: ${text()} Metro doesn't fall back to another folder.`}</Label>}
            </If>
            <If when={m().updateRequired}>
              <Label variant="caption" color="danger" testID="chat-folder-update">Update this runner to serve your Chat.</Label>
            </If>
            <If when={note()}>{(text) => <Label variant="caption" color="muted" testID="chat-folder-note">{text()}</Label>}</If>
            <If when={refused()}>{(text) => <Label variant="caption" color="danger" testID="chat-folder-default-error">{text()}</Label>}</If>
          </Column>
          <Row gap={2} wrap align="center">
            <Action label="Change Folder…" testID="chat-folder-change" variant="secondary" compact
              disabled={!m().canChange || busy_()} accessibilityLabel="Change the folder for your Chat"
              onPress={() => { refused.set(null); void c.open(); }} />
            <If when={m().offerUseDefault}>
              <Action label="Use Default" testID="chat-folder-default" variant="secondary" compact
                disabled={!m().canUseDefault || busy_()} accessibilityLabel="Use the default folder for your Chat"
                viewRef={(node) => { opener = node; }} onPress={() => { refused.set(null); confirming.set(true); }} />
            </If>
          </Row>
          <If when={m().canUseDefault}>
            <ConfirmInline testID="chat-folder-default" confirmLabel="Use Default" busyLabel="Resetting…"
              open={confirming()} onOpenChange={confirming.set} returnFocus={() => opener} busy={c.clearing()} disabled={busy_()} variant="primary"
              message={`Your Chat goes back to its default folder. ${USE_DEFAULT_EFFECT}`} scopeKey={chatRunnerView()?.assignmentRevision ?? ""}
              onConfirm={() => { confirming.set(false); void c.useDefault().then((text) => refused.set(text)); }} />
          </If>
          <If when={c.viewError()}>{(text) => <Label variant="caption" color="danger" testID="chat-folder-error">{text()}</Label>}</If>
        </SettingRow>
        <FolderDialog controller={c} subject="your Chat" testID="chat-folder-dialog" />
      </>
    </If>
  );
}

// ---------------------------------------------------------------- tools

function ToolsGroup() {
  const w = () => workspace();
  return (
    <If when={w()}>
      {(ws) => (
        <SettingsGroup title="Tools" testID="chat-tools"
          description="What your Chat's agent may use on the runner. A switch can be on and still unavailable; the reason is shown under it.">
          <Each of={orderedTools(ws())} key={(t) => t.id}>
            {(t) => (
              <>
                <SettingRow label={toolLabel(t())} description={toolAbout(t())} testID={`chat-tool:${t().id}`}>
                  <Toggle label={toolLabel(t())} testID={`chat-tool-toggle:${t().id}`} checked={t().enabled}
                    disabled={!!busy()} onChange={(on) => void setTool(t().id, on)} />
                </SettingRow>
                <If when={toolReason(ws(), t())}>
                  {(why) => <Note tone="warning" text={why()} testID={`chat-tool-reason:${t().id}`} />}
                </If>
                <If when={t().id === "workspace.shell" ? ws().shell : null}>
                  {(shell) => (
                    <Note testID="chat-shell-mode"
                      text={`${shell().runnerName ? `${shell().runnerName}: ` : ""}${shellModeText(shell().mode)} You approve commands in Chat.`} />
                  )}
                </If>
                <If when={t().id === "workspace.tasks" && ws().sandbox?.docker === true}>
                  <Note tone="warning" testID="chat-docker-note" text={DOCKER_NOTE} />
                </If>
              </>
            )}
          </Each>
        </SettingsGroup>
      )}
    </If>
  );
}

// ---------------------------------------------------------------- project instructions and skills

function ProjectGroup() {
  return (
    <If when={chatRunnerView()?.runner ?? null}>
      <ProjectSettingsGroup where="chat" canManage busy={!!busy()}
        project={caps() ? caps()!.project : undefined}
        loadError={capsError()} onRetry={() => void loadChatSettings()}
        onInstructions={(on) => void setProjectInstructions(on)} onSkill={(name, on) => void setProjectSkill(name, on)} />
    </If>
  );
}

// ---------------------------------------------------------------- MCP servers and skills

function CapabilitiesGroup() {
  return (
    <If when={chatRunnerView()?.runner ?? null}>
      <SettingsGroup title="MCP Servers and Skills" testID="chat-capabilities"
        description="What the runner offers your Chat. Each is on unless you turn it off here; the runner's own setup decides what exists.">
        <If when={caps()} else={
          <If when={capsError()} else={<SettingRow label="Reading the Runner" description="Loading its MCP servers and skills." />}>
            {(text) => <Column padX={4} padY={2}>
              <Banner variant="inline" tone="danger" testID="chat-caps-error" title={sentence("Couldn't load MCP servers and skills")} message={text()}
                action={<Action compact label="Try Again" onPress={() => void loadChatSettings()} />} />
            </Column>}
          </If>
        }>
          {(k) => (
            <>
              <If when={k().configError}>
                {(text) => <Note tone="warning" text={`The runner's config file can't be used, so its MCP servers and skills are off: ${text()}`} testID="chat-caps-config" />}
              </If>
              <If when={!k().mcp.available ? k().mcp.reason : null}>
                {(why) => <Note text={why()} testID="chat-mcp-unavailable" />}
              </If>
              <Each of={k().mcpServers} key={(s) => s.name}>
                {(s) => (
                  <SettingRow label={s().name} testID={`chat-mcp:${s().name}`}
                    description={`MCP server · ${s().toolCount === 1 ? "1 tool" : `${s().toolCount} tools`}${s().reason ? ` · ${s().reason}` : ""}`}>
                    <Toggle label={`Use ${s().name}`} testID={`chat-mcp-toggle:${s().name}`} checked={s().enabled} disabled={!!busy()}
                      onChange={(on) => void setCapability("mcp_servers", s().name, on)} />
                  </SettingRow>
                )}
              </Each>
              <Each of={k().skills} key={(s) => s.name}>
                {(s) => (
                  <SettingRow label={s().name} testID={`chat-skill:${s().name}`} description={`Skill · ${s().description}`}>
                    <Toggle label={`Use the ${s().name} Skill`} testID={`chat-skill-toggle:${s().name}`} checked={s().enabled} disabled={!!busy()}
                      onChange={(on) => void setCapability("skills", s().name, on)} />
                  </SettingRow>
                )}
              </Each>
              <If when={k().mcpServers.length === 0 && k().skills.length === 0 && !k().configError}>
                <SettingRow label="Nothing Offered" description="This runner has no MCP servers or skills set up." testID="chat-caps-empty" />
              </If>
            </>
          )}
        </If>
      </SettingsGroup>
    </If>
  );
}

export { BACKGROUND_TASKS_NOTE };
