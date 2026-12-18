import { computed, effect, signal, untracked } from "nsh";
import type { ViewRef } from "nsh";
import type { RegisteredRunner, SpaceRunner } from "../../api/client";
import { runnerPlatformLabel } from "../runnerPlatformLabel";
import { activeRoom, activeSpaceId, apiClient, invalidateComposerSkills, mainPlace, me, openSettings } from "../../store";
import { Action, Badge, Banner, Column, compactWidth, ConfirmInline, ConnectionItem, DataTable, Disclosure, Field, Label, MoreMenu, PageHeader, SettingsPageLayout, Row, SettingRow, SettingsGroup } from "../../ui";
import { DirectorySearch } from "../dms/DirectorySearch";
import { LocalToolsCard } from "../localtools/LocalToolsCard";
import { desktopOnly } from "../../platform";
import { localToolsBusy, localToolsError, localToolsNotice } from "../localtools/localTools";
import { profileName } from "../profile/profileState";
import { TokenReveal } from "../TokenReveal";
import { SpaceShellSection } from "../shellPolicy/ShellPolicySettings";
import { SpaceProjectGroup } from "../project/ProjectSettings";
import { RunnerFolderRow } from "./FolderRow";
import { createFolderController } from "./folderState";
import { TEST_RUNNER_DESCRIPTION, TEST_RUNNER_LABEL, TestRunnerAction } from "./TestRunner";
import {
  addMemberById, confirmUnsignedMember, memberUnconfirmed, memberUnconfirmedPartial, changeMember, changeRunner, closeSpaceSettings, dedicatedRevealIsCurrent, isSettingsOwner, loadMembers, loadRunner, loadRunnerInventory,
  memberBusy, memberNotice, preferredSpaceRunner, roster, rosterError, runnerAdvanced, runnerBusy, runnerError,
  reconcileLocalToolsRunner, runnerInventory, runnerInventoryError, runnerNotice, runnerSnapshot, setRunnerAdvanced, spaceSettingsFor,
} from "./spaceSettingsState";

const scope = { kind: "space" } as const;
const ownerOnly = "Only the owner can change this.";
const pad = () => compactWidth() ? 4 : 6;

