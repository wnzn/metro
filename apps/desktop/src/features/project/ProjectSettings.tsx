// Project instructions and skills (Metro 0.7.7): what the runner finds in a
// Space's or the personal Chat's assigned folder, its root AGENTS.md (or
// CLAUDE.md) and `.agents/skills/*`. Each is on unless the owner turns it off
// here; members of a Space read the state. The instructions' text never
// reaches the app: only which file it is, its size and whether runs get it cut.
// Used by Space Settings → Runner and Settings → Personal Chat.

import { batch, signal, untracked } from "nsh";
import { ApiError, loadErrorText } from "../../api/client";
import type { CapabilityChange, ProjectReason, ProjectState } from "../../api/inspector";
import { apiClient, invalidateComposerSkills, sessionGuard } from "../../store";
import { Action, Badge, Banner, Column, Label, SettingRow, SettingsGroup, Toggle } from "../../ui";
import { sentence } from "../../ui/titleCase";
import { formatBytes } from "../inspector/format";

/**
 * A failed capabilities read. Both routes predate project instructions, so a
 * 404 never means an older server (that is a 200 without `project`): for a
 * Space it means the Space is gone or you were removed; for the Chat that its
 * runner's capabilities can't be read.
 */
export function capabilitiesLoadError(error: unknown, where: "space" | "chat", feature: string): string {
  if (error instanceof ApiError && (error.status === 404 || error.kind === "not_found")) {
    return where === "space" ? "This Space isn't available to you anymore." : "Your Chat's runner capabilities aren't available right now. Reopen this page to try again.";
  }
  return loadErrorText(error, feature);
}

/** Why the folder can't be read now, as a sentence. */
export function projectReasonText(reason: ProjectReason | null, where: "space" | "chat"): string {
  switch (reason) {
    case "no_runner": return where === "space"
      ? "This Space has no runner, so there's no project folder to read."
      : "Your Chat has no runner, so there's no project folder to read.";
    case "runner_offline": return "The runner is offline, so the project folder can't be read right now.";
    case "runner_unsupported": return "This runner is older than Metro 0.7.7 and can't read project instructions or skills. Update it to use them.";
    case "timeout": return "The runner didn't answer in time. Try again in a moment.";
    default: return "The runner couldn't read the project folder.";
  }
}

const SKIPPED: Readonly<Record<string, string>> = {
  link: "it's a link, and links aren't followed",
  not_dir: "it isn't a folder",
  not_file: "it isn't a regular file",
  not_utf8: "it isn't UTF-8 text",
  unreadable: "it couldn't be read",
  invalid_name: "its folder name isn't a valid skill name",
  missing_skill_file: "it has no SKILL.md",
  invalid_front_matter: "its SKILL.md front matter can't be used",
  name_mismatch: "the name in its SKILL.md doesn't match its folder",
  too_large: "its SKILL.md front matter is too long",
  too_many: "the folder has more skills than Metro reads",
};

/** One skipped entry, as a sentence. */
export const skippedText = (s: { name: string; reason: string }) =>
  `${s.name} was skipped: ${Object.hasOwn(SKIPPED, s.reason) ? SKIPPED[s.reason] : SKIPPED.unreadable}.`;

/** What the instructions row says about the file. */
export function instructionsText(p: ProjectState): string {
  const i = p.instructions;
  if (i) return `${i.file} at the folder's root · ${formatBytes(i.bytes)}${i.truncated ? " · Truncated: runs get the first 32 KB" : ""}`;
  return p.available ? "No AGENTS.md or CLAUDE.md at the folder's root." : "Not read right now.";
}

export const PROJECT_WRITERS = {
  space: "Anyone who can write to this Space's runner folder (members through Files, agents through their tools) can change what later runs are told.",
  chat: "Anything that can write to your Chat's runner folder, including your agent through its tools, can change what later runs are told.",
} as const;

function Note(props: { text: string; tone?: "muted" | "warning"; testID?: string }) {
  return (
    <Column padX={4} padY={2} testID={props.testID}>
      <Label variant="caption" color={props.tone ?? "muted"}>{props.text}</Label>
    </Column>
  );
}

/**
 * The Project group of a settings page. `project` undefined: still loading;
 * null: the server doesn't report it (older than 0.7.7).
 */
