// An assignment's folder row: the folder it works in (a path for the owner,
// "Default" or "Custom folder" for anyone else), and the owner's Change
// Folder… and Use Default. It takes a controller, so a Space's runner and the
// built-in runner's Space use the same row.

import { effect, signal, untracked } from "nsh";
import type { ViewRef } from "nsh";
import { Action, Column, ConfirmInline, Label, Row, SettingRow } from "../../ui";
import { FolderDialog } from "./FolderDialog";
import { FOLDER_CHANGE_EFFECT, folderRowModel } from "./folderState";
import type { FolderController } from "./folderState";

/** A Space's "Folder" setting row (under the runner card). Renders nothing for a server that holds no folders. */
export function RunnerFolderRow(props: {
  controller: FolderController;
  owner: boolean;
  /** Where the folder is used, in words ("this Space"). */
  subject: string;
  /** Another press target is busy. */
  disabled?: boolean;
  testID?: string;
  /** Read the folder when the row appears (default); a page that already holds it passes false. */
  autoLoad?: boolean;
}) {
  const c = props.controller;
  const model = () => folderRowModel(c.view(), props.owner);
  // `If` keys on what `when` returns: a boolean, so reading the folder again never rebuilds the open dialog or a confirmation.
  const m = () => model()!;
  const id = (name: string) => `${props.testID ?? "runner-folder"}-${name}`;
  const refused = signal<string | null>(null);
  const confirming = signal(false);
  let opener: ViewRef | undefined;
  const busy = () => !!props.disabled || c.clearing() || c.dialog();
  // The row reads once when it appears; presses read it again.
  effect(() => {
    if (props.autoLoad !== false && !c.view() && !c.viewError()) untracked(() => void c.load());
  });
  return (
    <If when={model() !== null} else={
      <If when={c.viewError()}>
        {(text) => (
          <SettingRow label="Folder" description={text()} testID={props.testID ?? "runner-folder"}>
            <Action testID={id("retry")} label="Try Again" variant="ghost" onPress={() => void c.load()} />
          </SettingRow>
        )}
      </If>
    }>
      <>
          <SettingRow label="Folder" stacked testID={props.testID ?? "runner-folder"}
            description={props.owner ? "The folder on the runner's computer where agents work for this Space." : undefined}>
            <Column gap={1}>
              <Label variant="strong" testID={id("summary")}>{m().summary}</Label>
              <If when={m().path}>
                {(path) => <Label variant="mono" lines={2} testID={id("path")}>{path()}</Label>}
              </If>
              <If when={m().problem}>
                {(problem) => <Label variant="caption" color="danger" testID={id("problem")}>{`Jobs fail until this is fixed: ${problem()}`}</Label>}
              </If>
              <If when={refused()}>
                {(text) => <Label variant="caption" color="danger" testID={id("error")}>{text()}</Label>}
              </If>
            </Column>
            <If when={props.owner}>
              <Column gap={2}>
              <Row gap={2} wrap align="center">
                <Action testID={id("change")} label="Change Folder…" variant="secondary" compact disabled={!m().canChange || busy()}
                  accessibilityLabel={`Change the folder for ${props.subject}`}
                  onPress={() => { refused.set(null); void c.open(); }} />
                <If when={m().offerUseDefault}>
                  <Action testID={id("default")} label="Use Default" variant="secondary" compact disabled={!m().canUseDefault || busy()}
                    accessibilityLabel={`Use the default folder for ${props.subject}`} viewRef={(node) => { opener = node; }}
                    onPress={() => { refused.set(null); confirming.set(true); }} />
                </If>
              </Row>
              <If when={m().canUseDefault}>
                <ConfirmInline testID={id("default")} confirmLabel="Use Default" busyLabel="Resetting…"
                  open={confirming()} onOpenChange={confirming.set} returnFocus={() => opener} busy={c.clearing()} disabled={busy()} variant="primary"
                  message={`${props.subject[0]!.toUpperCase()}${props.subject.slice(1)} goes back to the runner's default folder. ${FOLDER_CHANGE_EFFECT}`}
                  scopeKey={c.view()?.revision ?? ""}
                  onConfirm={() => { confirming.set(false); void c.useDefault().then((text) => refused.set(text)); }} />
              </If>
              </Column>
            </If>
          </SettingRow>
          <FolderDialog controller={c} subject={props.subject} testID={id("dialog")} />
      </>
    </If>
  );
}
