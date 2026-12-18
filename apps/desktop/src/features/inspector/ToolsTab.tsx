// The Tools tab. In a Space: its runner, the MCP servers and skills that
// runner reports, each on or off for this Space (the owner switches them;
// members see the state). In the Chat: what Metro can use there (web search
// on your computer, your Spaces), with a way to each setting.

import { sentence } from "../../ui/titleCase";
import { signal, untracked } from "nsh";
import { ApiError } from "../../api/client";
import type { CapabilityChange, McpServer, SpaceCapabilities, WebDevices } from "../../api/inspector";
import { instructionsText, PROJECT_WRITERS, projectReasonText, skippedText } from "../project/ProjectSettings";
import { apiClient, invalidateComposerSkills, openSettings, sessionGuard, settingsExtensionAvailable } from "../../store";
import { Action, Badge, Column, Label, Row, Toggle } from "../../ui";
import { InspectorBody, InspectorNote, InspectorSection, PresenceDot } from "../../ui/inspector";
import { spaceAccess } from "../meta/state";
import { runnerPlatformLabel } from "../runnerPlatformLabel";
import { openSpaceSettings } from "../space/spaceSettingsState";
import { countLabel } from "./ContextTab";
import type { InspectorTarget, Loaded } from "./state";

const MCP_STATUS: Record<McpServer["status"], { label: string; tone: "success" | "neutral" | "danger" | "warning" }> = {
  ok: { label: "Ready", tone: "success" },
  configured: { label: "Not Started Yet", tone: "neutral" },
  error: { label: "Error", tone: "danger" },
  disabled: { label: "Off on This Runner", tone: "warning" },
};