export function MembersPage() {
  const newId = signal("");
  const removing = signal<string | null>(null);
  const submit = async () => {
    if (await addMemberById(newId())) newId.set("");
  };
  return (
    <SettingsPageLayout testID="space-members" footer={
      rosterError() || memberNotice() ? <Column gap={2}>
        <If when={rosterError()}>
          {(message) => <Banner variant="inline" tone="danger" message={message()} action={<Action label="Try Again" onPress={() => void loadMembers()} />} />}
        </If>
        <If when={memberNotice()}>
          {(n) => <Banner variant="inline" tone={n().ok ? "success" : "danger"} message={n().message} testID={n().ok ? "manage-notice" : "manage-error"} />}
        </If>
      </Column> : undefined
    }>
      <PageHeader title="Members" scope={scope} subtitle={isSettingsOwner() ? "See who's in this Space and manage access." : ownerOnly} />
      <SettingsGroup title="People in This Space" testID="members-card">
        <If when={roster()} else={<If when={!rosterError()}><SettingRow label="Loading Members…" /></If>}>
          {(list) => (
            <Column testID="members-list" padY={2}>
              <DataTable rowHeader="Person" accessibilityLabel="People in this Space"
                columns={[{ key: "role", label: "Role" }, { key: "id", label: "User ID" }]}
                rows={list().map((m) => {
                  const uid = m.userId;
                  const display = profileName(uid) ?? uid;
                  const removable = isSettingsOwner() && m.role !== "owner" && uid !== me();
                  // One pending removal at a time, for this Space only.
                  const target = `${spaceSettingsFor()}:${uid}`;
                  let menuNode: ViewRef | undefined;
                  return {
                    key: uid,
                    testID: `member:${uid}`,
                    label: uid === me() ? `${display} (You)` : display,
                    values: { role: m.role === "owner" ? "Owner" : "Member", id: uid },
                    actions: removable ? (
                      <MoreMenu testID={`member-menu:${uid}`} accessibilityLabel={`More for ${display}`} disabled={!!memberBusy()}
                        triggerRef={(node) => { menuNode = node; }}
                        items={[{ id: `remove-member:${uid}`, label: "Remove…", destructive: true, onPress: () => removing.set(target) }]} />
                    ) : undefined,
                    panel: removable ? (
                      <ConfirmInline testID={`remove-member:${uid}`} confirmLabel={`Remove ${display}`}
                        message={`${display} loses access to this Space and runs they started here stop.`}
                        open={removing() === target} onOpenChange={(open) => removing.set(open ? target : null)}
                        returnFocus={() => menuNode} scopeKey={target} disabled={!!memberBusy()}
                        onConfirm={() => { removing.set(null); void changeMember("remove", uid); }} />
                    ) : undefined,
                  };
                })} />
            </Column>
          )}
        </If>
        <If when={isSettingsOwner()}>
          <SettingRow label="Find a Person" description="Search people who have signed in to this server by name." stacked>
            <DirectorySearch placeholder="Search people by name" disabled={!!memberBusy()}
              onPick={(person) => { newId.set(""); void changeMember("add", person.id, person.name); }} />
          </SettingRow>
          <SettingRow label="Add Member by User ID" description="For someone who hasn't signed in yet, ask them for the ID from Copy ID in their account menu." stacked>
            <Row gap={2} align="center">
              <Column grow>
                <Field testID="add-member-id" accessibilityLabel="User ID to add" value={newId()} onChange={(v) => { newId.set(v); memberUnconfirmed.set(null); }}
                  placeholder="User ID" disabled={!!memberBusy()} onSubmit={() => void submit()} />
              </Column>
              <Action testID="add-member" label="Add Member" busyLabel="Adding…" busy={memberBusy() === newId().trim()}
                disabled={!!memberBusy()} variant="secondary" onPress={() => void submit()} />
            </Row>
            <If when={memberUnconfirmed()}>
              {(uid) => <Column gap={2} testID="add-member-unsigned">
                <Row gap={2} align="center">
                  <Badge tone="warning" label={memberUnconfirmedPartial() ? "Couldn't Confirm" : "Not Signed in Yet"} />
                  <Label variant="caption" color="muted">{uid()}</Label>
                </Row>
                <Label variant="caption" color="muted">
                  {memberUnconfirmedPartial()
                    ? "Metro couldn't confirm whether this ID has signed in to this server. If it's mistyped, whoever later signs in with it gets access. Add it only if it's the exact ID they will sign in with."
                    : "No one with this ID has signed in to this server yet. If it's mistyped, whoever later signs in with it gets access. Add it only if it's the exact ID they will sign in with."}
                </Label>
                <Row gap={2}>
                  <Action testID="add-member-confirm" label="Add Anyway" variant="secondary" disabled={!!memberBusy()}
                    onPress={() => { void confirmUnsignedMember().then((ok) => { if (ok) newId.set(""); }); }} />
                  <Action testID="add-member-cancel" label="Cancel" variant="ghost" onPress={() => memberUnconfirmed.set(null)} />
                </Row>
              </Column>}
            </If>
          </SettingRow>
        </If>
      </SettingsGroup>
    </SettingsPageLayout>
  );
}

