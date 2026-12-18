// Settings › Runners: "This computer's runner", the personal registered
// runner built into Metro, for the server this session is signed in to.
// Shown only when the launcher's bridge says so (see installedRunner.ts).
// Opening reads (including each chosen folder's state); Set up, Reconnect,
// Show Folder, Change Folder… and Use Default act only when pressed.

import { Clipboard, effect, signal, untracked } from "nsh";
import { isWebApp } from "../../platform";
import type { JSX, ViewRef } from "nsh";
import { runnerBusy, runners } from "../../settings";
import { attachMany, eligibleSpaces, installedFolderRefreshExhausted, installedRunnerChoice, retryInstalledFolderRefresh, runnerAttachBusy, runnerSessionKey } from "../../runnersState";
import { sessionGuard, spaces } from "../../store";
import { runnerPlatformLabel } from "../runnerPlatformLabel";
import { Action, Badge, Banner, Checkbox, Column, ConfirmInline, Field, Label, Row, SettingRow, SettingsGroup } from "../../ui";
import { apiClient } from "../../store";
import { FolderDialog } from "../space/FolderDialog";
import { FOLDER_CHANGE_EFFECT, createFolderController, folderRowModel } from "../space/folderState";
import { reconcileLocalToolsRunner } from "../space/spaceSettingsState";
import type { Tone } from "../../ui";
import {
  checkChosenFolder,
  chosenFolders,
  clearRunnerFolder,
  folderErrors,
  folders,
  installedFolderSnapshot,
  verifiedDetached,
  loadChosenFolders,
  setRunnerFolder,
  installedBusy,
  installedError,
  installedNotice,
  installedRunner,
  checkingInstalledScope,
  ownedInstalledRunner,
  reconnectInstalledRunner,
  runnerSpaces,
  setupInstalledRunner,
  showRunnerFolder,
} from "./installedRunner";
import type { InstalledRunner } from "./installedRunner";
import { RunnerConfigSection } from "./RunnerConfigSection";
import { noteFolderView, probeServerFolders, serverHoldsFolders, spaceNameOf } from "./serverFolders";
import { runnerConfigCall } from "./runnerConfig";

export function installedRunnerBadge(r: InstalledRunner): { tone: Tone; label: string } {
  switch (r.state) {
    case "online":
      return { tone: "success", label: "Connected" };
    case "starting":
      return { tone: "neutral", label: "Starting…" };
    case "offline":
      return { tone: "warning", label: "Disconnected" };
    case "revoked":
      return { tone: "danger", label: "Token No Longer Accepted" };
    case "deleted":
      return { tone: "danger", label: "Deleted" };
    case "interrupted":
      return { tone: "warning", label: "Setup Interrupted" };
    case "failed":
      return { tone: "danger", label: "Failed" };
    case "idle":
      return { tone: "neutral", label: "Not Started" };
    case "not_set_up":
      return { tone: "neutral", label: "Not Set Up" };
    default:
      return { tone: "neutral", label: "Stopped" };
  }
}

/** What a "Disconnected" badge doesn't say: the server isn't answering. */
export function installedRunnerNote(r: InstalledRunner): string {
  return r.state === "offline" ? "Can't reach the server. " : "";
}