export function SpaceToolsTab(props: {
  target: Extract<InspectorTarget, { kind: "room" }>;
  caps: Loaded<SpaceCapabilities> | null;
  onRetry: () => void;
  onSaved: (caps: SpaceCapabilities) => void;
}) {
  const busy = signal<string | null>(null);
  const error = signal<string | null>(null);
  const caps = () => props.caps?.data;
  const change = (kind: "mcp_servers" | "skills" | "project_skills", name: string, on: boolean) => save(`${kind}:${name}`, { [kind]: { [name]: on } });
  const save = async (key: string, body: CapabilityChange) => {
    const c = apiClient();
    if (!c || untracked(busy)) return;
    const same = sessionGuard(props.target.spaceId);
    const sid = props.target.spaceId;
    busy.set(key);
    error.set(null);
    try {
      const next = await c.setSpaceCapabilities(sid, body);
      // The / list offers only enabled skills: read it again next time.
      if (same()) invalidateComposerSkills({ spaceId: sid });
      if (same() && props.target.spaceId === sid) props.onSaved(next);
    } catch (e) {
      if (!same()) return;
      error.set(e instanceof ApiError && e.status === 403 ? "Only the Space owner can change this."
        : e instanceof ApiError && e.status === 409 ? "This Space has too many switches turned off. Turn some back on first."
        : "Couldn't save the change. Try again.");
      props.onRetry();
    } finally {
      if (same()) busy.set(null);
    }
  };
  return (
    <InspectorBody testID="inspector-tools">
      <If when={caps()} else={<CapsProblem caps={props.caps} onRetry={props.onRetry} />}>
        {k => (
          <Column gap={4}>
            <RunnerLine caps={k()} spaceId={props.target.spaceId} />
            <If when={k().runner}>
              <Label variant="caption" color="muted" testID="tools-counts">
                {`${countLabel(k().skills.length, "skill")} · ${countLabel(k().mcpServers.length, "MCP server")}`}
              </Label>
            </If>
            <If when={k().runner && !k().reportedAt}>
              <Label variant="caption" color="muted" testID="tools-unreported">
                This runner hasn't reported MCP servers or skills. It may be older than Metro 0.7, or hasn't connected since it started.
              </Label>
            </If>
            <If when={!k().canManage && (k().mcpServers.length > 0 || k().skills.length > 0)}>
              <Label variant="caption" color="muted" testID="tools-read-only">Only the Space owner can turn these on or off.</Label>
            </If>
            <If when={error()}>{m => <Label variant="caption" color="danger" testID="tools-error">{m()}</Label>}</If>
            <If when={k().runner && k().configError}>
              {m => (
                <Label variant="caption" color="danger" testID="tools-config-error">
                  {k().canManage ? `The runner's config file can't be used, so its MCP servers and skills are off: ${m()}`
                    : "The runner's config file can't be used, so its MCP servers and skills are off. The runner's manager can fix it."}
                </Label>
              )}
            </If>
            <If when={k().runner && k().reportedAt}>
              <InspectorSection title="MCP Servers" testID="tools-mcp">
                <If when={!k().mcp.available && k().mcp.reason}>
                  {reason => <Label variant="caption" color="muted" testID="tools-mcp-unavailable">{reason()}</Label>}
                </If>
                <Each of={k().mcpServers} key={s => s.name}>
                  {s => (
                    <Row align="start" gap={2} testID={`tools-mcp:${s().name}`}>
                      <Column grow gap={1}>
                        <Row align="center" gap={2} wrap>
                          <Label variant="strong" lines={1}>{s().name}</Label>
                          <Badge tone={MCP_STATUS[s().status].tone} label={MCP_STATUS[s().status].label} />
                        </Row>
                        <Label variant="caption" color="muted">
                          {`${countLabel(s().toolCount, "tool")}${s().reason ? ` · ${s().reason}` : ""}`}
                        </Label>
                      </Column>
                      <Switch caps={k()} label={`Use ${s().name} in This Space`} checked={s().enabled}
                        testID={`tools-mcp-toggle:${s().name}`} busy={busy() !== null}
                        onChange={on => void change("mcp_servers", s().name, on)} />
                    </Row>
                  )}
                </Each>
                <If when={k().mcpServers.length === 0 && !k().configError}>
                  <Label variant="caption" color="muted">This runner has no MCP servers set up.</Label>
                </If>
              </InspectorSection>
              <InspectorSection title="Skills" testID="tools-skills">
                <Each of={k().skills} key={s => s.name}>
                  {s => (
                    <Row align="start" gap={2} testID={`tools-skill:${s().name}`}>
                      <Column grow gap={1}>
                        <Label variant="strong" lines={1}>{s().name}</Label>
                        <Label variant="caption" color="muted" lines={3}>{s().description}</Label>
                      </Column>
                      <Switch caps={k()} label={`Use the ${s().name} Skill in This Space`} checked={s().enabled}
                        testID={`tools-skill-toggle:${s().name}`} busy={busy() !== null}
                        onChange={on => void change("skills", s().name, on)} />
                    </Row>
                  )}
                </Each>
                <If when={k().skills.length === 0 && !k().configError}>
                  <Label variant="caption" color="muted">This runner has no skills.</Label>
                </If>
                <If when={k().skillIssues > 0}>
                  <Label variant="caption" color="muted" testID="tools-skill-issues">
                    {`${countLabel(k().skillIssues, "skill")} couldn't be read on the runner.`}
                  </Label>
                </If>
              </InspectorSection>
            </If>
            <If when={k().runner ? k().project : null}>
              {p => (
                <InspectorSection title="Project" testID="tools-project">
                  <Label variant="caption" color="muted">{PROJECT_WRITERS.space}</Label>
                  <If when={p().available ? null : p().reason}>
                    {why => <Label variant="caption" color="muted" testID="tools-project-unavailable">{projectReasonText(why(), "space")}</Label>}
                  </If>
                  <Row align="start" gap={2} testID="tools-project-instructions">
                    <Column grow gap={1}>
                      <Label variant="strong" lines={1}>Project Instructions</Label>
                      <Label variant="caption" color="muted">{instructionsText(p())}</Label>
                    </Column>
                    <Switch caps={k()} label="Use Project Instructions in This Space" checked={p().instructionsEnabled}
                      testID="tools-project-instructions-toggle" busy={busy() !== null}
                      onChange={on => void save("project_instructions", { project_instructions: on })} />
                  </Row>
                  <Each of={p().skills} key={s => s.name}>
                    {s => (
                      <Row align="start" gap={2} testID={`tools-project-skill:${s().name}`}>
                        <Column grow gap={1}>
                          <Row align="center" gap={2} wrap>
                            <Label variant="strong" lines={1}>{s().name}</Label>
                            <Badge tone="neutral" label="Project" />
                          </Row>
                          <Label variant="caption" color="muted" lines={3}>{s().description}</Label>
                        </Column>
                        <Switch caps={k()} label={`Use the ${s().name} Project Skill in This Space`} checked={s().enabled}
                          testID={`tools-project-skill-toggle:${s().name}`} busy={busy() !== null}
                          onChange={on => void change("project_skills", s().name, on)} />
                      </Row>
                    )}
                  </Each>
                  <Each of={p().skipped} key={s => `${s.name}:${s.reason}`}>
                    {s => <Label variant="caption" color="warning" testID={`tools-project-skipped:${s().name}`}>{skippedText(s())}</Label>}
                  </Each>
                </InspectorSection>
              )}
            </If>
          </Column>
        )}
      </If>
    </InspectorBody>
  );
}

