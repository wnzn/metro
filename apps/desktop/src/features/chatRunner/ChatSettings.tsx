// Settings → Chat: the workspace of your personal Chat. One runner (your own,
// or an organization's) and one folder on it, which you choose; no default
// folder exists, so tools stay off until you do. Then which tools the Chat's
// agent may use, and the runner's MCP servers and skills. Commands (and
// background tasks) wait for your approval in Chat, where the shell mode asks.
// Everything here is yours alone: no admin or runner owner can change it.
// Reads happen when the page opens and after each action, never on a timer.

import { signal } from "nsh";
import type { ViewRef } from "nsh";
import type { RegisteredRunner } from "../../api/client";
import { DESKTOP_ONLY, isWebApp } from "../../platform";
import { apiClient, openSettings } from "../../store";
import { Action, Badge, Banner, Column, Label, PageHeader, ProblemNote, Row, SettingRow, SettingsGroup, SettingsPageLayout, SettingsStack, Toggle, ConfirmInline } from "../../ui";
import { runnerPlatformLabel } from "../runnerPlatformLabel";
import { FolderDialog } from "../space/FolderDialog";
import { createFolderController, folderRowModel } from "../space/folderState";
import {
  BACKGROUND_TASKS_NOTE, DOCKER_NOTE, NEEDS_FOLDER, RISK_NOTE, attachRunner, busy, caps, capsError, chatRunnerError, chatRunnerKnown,
  detachRunner, folderChanged, folderViewOf, loadChatSettings, orderedTools, problem, runnerCandidates, setCapability, setTool,
  shellModeText, toolAbout, toolLabel, toolReason, workspace,
} from "./chatSettingsState";
import { chatRunnerView } from "./state";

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
  return (
    <SettingsPageLayout testID="chat-settings" footer={problem() ? <Banner variant="inline" tone="danger" testID="chat-error" message={problem()!} /> : undefined}>
      <SettingsStack>
        <PageHeader title="Chat" subtitle="The computer and folder your personal Chat's agent works in." />
        <Banner variant="inline" tone="warning" testID="chat-risk" message={RISK_NOTE} />
        <If when={chatRunnerView()} else={<Loading />}>
          {() => (
            <>
              <WorkspaceGroup folder={folder} />
              <ToolsGroup />
              <CapabilitiesGroup />
            </>
          )}
        </If>
      </SettingsStack>
    </SettingsPageLayout>
  );
}

function Loading() {
  return (
    <If when={chatRunnerKnown() ? null : chatRunnerError()} else={<Badge label="Loading" tone="neutral" testID="chat-loading" />}>
      {(text) => <ProblemNote flush text={`Couldn't read your Chat's workspace. ${text()}`} testID="chat-load-error"
        action={<Action label="Try Again" testID="chat-reload" onPress={() => void loadChatSettings()} />} />}
    </If>
  );
}

// ---------------------------------------------------------------- workspace