export function ProjectSettingsGroup(props: {
  where: "space" | "chat";
  project: ProjectState | null | undefined;
  loadError?: string | null;
  canManage: boolean;
  busy: boolean;
  onRetry: () => void;
  onInstructions: (on: boolean) => void;
  onSkill: (name: string, on: boolean) => void;
}) {
  const id = (s: string) => `${props.where}-project${s}`;
  return (
    <SettingsGroup title="Project Instructions and Skills" testID={id("")}
      description={`From the runner folder: AGENTS.md (or CLAUDE.md) at its root, and skills in .agents/skills. Each is on unless ${props.where === "space" ? "the Space owner turns it" : "you turn it"} off here. ${PROJECT_WRITERS[props.where]}`}>
      <If when={props.project} else={
        <If when={props.loadError} else={
          <If when={props.project === null} else={<SettingRow label="Reading the Folder" description="Checking for project instructions and skills." testID={id("-loading")} />}>
            <SettingRow label="Not Available" description="This server doesn't report project instructions or skills." testID={id("-unsupported")} />
          </If>
        }>
          {(text) => <Column padX={4} padY={2}>
            <Banner variant="inline" tone="danger" testID={id("-error")} title={sentence("Couldn't read project instructions and skills")} message={text()}
              action={<Action compact label="Try Again" onPress={props.onRetry} />} />
          </Column>}
        </If>
      }>
        {(p) => (
          <>
            <If when={p().available ? null : p().reason}>
              {(why) => <Note text={projectReasonText(why(), props.where)} testID={id("-unavailable")} />}
            </If>
            <If when={!props.canManage}>
              <Note text="Only the Space owner can turn these on or off." testID={id("-read-only")} />
            </If>
            <SettingRow label="Project Instructions" description={instructionsText(p())} testID={id("-instructions")}>
              <Switch canManage={props.canManage} busy={props.busy} checked={p().instructionsEnabled}
                label="Use Project Instructions" testID={id("-instructions-toggle")} onChange={props.onInstructions} />
            </SettingRow>
            <Each of={p().skills} key={(s) => s.name}>
              {(s) => (
                <SettingRow label={s().name} description={`Project skill${s().description ? ` · ${s().description}` : ""}`} testID={`${id("-skill")}:${s().name}`}>
                  <Switch canManage={props.canManage} busy={props.busy} checked={s().enabled}
                    label={`Use the ${s().name} Project Skill`} testID={`${id("-skill-toggle")}:${s().name}`} onChange={(on) => props.onSkill(s().name, on)} />
                </SettingRow>
              )}
            </Each>
            <If when={p().available && p().skills.length === 0}>
              <SettingRow label="No Project Skills" description="Nothing in .agents/skills in this folder." testID={id("-no-skills")} />
            </If>
            <Each of={p().skipped} key={(s) => `${s.name}:${s.reason}`}>
              {(s) => <Note tone="warning" text={skippedText(s())} testID={`${id("-skipped")}:${s().name}`} />}
            </Each>
          </>
        )}
      </If>
    </SettingsGroup>
  );
}

/** The owner's switch; for everyone else the state as a badge. */
function Switch(props: { canManage: boolean; busy: boolean; checked: boolean; label: string; testID: string; onChange: (on: boolean) => void }) {
  return (
    <If when={props.canManage} else={<Badge tone="neutral" variant="outline" label={props.checked ? "On" : "Off"} testID={props.testID} />}>
      <Toggle label={props.label} testID={props.testID} checked={props.checked} disabled={props.busy} onChange={props.onChange} />
    </If>
  );
}

// ---------------------------------------------------------------- a Space's group

/**
 * Space Settings → Runner: reads the Space's capabilities when shown and
 * after each change, never on a timer. Members see the state; the server
 * refuses a change from anyone but the owner.
 */
export function SpaceProjectGroup(props: { spaceId: string }) {
  const project = signal<ProjectState | null | undefined>(undefined);
  const canManage = signal(false);
  const loadError = signal<string | null>(null);
  const busy = signal(false);
  const problem = signal<string | null>(null);
  const load = async () => {
    const c = apiClient();
    if (!c) return;
    const same = sessionGuard(props.spaceId);
    loadError.set(null);
    try {
      const caps = await c.spaceCapabilities(props.spaceId);
      if (!same()) return;
      batch(() => { project.set(caps.project); canManage.set(caps.canManage); });
    } catch (error) {
      if (same()) batch(() => { project.set(undefined); loadError.set(capabilitiesLoadError(error, "space", "project instructions and skills")); });
    }
  };
  const change = async (body: CapabilityChange) => {
    const c = apiClient();
    if (!c || untracked(busy)) return;
    const same = sessionGuard(props.spaceId);
    batch(() => { busy.set(true); problem.set(null); });
    try {
      const caps = await c.setSpaceCapabilities(props.spaceId, body);
      if (!same()) return;
      batch(() => { project.set(caps.project); canManage.set(caps.canManage); });
      // The / list offers only enabled skills: read it again next time.
      invalidateComposerSkills({ spaceId: props.spaceId });
    } catch (e) {
      if (!same()) return;
      problem.set(e instanceof ApiError && e.status === 403 ? "Only the Space owner can change this."
        : e instanceof ApiError && e.status === 409 ? "This Space has too many switches turned off. Turn some back on first."
        : "Couldn't save the change. Try again.");
      void load();
    } finally {
      if (same()) busy.set(false);
    }
  };
  void load();
  return (
    <>
      <ProjectSettingsGroup where="space" project={project()} loadError={loadError()} canManage={canManage()} busy={busy()}
        onRetry={() => void load()} onInstructions={(on) => void change({ project_instructions: on })}
        onSkill={(name, on) => void change({ project_skills: { [name]: on } })} />
      <If when={problem()}>{(m) => <Banner variant="inline" tone="danger" message={m()} testID="space-project-change-error" />}</If>
    </>
  );
}
