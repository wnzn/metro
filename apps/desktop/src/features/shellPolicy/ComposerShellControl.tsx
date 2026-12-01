import { batch, cleanup, computed, effect, signal, untracked } from "nsh";
import { ApiError } from "../../api/client";
import { hasComposerShell } from "../../api/shell";
import type { ComposerSpaceShell, ShellModeChoice } from "../../api/shell";
import {
  activeLoaded, activeRoom, activeSpaceId, activeTranscriptRefused, apiClient, inSpaceComposer, me,
  openManage, readHostedAccess, replyPane, sessionGuard,
} from "../../store";
import { ComposerHint } from "../../ui";
import { ComposerPolicyTrigger } from "../../ui/composerPolicyTrigger";
import type { PolicyOption } from "../../ui/composerPolicyTrigger";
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

function optionsFor(shell: ComposerSpaceShell): (PolicyOption & { value: ShellModeChoice })[] {
  const { hasOverride, runnerDefaultMode, changer } = shell.composer;
  const items = (["allow", "approve", "classify", "off"] as const).map((value) => ({
    value, label: MODE_LABEL[value], checked: value === shell.mode,
    detail: value === "classify" && changer.kind === "org_admins" ? undefined
      : modeHelp(value, shell.source === "dedicated"),
    disabledReason: value === "classify" && changer.kind === "org_admins" ? CLASSIFY_UNAVAILABLE : undefined,
  }));
  return hasOverride && runnerDefaultMode ? [
    { value: "inherit", label: `Use runner default (${MODE_LABEL[runnerDefaultMode]})`, separated: true },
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
    current: () => boolean;
    read: () => Promise<ComposerSpaceShell | null>;
    write: (mode: ShellModeChoice, revision: string) => Promise<ComposerSpaceShell>;
  };
  let visit: Visit | null = null;
  effect(() => {
    const key = scope();
    untracked(() => {
      visit = null;
      batch(() => { shell.set(null); open.set(false); busy.set(false); error.set(null); });
      const client = apiClient(), sid = activeSpaceId(), rid = roomId();
      if (!key || !client || !sid || !rid) return;
      const sameSession = sessionGuard(sid);
      const next: Visit = {
        current: () => visit === next && sameSession() && scope() === key && apiClient() === client,
        read: async () => {
          const { shell: value } = await readHostedAccess(client, () => client.getSpaceRunnerAssignment(sid));
          return hasComposerShell(value) ? value : null;
        },
        write: (mode, revision) => readHostedAccess(client, () => client.setShellMode(sid, rid, mode, revision)),
      };
      visit = next;
      void next.read().then(value => { if (next.current()) shell.set(value); }).catch(() => {
        // No verified assignment/policy to show.
      });
    });
  });
  cleanup(() => { visit = null; });

  async function select(value: string) {
    const target = visit, current = shell();
    if (!open() || busy() || !target?.current() || !current?.composer.canChange) return;
    const option = optionsFor(current).find(item => item.value === value);
    if (!option || option.disabledReason) return;
    // An inherited mode can still be picked to pin it explicitly for this Space.
    if (option.checked && (current.source === "dedicated" || current.composer.hasOverride)) return;
    batch(() => { error.set(null); busy.set(true); });
    try {
      const updated = await target.write(option.value, current.composer.policyRevision);
      if (target.current()) batch(() => { shell.set(updated); open.set(false); });
    } catch (failure) {
      if (!target.current()) return;
      const problem = saveProblem(failure, current);
      const status = failure instanceof ApiError ? failure.status : null;
      error.set(problem);
      // Refresh what can be reviewed; never resubmit, even after a network failure.
      let latest: ComposerSpaceShell | null = null;
      let refreshed = false;
      try { latest = await target.read(); refreshed = true; } catch { /* no verified policy */ }
      if (!target.current()) return;
      batch(() => {
        // A Space-level read can't verify a room that the write said was missing.
        shell.set(status === 404 ? null : latest);
        if (!shell()) open.set(false);
        error.set(status === 409 && latest
          ? `${problem} Here's the current setting.`
          : `${problem}${!refreshed ? " Couldn't reload the setting." : ""}`);
      });
    } finally {
      if (target.current()) busy.set(false);
    }
  }

  return (
    <If when={scope() ? shell() : null} else={
      <If when={scope() ? error() : null}>{message =>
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
        options={optionsFor(policy())}
        open={open()}
        onOpenChange={open.set}
        onSelect={value => void select(value)}
        readOnly={!policy().composer.canChange}
        readOnlyNote={whoCanChange(policy())}
        note={policy().downgradedReason ? downgradeText(policy().downgradedReason!) : undefined}
        busy={busy()}
        busyLabel="Saving…"
        error={error()}
        footerAction={{
          label: `Approver: ${approverText(policy())} · change in Space settings → Runner`,
          onPress: () => { if (visit?.current()) openManage("runner"); },
        }}
        footer={["Waiting approvals stay until someone decides them."]}
      />}
    </If>
  );
}