function WorkspaceGroup(props: { folder: ReturnType<typeof createFolderController> }) {
  const view = () => chatRunnerView()!;
  const attached = () => view().runner;
  const others = () => runnerCandidates().filter((r) => r.id !== attached()?.id);
  const hasBuiltIn = () => runnerCandidates().some((r) => r.builtIn);
  const locked = () => !!busy();
  return (
    <SettingsGroup title="Workspace" testID="chat-workspace"
      description="The runner is the computer whose files and commands your Chat's agent uses. It must be your own runner or your organization's.">
      <If when={attached()} else={
        <SettingRow label="Runner" description="No runner attached" testID="chat-no-runner" />
      }>
        {(r) => <AttachedRunner runner={r()} locked={locked()} />}
      </If>
      <If when={attached()}>
        <FolderRow folder={props.folder} locked={locked()} />
      </If>
      <Each of={others()} key={(r) => r.id}>
        {(r) => <Candidate runner={r()} replaces={!!attached()} locked={locked()} />}
      </Each>
      <If when={others().length === 0 && !attached()}>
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

function AttachedRunner(props: { runner: NonNullable<ReturnType<typeof chatRunnerView>>["runner"] & {}; locked: boolean }) {
  let opener: ViewRef | undefined;
  const confirming = signal(false);
  const r = () => props.runner;
  return (
    <SettingRow label={r().name} stacked testID="chat-runner"
      description={runnerPlatformLabel(r().platform)}>
      <Row gap={2} wrap align="center">
        <Badge label={r().visibility === "organization" ? "Organization" : "Personal"} tone="neutral" variant="outline" testID="chat-runner-owner" />
        <If when={r().builtIn}><Badge label="Built-in" tone="neutral" variant="outline" testID="chat-runner-builtin" /></If>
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
        <If when={r().builtIn}><Badge label="Built-in" tone="neutral" variant="outline" /></If>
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
  const model = () => folderRowModel(folderViewOf(chatRunnerView()), true, false);
  const m = () => model()!;
  const none = () => chatRunnerView()?.folder.kind === "none";
  const note = () => {
    const v = chatRunnerView();
    if (!v || m().updateRequired || m().problem) return null;
    if (none()) return `${NEEDS_FOLDER}. The tools stay off until you do.`;
    if (v.workspace.state === "waiting_for_runner") return v.workspace.reason ?? "Waiting for the runner to report.";
    return null;
  };
  return (
    <If when={model() !== null}>
      <SettingRow label="Folder" stacked testID="chat-folder"
        description="The folder on the runner's computer where your Chat's agent works. A Chat has no default folder.">
        <Column gap={1}>
          <Label variant="strong" testID="chat-folder-summary">{none() ? "Not chosen" : m().summary}</Label>
          <If when={m().path}>{(path) => <Label variant="mono" lines={2} testID="chat-folder-path">{path()}</Label>}</If>
          <If when={m().problem}>
            {(text) => <Label variant="caption" color="danger" testID="chat-folder-problem">{`Your Chat's tools are off until this is fixed: ${text()} Metro doesn't fall back to another folder.`}</Label>}
          </If>
          <If when={m().updateRequired}>
            <Label variant="caption" color="danger" testID="chat-folder-update">Update this runner to choose a folder.</Label>
          </If>
          <If when={note()}>{(text) => <Label variant="caption" color="muted" testID="chat-folder-note">{text()}</Label>}</If>
        </Column>
        <Row gap={2} wrap align="center">
          <Action label="Change Folder…" testID="chat-folder-change" variant={none() ? "primary" : "secondary"} compact
            disabled={!m().canChange || props.locked || c.dialog()} accessibilityLabel="Change the folder for your Chat"
            onPress={() => void c.open()} />
        </Row>
        <If when={c.viewError()}>{(text) => <Label variant="caption" color="danger" testID="chat-folder-error">{text()}</Label>}</If>
      </SettingRow>
      <FolderDialog controller={c} subject="your Chat" testID="chat-folder-dialog" />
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

// ---------------------------------------------------------------- MCP servers and skills

function CapabilitiesGroup() {
  return (
    <If when={chatRunnerView()?.runner ?? null}>
      <SettingsGroup title="MCP Servers and Skills" testID="chat-capabilities"
        description="What the runner offers your Chat. Each is on unless you turn it off here; the runner's own setup decides what exists.">
        <If when={caps()} else={
          <If when={capsError()} else={<SettingRow label="Reading the Runner" description="Loading its MCP servers and skills." />}>
            {(text) => <ProblemNote flush text={text()} testID="chat-caps-error" action={<Action label="Try Again" onPress={() => void loadChatSettings()} />} />}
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
                    <Toggle label={`Use the ${s().name} skill`} testID={`chat-skill-toggle:${s().name}`} checked={s().enabled} disabled={!!busy()}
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