export function reconnectImpact(r: InstalledRunner): string {
  const fresh = "A new runner isn't attached to any Space. You can choose where to attach it afterward.";
  if (r.runner) {
    return `Reconnecting issues a new token for “${r.runner.name}” if it's still one of your personal runners; its old token stops working at once, wherever else it was used, and the Spaces it's attached to stay attached. If it no longer exists, Metro creates a new personal runner instead. ${fresh}`;
  }
  if (r.state === "interrupted") {
    return `Reconnecting creates a new personal runner. ${fresh} The interrupted setup may have left an unused runner${r.unconfirmedName ? ` (it would be named “${r.unconfirmedName}”, though names aren't unique)` : ""} in your list below: delete it there if you don't need it.`;
  }
  return `Reconnecting creates a new personal runner for this computer. ${fresh}`;
}

export function InstalledRunnerSection(props: { management?: JSX.Element; picks: AttachSelection }) {
  return (
    <>
      <If when={installedRunner()}>
        {(r) => <If when={r().state !== "not_set_up"} else={<SetUp r={r()} />}>
          <Section r={r()} management={props.management} picks={props.picks} />
        </If>}
      </If>
      <If when={installedFolderRefreshExhausted()}>
        <Banner variant="inline" tone="warning" testID="installed-runner-folders-unavailable"
          title="Couldn't Refresh This Computer's Runner Folders"
          message="Automatic checks stopped. If the runner isn't registered, use Reconnect if available, then try again."
          action={<Action testID="installed-runner-folders-retry" label="Try Again" onPress={retryInstalledFolderRefresh} />} />
      </If>
    </>
  );
}

const DESCRIPTION = "Built into Metro and runs while Metro is open. Agents in Spaces you attach it to work in each Space's folder on this computer. Commands follow its shell policy.";

function Notes() {
  return (
    <>
      <If when={installedError()}>
        {(m) => (
          <Column padX={4} padY={2}>
            <Banner variant="inline" tone="danger" testID="installed-runner-error" message={m()} />
          </Column>
        )}
      </If>
      <If when={installedNotice()}>
        {(m) => (
          <Column padX={4} padY={2}>
            <Banner variant="inline" tone="success" testID="installed-runner-notice" message={m()} />
          </Column>
        )}
      </If>
    </>
  );
}

function SetUp(props: { r: InstalledRunner }) {
  return (
    <SettingsGroup title="This Computer's Runner" description={DESCRIPTION} testID="installed-runner">
      <If when={props.r.detail}>
        {(d) => (
          <Column padX={4} padY={2}>
            <Label variant="caption" color="muted" testID="installed-runner-detail">{d()}</Label>
          </Column>
        )}
      </If>
      <Notes />
      <Row padX={4} padY={3} justify="end">
        <Action testID="installed-runner-setup" label="Set Up" busyLabel="Setting Up…" variant="primary"
          busy={installedBusy() === "setup"} disabled={!props.r.canSetUp || !!installedBusy() || runnerAttachBusy() || !!runnerBusy()}
          onPress={() => void setupInstalledRunner()} />
      </Row>
    </SettingsGroup>
  );
}

function Section(props: { r: InstalledRunner; management?: JSX.Element; picks: AttachSelection }) {
  const copied = signal<string | null>(null);
  const r = () => props.r;
  const badge = () => installedRunnerBadge(r());
  const registered = () => runners()?.find((item) => item.id === ownedInstalledRunner()?.id);
  const version = () => registered()?.presence?.version;
  const configCall = isWebApp() ? null : runnerConfigCall();
  const configScope = () => {
    const id = ownedInstalledRunner()?.id;
    return configCall && id && id === r().runner?.id ? [JSON.stringify([runnerSessionKey(), id])] : [];
  };
  // Which folders were chosen: a read, so rows can show them and offer Use default.
  effect(() => {
    const id = r().runner?.id;
    if (!id || ownedInstalledRunner()?.id !== id || chosenFolders() !== null) return;
    untracked(() => void loadChosenFolders());
  });
  // Folders the launcher kept before the server held them: where they live, from a leftover's own Space.
  effect(() => {
    const chosen = chosenFolders();
    if (chosen && Object.keys(chosen).length && serverHoldsFolders() === null) untracked(() => void probeServerFolders(Object.keys(chosen)));
  });
  return (
    <SettingsGroup
      title="This Computer's Runner"
      description={DESCRIPTION}
      testID="installed-runner"
    >
      <SettingRow
        label={r().runner?.name ?? (r().unconfirmedName ? "Not Confirmed" : "Not Registered Yet")}
        description={`${r().unconfirmedName && !r().runner ? `Asked for “${r().unconfirmedName}”. ` : ""}${installedRunnerNote(r())}${version() ? `v${version()}` : "Version unknown until it connects"}. Updates with Metro.${r().tools.length ? ` Tools: ${r().tools.join(", ")}.` : ""} It never runs checks.\n${runnerPlatformLabel(registered()?.platform ?? r().platform)}`}
      >
        <Badge testID="installed-runner-state" tone={badge().tone} label={badge().label} />
      </SettingRow>
      <If when={r().detail}>
        {(d) => (
          <Column padX={4} padY={2}>
            <Label variant="caption" color="muted" testID="installed-runner-detail">
              {d()}
            </Label>
          </Column>
        )}
      </If>
      <AttachPicks picks={props.picks} />
      <SettingRow
        label="Folders on This Computer"
        description={runnerSpaces().length ? "Each Space uses its own folder here unless you choose one. The Metro server keeps the choice. Changing it moves no files, fails jobs in flight and ends live background tasks. A personal Chat on this runner counts like a Space for its one-assignment rules."
          : installedFolderRefreshExhausted() ? "Couldn't verify attached Spaces." : "Attached Spaces will appear here."}
        stacked
      >
        <If when={runnerSpaces().length > 0}>
          <Column gap={3} testID="installed-runner-spaces">
            <Each of={runnerSpaces()} key={(s) => s.id}>
              {(s) => <FolderRow space={s()} copied={copied()} onCopied={copied.set} />}
            </Each>
          </Column>
        </If>
      </SettingRow>
      <LeftoverFolders />
      <StaleFolders />
      <Each of={configScope()} key={key => key}>
        {() => configCall && <RunnerConfigSection call={configCall} disabled={folderBusy()} />}
      </Each>
      <Notes />
      <If when={r().canReconnect}>
        <Column padX={4} padY={3} gap={2}>
          <ConfirmInline testID="installed-runner-reconnect" triggerLabel="Reconnect…" confirmLabel="Reconnect"
            message={reconnectImpact(r())} scopeKey={JSON.stringify([runnerSessionKey(), r().runner?.id, r().state])}
            disabled={!!installedBusy() || runnerAttachBusy() || !!runnerBusy()} busy={installedBusy() === "reconnect"} busyLabel="Reconnecting…"
            onConfirm={() => void reconnectInstalledRunner()} />
        </Column>
      </If>
      {props.management}
    </SettingsGroup>
  );
}

const folderBusy = () => !!installedBusy() || runnerAttachBusy() || !!runnerBusy();

/**
 * One attached Space's folder. The server holds the choice, so Change Folder…
 * and Use Default go to the server (the same dialog a Space's Runner page
 * uses); the launcher's bridge is only asked to show where the default folder
 * is on this computer. A server before 0.7.5 holds no folders: its rows keep
 * the launcher's own editor.
 */
function FolderRow(props: { space: { id: string; name: string }; copied: string | null; onCopied: (id: string) => void }) {
  const sid = () => props.space.id;
  const c = createFolderController(
    () => apiClient()!.spaceFolderRoutes(sid()),
    // The assignment's revision moved: read the Space's runner again so nothing else acts on the old one.
    () => reconcileLocalToolsRunner(sid(), () => true),
    noteFolderView,
  );
  const refused = signal<string | null>(null);
  const confirming = signal(false);
  let opener: ViewRef | undefined;
  const loaded = () => folders()[sid()];
  const model = () => folderRowModel(c.view(), true);
  // Until the server's view says it holds folders, the launcher's own editor stands in (disabled while the view is read).
  const legacy = () => !model();
  const shown = () => model()?.path ?? loaded()?.folder ?? null;
  effect(() => {
    if (!c.view() && !c.viewError()) untracked(() => void c.load());
  });
  return (
    <Column gap={1} testID={`installed-runner-space:${sid()}`}>
      <Row align="center" gap={2} wrap>
        <Column grow>
          <Label variant="strong">{props.space.name}</Label>
        </Column>
        <If when={shown()} else={
          <Action testID={`installed-runner-folder:${sid()}`} label="Show Folder" busyLabel="Opening…"
            busy={installedBusy() === `folder:${sid()}`} disabled={folderBusy()} variant="ghost"
            onPress={() => void showRunnerFolder(sid())} />
        }>
          {(path) => (
            <Action testID={`installed-runner-copy:${sid()}`} label={props.copied === sid() ? "Copied" : "Copy Path"} variant="ghost"
              onPress={() => {
                Clipboard.writeText(path());
                props.onCopied(sid());
              }} />
          )}
        </If>
        <If when={model() !== null}>
          {() => { const m = () => model()!; return (
            <>
              <Action testID={`installed-runner-folder-change:${sid()}`} label="Change Folder…" variant="ghost"
                disabled={folderBusy() || !m().canChange || c.dialog()}
                accessibilityLabel={`Change the folder for ${props.space.name}`}
                onPress={() => { refused.set(null); void c.open(); }} />
              <If when={m().offerUseDefault}>
                <Action testID={`installed-runner-folder-default:${sid()}`} label="Use Default" variant="ghost"
                  disabled={!m().canUseDefault || folderBusy() || c.dialog()}
                  accessibilityLabel={`Use the default folder for ${props.space.name}`} viewRef={(node) => { opener = node; }}
                  onPress={() => { refused.set(null); confirming.set(true); }} />
              </If>
            </>
          ); }}
        </If>
        <If when={legacy()}>
          <LegacyFolderEditor space={props.space} pending={c.view() === null && !c.viewError()} custom={loaded() ? loaded()!.custom : chosenFolders()?.[sid()] !== undefined} shown={shown()} />
        </If>
      </Row>
      <If when={model()?.canUseDefault}>
        <ConfirmInline testID={`installed-runner-folder-default:${sid()}`} confirmLabel="Use Default" busyLabel="Resetting…"
          open={confirming()} onOpenChange={confirming.set} returnFocus={() => opener} busy={c.clearing()} disabled={folderBusy() || c.dialog()} variant="primary"
          message={`${props.space.name} goes back to this runner's default folder. ${FOLDER_CHANGE_EFFECT}`}
          scopeKey={c.view()?.revision ?? ""}
          onConfirm={() => { confirming.set(false); void c.useDefault().then(refused.set); }} />
      </If>
      <If when={shown()}>
        {(path) => (
          <Label variant="mono" lines={2} testID={`installed-runner-path:${sid()}`}>
            {path()}
          </Label>
        )}
      </If>
      <If when={model()?.path}>
        <Label variant="caption" color="muted" testID={`installed-runner-folder-chosen:${sid()}`}>Chosen folder</Label>
      </If>
      <If when={model()?.updateRequired || model()?.problem}>
        <Label variant="caption" color={model()?.problem ? "danger" : "muted"} testID={`installed-runner-folder-problem:${sid()}`}>
          {model()?.problem ? `Jobs fail until this is fixed: ${model()!.problem}` : model()!.summary}
        </Label>
      </If>
      <If when={refused()}>
        {(message) => <Label variant="caption" color="danger" testID={`installed-runner-folder-error:${sid()}`}>{message()}</Label>}
      </If>
      <If when={legacy() ? loaded()?.problem : null}>
        {(problem) => <Label variant="caption" color="danger" testID={`installed-runner-folder-problem:${sid()}`}>{`Jobs fail until this is fixed: ${problem()}`}</Label>}
      </If>
      <If when={folderErrors()[sid()]}>
        {(message) => <Label variant="caption" color="danger" testID={`installed-runner-folder-error:${sid()}`}>{message()}</Label>}
      </If>
      <FolderDialog controller={c} subject={props.space.name} testID={`installed-runner-folder-dialog:${sid()}`} />
    </Column>
  );
}

/** For a server that holds no folders: the launcher keeps the choice, typed as a path. */
function LegacyFolderEditor(props: { space: { id: string; name: string }; pending: boolean; custom: boolean; shown: string | null }) {
  const sid = () => props.space.id;
  const editing = signal(false);
  const draft = signal("");
  // A chosen folder may have stopped working: read it so its problem shows.
  effect(() => {
    if (chosenFolders()?.[sid()] !== undefined && !folders()[sid()]) untracked(() => void checkChosenFolder(sid()));
  });
  const save = async () => {
    if (await setRunnerFolder(sid(), draft())) editing.set(false);
  };
  return (
    <>
      <If when={!editing()}>
        <Action testID={`installed-runner-folder-change:${sid()}`} label="Change Folder…" variant="ghost" disabled={folderBusy() || props.pending}
          accessibilityLabel={`Change the folder for ${props.space.name}`}
          onPress={() => {
            draft.set(props.custom ? props.shown ?? "" : "");
            editing.set(true);
          }} />
      </If>
      <If when={props.custom}>
        <Action testID={`installed-runner-folder-default:${sid()}`} label="Use Default" busyLabel="Resetting…" variant="ghost"
          busy={installedBusy() === `folder-clear:${sid()}`} disabled={folderBusy() || props.pending}
          accessibilityLabel={`Use the default folder for ${props.space.name}`}
          onPress={() => void clearRunnerFolder(sid())} />
      </If>
      <If when={editing()}>
        <Column gap={2} testID={`installed-runner-folder-editor:${sid()}`}>
          <Field testID={`installed-runner-folder-input:${sid()}`} accessibilityLabel={`Folder for ${props.space.name}`}
            value={draft()} onChange={draft.set} placeholder="/full/path/to/folder" disabled={folderBusy()}
            onSubmit={() => void save()} />
          <Label variant="caption" color="muted">An existing folder. Not your home folder, a drive root, Metro's data folder, or another Space's folder.</Label>
          <Row gap={2}>
            <Action testID={`installed-runner-folder-save:${sid()}`} label="Save" busyLabel="Saving…" variant="primary" compact
              busy={installedBusy() === `folder-set:${sid()}`} disabled={folderBusy() || !draft().trim()}
              onPress={() => void save()} />
            <Action testID={`installed-runner-folder-cancel:${sid()}`} label="Cancel" variant="ghost" compact
              disabled={installedBusy() === `folder-set:${sid()}`} onPress={() => editing.set(false)} />
          </Row>
        </Column>
      </If>
    </>
  );
}

/**
 * With a server that holds folders, an entry still in the launcher's own
 * folder list is one the server couldn't take (it was imported silently
 * otherwise): its Space's jobs run nothing until it's applied or chosen again.
 * Shown only then; nothing appears for a clean import.
 */
function LeftoverFolders() {
  const names = () => serverHoldsFolders() === true ? Object.keys(chosenFolders() ?? {}).map(spaceNameOf) : [];
  return (
    <If when={names().length > 0}>
      <Column padX={4} padY={2}>
        <Banner variant="inline" tone="warning" testID="installed-runner-leftover-folders"
          title="Some Saved Folders Couldn't Be Applied"
          message={`Folders chosen on this computer before the Metro server kept them couldn't be applied for: ${names().join(", ")}. Jobs for those Spaces run nothing until the folder is applied, which Metro keeps trying, or you choose it again in the Space's runner settings.`} />
      </Column>
    </If>
  );
}

/** Folders chosen for Spaces this runner no longer serves still count as taken until cleared. */
function StaleFolders() {
  const stale = () => {
    const chosen = chosenFolders();
    const proof = verifiedDetached();
    // Only Spaces a complete, current scan proved this runner doesn't serve.
    if (serverHoldsFolders() === true) return [];
    if (!chosen || !proof || proof.serial !== installedFolderSnapshot() || proof.runnerId !== ownedInstalledRunner()?.id) return [];
    const attached = new Set(runnerSpaces().map((s) => s.id));
    return Object.entries(chosen).filter(([sid]) => proof.ids.has(sid) && !attached.has(sid)).map(([sid, folder]) => ({
      sid, folder, name: spaces().find((s) => s.id === sid)?.name ?? sid,
    }));
  };
  return (
    <If when={stale().length > 0}>
      <SettingRow label="Folders for Spaces It No Longer Serves" testID="installed-runner-stale-folders" stacked
        description="Other Spaces can't use these folders until you clear them.">
        <Column gap={2}>
          <Each of={stale()} key={(f) => f.sid}>
            {(f) => (
              <Column gap={1} testID={`installed-runner-stale-folder:${f().sid}`}>
                <Row align="center" gap={2} wrap>
                  <Column grow><Label variant="strong">{f().name}</Label></Column>
                  <Action testID={`installed-runner-stale-default:${f().sid}`} label="Use Default" busyLabel="Clearing…" variant="ghost"
                    busy={installedBusy() === `folder-clear:${f().sid}`} disabled={folderBusy()}
                    accessibilityLabel={`Clear the chosen folder for ${f().name}`}
                    onPress={() => void clearRunnerFolder(f().sid)} />
                </Row>
                <Label variant="mono" lines={2}>{f().folder}</Label>
                <If when={folderErrors()[f().sid]}>
                  {(message) => <Label variant="caption" color="danger">{message()}</Label>}
                </If>
              </Column>
            )}
          </Each>
        </Column>
      </SettingRow>
    </If>
  );
}

const attachBusy = () => runnerAttachBusy() || !!installedBusy() || !!runnerBusy();

export function createAttachSelection(listVisible: () => boolean) {
  const checked = signal<ReadonlySet<string>>(new Set());
  let initial = true;
  let previousRunnerId: string | undefined;
  let sameSession = sessionGuard();
  effect(() => {
    runnerSessionKey();
    const local = installedRunner();
    const runnerId = local?.runner?.id;
    const choice = installedRunnerChoice();
    const visible = eligibleSpaces();
    const changed = !sameSession() || (previousRunnerId !== undefined && previousRunnerId !== runnerId);
    sameSession = sessionGuard();
    previousRunnerId = runnerId;

    if (changed || (local && !runnerId)) {
      // A different or newly registered runner must not inherit defaults.
      initial = false;
      checked.set(new Set());
    } else if (initial && choice && listVisible()) {
      // Only default the first verified list shown to the user, even if empty.
      initial = false;
      checked.set(new Set(visible.map((s) => s.id)));
    } else {
      // Losing eligibility revokes the pick; a returning row needs a new pick.
      const before = untracked(checked);
      const kept = visible.filter((s) => before.has(s.id));
      if (kept.length !== before.size) checked.set(new Set(kept.map((s) => s.id)));
    }
  });
  return {
    checked,
    setChecked: (id: string, on: boolean) => {
      if (attachBusy() || !eligibleSpaces().some((s) => s.id === id)) return;
      const next = new Set(checked());
      if (on) next.add(id);
      else next.delete(id);
      checked.set(next);
    },
  };
}

type AttachSelection = ReturnType<typeof createAttachSelection>;

function AttachPicks(props: { picks: AttachSelection }) {
  const selected = () => eligibleSpaces().filter((s) => props.picks.checked().has(s.id)).map((s) => s.id);
  const state = () => {
    if (!installedFolderRefreshExhausted() && checkingInstalledScope() && !installedRunnerChoice()) return "Checking this computer's runner…";
    if (ownedInstalledRunner()?.attachIfEmpty === false) return "This server doesn't support attaching only to Spaces without a runner.";
    if (!installedRunnerChoice()) return "This computer's runner isn't available to attach for this account.";
    if (eligibleSpaces().length === 0) return spaces().some((s) => s.role === "owner" && s.runnerPaired === null)
      ? "Some runner assignments haven't been confirmed yet." : "Every Space you own has a runner.";
    return "Agents in the Spaces you choose work in their own folders on this computer.";
  };
  return (
    <SettingRow label="Spaces Without a Runner" description={state()} stacked testID="runner-attach-list">
      <If when={eligibleSpaces().length > 0}>
        <Column gap={2}>
          <Each of={eligibleSpaces()} key={(s) => s.id}>
            {(s) => <Checkbox testID={`runner-attach-pick:${s().id}`} label={s().name} checked={props.picks.checked().has(s().id)}
              disabled={attachBusy()} onChange={(checked) => props.picks.setChecked(s().id, checked)} />}
          </Each>
          <Action testID="runner-attach-many" label={`Attach to ${selected().length} ${selected().length === 1 ? "Space" : "Spaces"}`}
            variant="primary" busy={runnerAttachBusy()} busyLabel="Attaching…" disabled={attachBusy() || !selected().length}
            onPress={() => { if (!attachBusy()) void attachMany(selected()); }} />
        </Column>
      </If>
    </SettingRow>
  );
}