export function RunnerPage() {
  const runner = () => runnerSnapshot()?.runner;
  const badge = () => {
    const r = runner();
    if (runnerError()) return { tone: "warning", label: "Status Unknown" } as const;
    if (r === undefined) return { tone: "neutral", label: "Checking…" } as const;
    if (r === null) return { tone: "neutral", label: "No Runner" } as const;
    return { tone: "runner", label: r.kind === "dedicated" ? "Dedicated Token" : `Attached · ${r.name}` } as const;
  };
  const sameRoom = () => mainPlace() === "space" && activeSpaceId() === spaceSettingsFor() ? activeRoom() : null;
  const showLocalFeedback = () => isSettingsOwner() && runnerAdvanced();
  const reveal = dedicatedRevealIsCurrent;
  // Which runner, assignment and folder serve the Space: a change re-reads its project and its / skills.
  const assignmentKey = computed(() => {
    const r = runner();
    if (r === undefined) return null;
    return JSON.stringify([r?.kind ?? null, r?.kind === "registered" ? r.id : r?.name ?? null, r?.assignmentRevision ?? null, runnerSnapshot()?.folderView ?? null]);
  });
  let lastAssignment: string | null = null;
  effect(() => {
    const key = assignmentKey();
    const sid = spaceSettingsFor();
    if (key === null || !sid) return;
    if (lastAssignment !== null && lastAssignment !== key) untracked(() => invalidateComposerSkills({ spaceId: sid }));
    lastAssignment = key;
  });
  return (
    <SettingsPageLayout testID="space-runner" footer={
      !reveal() && (runnerError() || runnerInventoryError() || runnerNotice() || (showLocalFeedback() && (localToolsError() || localToolsNotice()))) ? <Column gap={2}>
        <If when={runnerError()}>
          {(message) => <Banner variant="inline" tone="danger" message={message()} action={<Action label="Try Again" onPress={() => void loadRunner()} />} />}
        </If>
        <If when={isSettingsOwner() ? runnerInventoryError() : null}>
          {(message) => <Banner variant="inline" tone="danger" message={message()} action={<Action label="Try Again" onPress={() => void loadRunnerInventory()} />} />}
        </If>
        <If when={runnerNotice()}>
          {(n) => <Banner variant="inline" tone={n().ok ? "success" : "danger"} message={n().message} testID={n().ok ? "manage-notice" : "manage-error"} />}
        </If>
        <If when={showLocalFeedback() ? localToolsError() : null}>
          {(message) => <Banner variant="inline" tone="danger" message={message()} testID="local-tools-error" />}
        </If>
        <If when={showLocalFeedback() ? localToolsNotice() : null}>
          {(message) => <Banner variant="inline" tone="success" message={message()} testID="local-tools-notice" />}
        </If>
      </Column> : undefined
    }>
      <If when={reveal()} else={
        <>
          <PageHeader title="Runner" scope={scope} subtitle="See which runner serves this Space and test it without using a model." />
          <SettingsGroup title="Status" testID="runner-card">
            <SettingRow label="Runner" testID="runner-status-row" description={
              runnerError() ? "Metro couldn't confirm the assignment." : runner() === undefined ? "Checking this Space's runner." :
                runner() ? "This Space sends jobs to this runner. The assignment doesn't mean it's connected." :
                  "Agents can still answer, but without runner workspace tools."
            }>
              <Badge testID="space-runner-status" tone={badge().tone} label={badge().label} />
            </SettingRow>
            <If when={runner()}>
              {(assigned) => <SettingRow label="Runner Platform" testID="runner-platform-row"
                description={`${assigned().name} · ${runnerPlatformLabel(assigned().platform)}`} />}
            </If>
            <If when={runner()?.kind === "registered" ? spaceSettingsFor() : null}>
              {(sid) => <Each of={[sid()]} key={(k) => k}>{(k) => <SpaceFolder sid={k()} />}</Each>}
            </If>
            <If when={runner()}>
              <SettingRow label={TEST_RUNNER_LABEL} testID="test-runner-row" description={`${TEST_RUNNER_DESCRIPTION}.${sameRoom() ? ` The listing is posted in # ${sameRoom()!.name}.` : ""}`}>
                <TestRunnerAction spaceId={spaceSettingsFor()} paired={!!runner()} />
              </SettingRow>
            </If>
          </SettingsGroup>
          <SpaceShellSection />
          {/* Read again for another Space, runner, assignment or folder. */}
          <If when={runner() ? spaceSettingsFor() : null}>
            {(sid) => <Each of={[{ sid: sid(), assignment: assignmentKey() }]} key={(k) => `${k.sid}\u0001${k.assignment}`}>
              {(k) => <SpaceProjectGroup spaceId={k().sid} />}
            </Each>}
          </If>
          <ChooseRunner />
          <If when={isSettingsOwner()}>
            <Disclosure title={desktopOnly.builtInRunner() ? "Advanced: Dedicated Token and Local Tools" : "Advanced: Dedicated Token"} testID="space-runner-advanced" open={runnerAdvanced()} onToggle={setRunnerAdvanced}>
              <If when={runnerAdvanced()}>
                <DedicatedAndLocalTools />
              </If>
            </Disclosure>
          </If>
        </>
      }>
        <TokenReveal />
      </If>
    </SettingsPageLayout>
  );
}

const busy = () => !!runnerBusy() || !!localToolsBusy();

/** The Space's runner folder: the owner changes it, members only see Default or Custom folder. */
function SpaceFolder(props: { sid: string }) {
  const c = createFolderController(
    () => apiClient()!.spaceFolderRoutes(props.sid),
    // A folder change moves the assignment's revision: read it again so Detach and the rest use the new one.
    () => loadRunner(),
  );
  // The folder comes with the assignment read (no read of its own); a press reads it again.
  effect(() => {
    const view = runnerSnapshot()?.folderView ?? null;
    untracked(() => c.view.set(view));
  });
  return <RunnerFolderRow controller={c} owner={isSettingsOwner()} subject="this Space" disabled={busy()} testID="space-runner-folder" autoLoad={false} />;
}
const visibilityTag = (r: { visibility: RegisteredRunner["visibility"] }) =>
  r.visibility === "organization" ? { label: "Organization", tone: "agent" as const } : { label: "Personal", tone: "neutral" as const };

function ChooseRunner() {
  const runner = () => runnerSnapshot()?.runner;
  const registered = () => {
    const r = runner();
    return r?.kind === "registered" ? r : null;
  };
  const list = () => {
    const recommended = preferredSpaceRunner();
    return [...(runnerInventory()?.runners ?? [])].sort((a, b) => Number(b.id === recommended) - Number(a.id === recommended) ||
      Number(a.visibility === "organization") - Number(b.visibility === "organization"));
  };
  return (
    <SettingsGroup title="Choose a Runner" description={isSettingsOwner() ? "One runner per Space. A registered runner works in its own folder for this Space." : ownerOnly}>
      <If when={registered()}>
        {(r) => (
          <ConnectionItem testID="attached-runner" name={r().name} tags={[visibilityTag(r())]}
            status={{ tone: "neutral", text: `spaces/${spaceSettingsFor()}/ on the runner · Token managed in Settings › Runners` }}
            trailing={
              <If when={isSettingsOwner()}>
                <DetachRunner runner={r()} />
              </If>
            } />
        )}
      </If>
      <If when={runner()?.kind === "dedicated"}>
        <SettingRow label="Dedicated Runner" description={isSettingsOwner() ? "To choose a registered runner, revoke the dedicated token in Advanced first." : "The dedicated token serves this Space only."} />
      </If>
      <If when={runner() === undefined}>
        <SettingRow label={runnerError() ? "Assignment Not Confirmed" : "Loading This Space's Runner…"} />
      </If>
      <If when={runner() === null}>
        <Column testID="attach-runner-list">
          <If when={isSettingsOwner()} else={<SettingRow label="No Runner" />}>
            <SettingRow label="Registered Runners" description="Choose one of your personal runners or an organization runner.">
              <Action testID="open-runner-settings" label="Open Runners" variant="ghost" onPress={() => {
                closeSpaceSettings();
                openSettings("runners");
              }} />
            </SettingRow>
            <If when={runnerSnapshot()?.legacy || runnerInventory()?.attachIfEmpty === false}
              else={
                <If when={runnerInventory()} else={<If when={!runnerInventoryError()}><SettingRow label="Loading Runners…" /></If>}>
                  <If when={list().length > 0} else={<SettingRow label="No Runners You Can Attach Yet" description="Add a runner in Settings › Runners." />}>
                    <Each of={list()} key={(r) => r.id}>
                      {(r) => <AttachRunner runner={r()} />}
                    </Each>
                  </If>
                </If>
              }>
              <SettingRow testID="space-runner-attach-unsupported" label="Attachment Unavailable"
                description="This server doesn't support attaching only to Spaces without a runner." />
            </If>
          </If>
        </Column>
      </If>
    </SettingsGroup>
  );
}

function AttachRunner(props: { runner: RegisteredRunner }) {
  const r = () => props.runner;
  const installed = () => preferredSpaceRunner() === r().id;
  const name = () => installed() ? "This computer's runner" : r().name;
  return (
    <ConnectionItem testID={`attachable:${r().id}`} name={name()} tags={installed() ? [{ label: "Recommended", tone: "info" }, visibilityTag(r())] : [visibilityTag(r())]}
      status={{ tone: "neutral", text: r().presence ? (r().presence?.online ? "Connected" : "Disconnected") : "Connection status unknown" }}
      trailing={
        <Action testID={`space-runner-attach:${r().id}`} label="Attach" accessibilityLabel={`Attach ${name()}`}
          busyLabel="Attaching…" busy={runnerBusy() === `attach:${r().id}`} disabled={busy()} variant="secondary"
          onPress={() => void changeRunner({ kind: "attach", id: r().id, installed: installed() })} />
      } />
  );
}

function DetachRunner(props: { runner: Extract<SpaceRunner, { kind: "registered" }> }) {
  return (
    <If when={props.runner.assignmentRevision} else={<GuardedRemovalUnavailable />}>
      {(revision) => (
        <ConfirmInline testID="space-runner-detach" triggerLabel="Detach…" confirmLabel="Detach Runner"
          message={`This Space stops sending jobs to ${props.runner.name}. Its other Spaces and files stay as they are.`}
          scopeKey={`${spaceSettingsFor()}:${props.runner.id}:${revision()}`} disabled={busy()}
          onConfirm={() => void changeRunner({ kind: "detach", id: props.runner.id, revision: revision() })} />
      )}
    </If>
  );
}

function GuardedRemovalUnavailable(props: { tokenChange?: boolean }) {
  return (
    <Column gap={1} testID={props.tokenChange ? "space-runner-token-change-unavailable" : "space-runner-removal-unavailable"}>
      <Label variant="caption" color="muted">{props.tokenChange ? "Guarded token changes are unavailable." : "Safe removal is unavailable for this assignment."}</Label>
      <Action label="Refresh Status" variant="ghost" disabled={busy()} onPress={() => void loadRunner()} />
    </Column>
  );
}

function DedicatedAndLocalTools() {
  const runner = () => runnerSnapshot()?.runner;
  const tokenChanges = () => runnerSnapshot()?.guardedTokenChanges;
  return (
    <Column gap={3}>
      <SettingsGroup title="Dedicated Token" description="Pair a runner that serves only this Space. A new token is shown once.">
        <If when={runner() === null}>
          <SettingRow label="No Dedicated Token">
            <If when={tokenChanges()} else={<GuardedRemovalUnavailable tokenChange />}>
              <Action testID="issue-runner-token" label="Issue Dedicated Token" busyLabel="Issuing…" busy={runnerBusy() === "issue"}
                disabled={busy()} onPress={() => void changeRunner({ kind: "issue" })} />
            </If>
          </SettingRow>
        </If>
        <If when={runner()?.kind === "dedicated"}>
          <Column testID="dedicated-runner">
            <SettingRow label="Rotate the Token" description="The old token stops working. The runner needs the new one." stacked>
              <If when={tokenChanges() ? runner()?.assignmentRevision : undefined} else={<GuardedRemovalUnavailable tokenChange />}>
                {(revision) => (
                  <ConfirmInline testID="issue-runner-token" triggerLabel="Rotate…" confirmLabel="Rotate the Token"
                    message="The current dedicated token stops working. The new one can be copied once."
                    scopeKey={`${spaceSettingsFor()}:dedicated:${revision()}`} disabled={busy()}
                    onConfirm={() => void changeRunner({ kind: "rotate", revision: revision() })} />
                )}
              </If>
            </SettingRow>
            <SettingRow label="Revoke the Token" stacked>
              <If when={runner()?.assignmentRevision} else={<GuardedRemovalUnavailable />}>
                {(revision) => (
                  <ConfirmInline testID="revoke-runner-token" triggerLabel="Revoke…" confirmLabel="Revoke Token"
                    message="The dedicated runner stops serving this Space." scopeKey={`${spaceSettingsFor()}:dedicated:${revision()}`}
                    disabled={busy()} onConfirm={() => void changeRunner({ kind: "revoke", revision: revision() })} />
                )}
              </If>
            </SettingRow>
          </Column>
        </If>
        <If when={runner()?.kind === "registered"}>
          <SettingRow label="Not in Use" description="This Space already has a registered runner. Detach it before issuing a dedicated token." />
        </If>
        <If when={runner() === undefined}>
          <SettingRow label="Waiting for Runner Status" />
        </If>
      </SettingsGroup>
      {/* Local tools run in the desktop app on this computer. */}
      <If when={desktopOnly.builtInRunner()}>
        <LocalToolsCard spaceId={spaceSettingsFor()} runner={runner()} disabled={!!runnerBusy()}
          refreshRunner={reconcileLocalToolsRunner} />
      </If>
    </Column>
  );
}
