import { batch, cleanup, computed, effect, lifecycle, signal, untracked } from "nsh";
import { ApiError } from "../../api/client";
import { hasComposerShell } from "../../api/shell";
import type { ComposerSpaceShell, ShellModeChoice } from "../../api/shell";
import { spaceRunners } from "../../spaceRunnerObservations";
import {
  activeEvents, activeLoaded, activeRoom, activeSpace, activeSpaceId, activeTranscriptRefused, apiClient, eventsInRoom,
  inSpaceComposer, me, openManage, openSettings, readHostedAccess, replyPane, sessionGuard,
} from "../../store";
import { ComposerHint } from "../../ui";
import { ComposerPolicyTrigger } from "../../ui/composerPolicyTrigger";
import type { PolicyOption } from "../../ui/composerPolicyTrigger";
import { runnerPresence } from "../inspector/state";
import { spaceSettingsFor } from "../space/spaceSettingsState";
import {
  APPROVER_LABEL, CLASSIFY_UNAVAILABLE, DEDICATED_APPROVER_LABEL, MODE_LABEL, ORG_APPROVER_LABEL, downgradeText, modeHelp,
} from "./copy";

function whoCanChange({ composer: { changer } }: ComposerSpaceShell) {
  switch (changer.kind) {
    case "space_owner": return `Only the Space owner${changer.name ? ` (${changer.name})` : ""} can change this.`;
    case "runner_owner": return changer.name
      ? `Only ${changer.name}, the runner's owner, can change this.`
      : "Only the runner's owner can change this.";
    case "org_admins": return "Only organization admins can change this.";
  }
}

function optionsFor(shell: ComposerSpaceShell, checking = false): (PolicyOption & { value: ShellModeChoice })[] {
  const { hasOverride, runnerDefaultMode, changer } = shell.composer;
  const items = (["allow", "approve", "classify", "off"] as const).map((value) => ({
    value, label: MODE_LABEL[value], checked: value === shell.mode, disabled: checking,
    detail: value === "classify" && changer.kind === "org_admins" ? undefined
      : modeHelp(value, shell.source === "dedicated"),
    disabledReason: value === "classify" && changer.kind === "org_admins" ? CLASSIFY_UNAVAILABLE : undefined,
  }));
  return hasOverride && runnerDefaultMode ? [
    { value: "inherit", label: `Use runner default (${MODE_LABEL[runnerDefaultMode]})`, separated: true, disabled: checking },
    ...items,
  ] : items;
}

function approverText(shell: ComposerSpaceShell) {
  const labels = shell.source === "dedicated" ? DEDICATED_APPROVER_LABEL
    : shell.composer.changer.kind === "org_admins" ? ORG_APPROVER_LABEL : APPROVER_LABEL;
  return labels[shell.approver];
}

function saveProblem(error: unknown, shell: ComposerSpaceShell) {
  const status = error instanceof ApiError ? error.status : null;
  if (status === 409) return "The runner or its policy changed.";
  if (status === 403) return "You no longer have permission to change this policy.";
  if (status === 404) return "This Space or conversation is no longer available.";
  if (status === 400 && shell.composer.changer.kind === "org_admins") return CLASSIFY_UNAVAILABLE;
  return "The server did not confirm the change.";
}

