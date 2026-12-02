// Change Folder…: a path field and a folder browser (directories only) fed by
// the assignment's `folders/browse` route. It takes a controller, so a Space's
// runner, the built-in runner's Space and (later) the Chat's runner all use
// the same dialog. Nothing loads on a timer: the browser reads when the dialog
// opens and when a directory is opened.

import { Action, ActionBar, Banner, Column, Field, FolderEntryRow, FolderList, Label, Modal } from "../../ui";
import { Breadcrumb } from "../../ui/inspector";
import { FOLDER_CHANGE_EFFECT, FOLDER_ORGANIZATION_NOTE, FOLDER_UNUSABLE, joinPath, pathCrumbs } from "./folderState";
import type { FolderController } from "./folderState";

export function FolderDialog(props: {
  controller: FolderController;
  /** What the folder is for, in the person's words: "this Space", "this Chat", "Acme". */
  subject: string;
  /** Prefix of every test id. */
  testID: string;
}) {
  const c = props.controller;
  const id = (name: string) => `${props.testID}-${name}`;
  const organization = () => c.view()?.organization === true;
  const crumbs = () => {
    const l = c.listing();
    return l ? pathCrumbs(l.path) : [];
  };
  return (
    <Modal testID={props.testID} open={c.dialog()} title="Change Folder" size="compact" onClose={c.close}>
      <Column pad={4} gap={3}>
        <Label heading variant="title">Change Folder</Label>
        <Label variant="caption" color="muted">{`Choose the folder on the runner's computer where agents work for ${props.subject}.`}</Label>
        <If when={organization()}>
          <Banner variant="inline" tone="warning" testID={id("organization")} message={FOLDER_ORGANIZATION_NOTE} />
        </If>
        <Field testID={id("input")} accessibilityLabel="Folder path" value={c.draft()} onChange={c.draft.set}
          placeholder="/full/path/to/folder" disabled={c.choosing()} onSubmit={() => void c.choose()} />
        <If when={crumbs().length > 0}>
          <Breadcrumb testID={id("path")} accessibilityLabel="Folder location"
            parts={crumbs().map((p, i, all) => ({
              label: p.label, testID: id(`crumb:${i}`),
              onPress: i < all.length - 1 ? () => void c.browse(p.path) : undefined,
            }))} />
        </If>
        <FolderList testID={id("list")}>
          <If when={c.browsing()}>
            <Label variant="caption" color="muted" testID={id("loading")}>Reading folders…</Label>
          </If>
          <If when={c.browsing() ? null : c.browseError()}>
            {(text) => (
              <Column gap={2} pad={2}>
                <Label variant="caption" color="danger" testID={id("browse-error")}>{text()}</Label>
                <Action testID={id("browse-retry")} label="Try Again" variant="ghost" compact onPress={() => void c.browse(undefined)} />
              </Column>
            )}
          </If>
          <If when={c.browsing() ? null : c.listing()}>
            {(l) => (
              <>
                <Each of={l().entries} key={(e) => e.name}>
                  {(e) => (
                    <FolderEntryRow testID={id(`entry:${e().name}`)} name={e().name} disabled={!e().usable} reason={FOLDER_UNUSABLE}
                      onPress={() => void c.browse(joinPath(l().path, e().name))} />
                  )}
                </Each>
                <If when={l().entries.length === 0}>
                  <Label variant="caption" color="muted" testID={id("empty")}>No folders in here.</Label>
                </If>
                <If when={l().truncated}>
                  <Label variant="caption" color="muted" testID={id("truncated")}>Only part of this list is shown. Type the path instead.</Label>
                </If>
              </>
            )}
          </If>
        </FolderList>
        <Label variant="caption" color="muted" testID={id("effect")}>{FOLDER_CHANGE_EFFECT}</Label>
        <If when={c.refusal()}>
          {(r) => (
            <Banner variant="inline" tone="danger" testID={id("refusal")} message={r().text}
              action={r().code === "assignment_changed"
                ? <Action testID={id("refresh")} label="Refresh" variant="ghost" onPress={() => void c.refresh()} /> : undefined} />
          )}
        </If>
        <ActionBar>
          <Action testID={id("cancel")} label="Cancel" variant="ghost" disabled={c.choosing()} onPress={c.close} />
          <Action testID={id("choose")} label="Choose" busyLabel="Choosing…" variant="primary" busy={c.choosing()}
            disabled={c.choosing() || !c.draft().trim() || !c.revision()} onPress={() => void c.choose()} />
        </ActionBar>
      </Column>
    </Modal>
  );
}