/** An owner's switch; for members the state as text. */
function Switch(props: { caps: SpaceCapabilities; label: string; checked: boolean; busy: boolean; testID: string; onChange: (on: boolean) => void }) {
  return (
    <If when={props.caps.canManage} else={<Label variant="caption" color="muted" testID={props.testID}>{props.checked ? "On" : "Off"}</Label>}>
      <Toggle testID={props.testID} label={props.label} checked={props.checked} disabled={props.busy} onChange={props.onChange} />
    </If>
  );
}

function RunnerLine(props: { caps: SpaceCapabilities; spaceId: string }) {
  const r = () => props.caps.runner;
  return (
    <If when={r()} else={
      <InspectorNote testID="tools-no-runner" title="No runner"
        text="Workspace tools, MCP servers and skills need a runner. The Space owner can attach one.">
        <If when={props.caps.canManage}>
          <Action compact testID="tools-attach-runner" label="Runner Settings" onPress={() => openSpaceSettings(props.spaceId, "runner")} />
        </If>
      </InspectorNote>
    }>
      {runner => (
        <Row align="center" gap={2} testID="tools-runner">
          <PresenceDot tone={runner().online ? "success" : "neutral"} />
          <Column grow>
            <Label variant="strong" lines={1}>{runner().name}</Label>
            <Label variant="caption" color="muted">
              {`${runner().builtIn ? "Built into the desktop app" : runner().kind === "dedicated" ? "Dedicated to this Space" : "Registered runner"} · ${runner().online ? "online" : "offline"}`}
            </Label>
            <Label variant="caption" color="muted" testID="tools-runner-platform">{runnerPlatformLabel(runner().platform)}</Label>
          </Column>
        </Row>
      )}
    </If>
  );
}

function CapsProblem(props: { caps: Loaded<SpaceCapabilities> | null; onRetry: () => void }) {
  const problem = () => props.caps?.state === "error" ? props.caps.problem : null;
  return (
    <If when={problem()} else={<InspectorNote testID="tools-loading" title="Checking the runner…" />}>
      {p => (
        <InspectorNote testID="tools-error-state" tone={p().status === 404 ? "muted" : "danger"}
          title={p().status === 404 ? "Not available here" : "Couldn't load the tools"}
          text={p().status === 404 ? "This server doesn't report runner tools yet." : "Try again in a moment."}>
          <Action compact testID="tools-retry" label="Try Again" onPress={props.onRetry} />
        </InspectorNote>
      )}
    </If>
  );
}

/** What the Chat can use: web search on your computer, and your Spaces. */
export function ChatToolsTab(props: { webChat: Loaded<boolean | null> | null; devices: Loaded<WebDevices> | null }) {
  const web = () => props.webChat?.data;
  const devices = () => props.devices?.data;
  const deviceText = () => {
    const d = devices();
    if (!d) return props.devices?.state === "error" ? "Couldn't check your computers." : "Checking your computers…";
    return !d.paired ? "No computer is set up for web search." : d.online ? "Your computer is online." : "Your computer is offline, so web tools can't run now.";
  };
  const access = () => spaceAccess();
  return (
    <InspectorBody testID="inspector-tools">
      <InspectorSection title="Web Search and Pages" testID="tools-chat-web">
        <Row align="center" gap={2}>
          <PresenceDot tone={web() && devices()?.online ? "success" : "neutral"} />
          <Column grow>
            <Label variant="strong" testID="tools-chat-web-state">
              {web() === true ? sentence("On in your Chat") : web() === false ? sentence("Off in your Chat") : props.webChat?.state === "error" ? sentence("Not available on this server") : "Checking…"}
            </Label>
            <Label variant="caption" color="muted">{deviceText()}</Label>
          </Column>
        </Row>
        <If when={settingsExtensionAvailable("websearch")}>
          <Action compact variant="ghost" edgeAligned testID="tools-chat-web-settings" label="Web Search Settings" onPress={() => openSettings("websearch")} />
        </If>
      </InspectorSection>
      <InspectorSection title="Your Spaces" testID="tools-chat-spaces">
        <Label variant="strong" testID="tools-chat-spaces-state">
          {!access() ? "Metro in Chat" : access()!.enabled ? sentence("Metro can read and post in your Spaces when you ask") : sentence("Off: Metro doesn't use your Spaces here")}
        </Label>
        <If when={access()?.enabled && access()!.excluded_space_ids.length > 0}>
          <Label variant="caption" color="muted">{`${countLabel(access()!.excluded_space_ids.length, "Space")} excluded.`}</Label>
        </If>
        <Action compact variant="ghost" edgeAligned testID="tools-chat-spaces-settings" label="Metro in Chat Settings" onPress={() => openSettings("metro-chat")} />
      </InspectorSection>
      <Label variant="caption" color="muted">Your Chat has no runner, workspace or Space agent tools.</Label>
    </InspectorBody>
  );
}