/** Each verified composer visit owns its own read and guarded write, never the draft or approvals. */
export function ComposerShellControl(props: { thread?: boolean }) {
  const shell = signal<ComposerSpaceShell | null>(null);
  const open = signal(false);
  const busy = signal(false);
  const reading = signal(false);
  const readError = signal<string | null>(null);
  const error = signal<string | null>(null);
  const roomId = computed(() => {
    if (!inSpaceComposer() || !activeLoaded() || activeTranscriptRefused() || spaceSettingsFor()) return null;
    const pane = replyPane();
    return props.thread ? pane?.roomId ?? null : pane ? null : activeRoom()?.id ?? null;
  });
  const scope = computed(() => {
    const room = roomId(), space = activeSpaceId(), user = me();
    return room && space && user ? JSON.stringify([space, room, user]) : null;
  });
  type Visit = {
    sequence: number;
    roomMissing: boolean;
    current: () => boolean;
    read: () => Promise<ComposerSpaceShell | null>;
    write: (mode: ShellModeChoice, revision: string) => Promise<ComposerSpaceShell>;
  };
  let visit: Visit | null = null;
  let visitKey: string | null = null;
  function enter(key: string | null) {
    visitKey = key;
    visit = null;
    batch(() => {
      shell.set(null);
      open.set(false);
      busy.set(false);
      reading.set(false);
      readError.set(null);
      error.set(null);
    });
    const client = apiClient(), sid = activeSpaceId(), rid = roomId();
    if (!key || !client || !sid || !rid) return;
    const sameSession = sessionGuard(sid);
    const next: Visit = {
      sequence: 0, roomMissing: false,
      current: () => visit === next && sameSession() && scope() === key && apiClient() === client,
      read: async () => {
        const { shell: value } = await readHostedAccess(client, () => client.getSpaceRunnerAssignment(sid));
        return hasComposerShell(value) ? value : null;
      },
      write: (mode, revision) => readHostedAccess(client, () => client.setShellMode(sid, rid, mode, revision)),
    };
    visit = next;
  }
  cleanup(() => { visit = null; });

  const marker = (events: ReturnType<typeof activeEvents>) => events.findLast(e => e.kind === "shell_mode_changed")?.id ?? null;
  const evidence = computed(() => {
    const sid = activeSpaceId();
    if (!scope() || !sid) return null;
    const assigned = spaceRunners()[sid], presence = runnerPresence();
    const parent = replyPane()?.parentId;
    return JSON.stringify([
      activeSpace()?.role, activeSpace()?.runnerPaired,
      assigned === undefined ? "unobserved" : assigned?.kind ?? "none",
      assigned?.kind === "registered" ? assigned.id : null, assigned?.assignmentRevision,
      presence?.spaceId === sid ? presence.online : null,
      marker(activeEvents()), parent ? marker(eventsInRoom(parent)) : null,
    ]);
  });
  effect(() => {
    const key = scope();
    const active = lifecycle() === "active";
    evidence();
    untracked(() => {
      if (key !== visitKey) enter(key);
      if (key && active) refreshVisible();
    });
  });
  effect(() => {
    if (!scope() || lifecycle() !== "active") return;
    // Changes made in another room or in runner Settings may have no marker here.
    const timer = setInterval(() => untracked(refreshVisible), 30_000);
    return () => clearInterval(timer);
  });

  function refreshVisible() {
    const target = visit;
    if (target?.current() && !target.roomMissing && lifecycle() === "active") void refresh(target);
  }

  async function refresh(target: Visit, failed?: { problem: string; stale: boolean }) {
    const sequence = ++target.sequence;
    const current = () => target.current() && target.sequence === sequence;
    reading.set(true);
    try {
      const latest = await target.read();
      if (!current()) return;
      batch(() => {
        shell.set(target.roomMissing ? null : latest);
        if (!shell()) open.set(false);
        readError.set(null);
        if (failed?.stale && latest) error.set(`${failed.problem} Here's the current setting.`);
      });
    } catch (failure) {
      if (!current()) return;
      batch(() => {
        if (target.roomMissing || failure instanceof ApiError && [403, 404].includes(failure.status ?? 0)) {
          shell.set(null);
          open.set(false);
        }
        readError.set("Couldn't reload the setting.");
      });
    } finally {
      if (current()) reading.set(false);
    }
  }

  function onOpenChange(next: boolean) {
    open.set(next);
    if (next) refreshVisible();
  }

  async function select(value: string) {
    const target = visit, current = shell();
    if (!open() || busy() || reading() || readError() || !target?.current() || !current?.composer.canChange) return;
    const option = optionsFor(current).find(item => item.value === value);
    if (!option || option.disabledReason) return;
    // Even choosing the marked option needs a live revision check. It may
    // have changed elsewhere since the menu was read.
    const sequence = target.sequence;
    batch(() => { error.set(null); busy.set(true); });
    try {
      const updated = await target.write(option.value, current.composer.policyRevision);
      if (!target.current()) return;
      open.set(false);
      if (target.sequence === sequence) shell.set(updated);
      // A read newer than this write was requested. The ack can no longer
      // replace it; read once after the write to settle their order.
      else if (lifecycle() === "active") await refresh(target);
    } catch (failure) {
      if (!target.current()) return;
      const problem = saveProblem(failure, current);
      const status = failure instanceof ApiError ? failure.status : null;
      error.set(problem);
      // A Space-level read can't verify a room that the write said was missing.
      if (status === 404) target.roomMissing = true;
      // Refresh what can be reviewed; never resubmit, even after a network failure.
      if (lifecycle() === "active") await refresh(target, { problem, stale: status === 409 });
      else if (target.roomMissing) batch(() => { shell.set(null); open.set(false); });
    } finally {
      if (target.current()) busy.set(false);
    }
  }

  const problem = () => [error(), readError()].filter(Boolean).join(" ") || null;
  const canEditApprover = () => !!shell()?.composer.canChange && !reading() && !readError() && !busy();
  function editApprover() {
    if (!visit?.current() || !canEditApprover()) return;
    if (shell()?.source === "dedicated") openManage("runner");
    else openSettings("runners");
  }

  return (
    <If when={scope() ? shell() : null} else={
      <If when={scope() ? error() && problem() : null}>{message =>
        <ComposerHint testID="composer-command-policy-unavailable" text={message()} />
      }</If>
    }>
      {policy => <ComposerPolicyTrigger
        testID="composer-command-policy"
        value={MODE_LABEL[policy().effectiveMode]}
        tone={policy().effectiveMode === "allow" ? "warning" : "neutral"}
        downgraded={!!policy().downgradedReason}
        downgradedLabel={`works as ${MODE_LABEL[policy().effectiveMode]}`}
        accessibilityLabel={`Agent commands: ${MODE_LABEL[policy().effectiveMode]}. ${policy().composer.canChange
          ? "Change for this Space" : whoCanChange(policy())}`}
        tooltip="Agent commands on this Space's runner"
        title="Agent commands"
        subtitle={`Shell commands and background tasks on ${policy().runnerName}, for everyone in this Space`}
        options={optionsFor(policy(), reading() || !!readError())}
        open={open()}
        onOpenChange={onOpenChange}
        onSelect={value => void select(value)}
        readOnly={!policy().composer.canChange}
        readOnlyNote={whoCanChange(policy())}
        note={policy().downgradedReason ? downgradeText(policy().downgradedReason!) : undefined}
        busy={busy()}
        busyLabel="Saving…"
        error={problem()}
        footerAction={canEditApprover() ? {
          label: `Approver: ${approverText(policy())} · change in ${policy().source === "dedicated" ? "Space settings → Runner" : "Settings → Runners"}`,
          onPress: editApprover,
        } : undefined}
        footer={[
          ...(!canEditApprover() ? [`Approver: ${approverText(policy())}`] : []),
          "Waiting approvals stay until someone decides them.",
        ]}
      />}
    </If>
  );
}
