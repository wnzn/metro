// The Files tab (Spaces only): the Space's runner workspace. Every read and
// every save is one list, read or write job on the Space's own runner, as the
// person asking; the server checks membership and the runner assignment each
// time and never falls back to another runner or its own disk.
//
// A folder lists on the left and the open file shows beside it (on a narrow
// tab, one at a time). Text opens read only in a code view with line
// numbers, highlighting and find; Edit unlocks it, and Save (or Ctrl/Cmd+S)
// writes it. Any member of the Space may save. A save names the version the
// person opened, so a file that changed meanwhile is a conflict they settle
// (Reload or Overwrite), never a silent overwrite. Binary and cut files
// stay preview only, with the reason.

import { sentence } from "../../ui/titleCase";
import { effect, keymap, localeSettings, signal, untracked } from "nsh";
import { CHAT_SCOPE } from "../../api/chatRunner";
import type { FileEntry, FileListing, FilePreview, SpaceCapabilities } from "../../api/inspector";
import { Action, ActionBar, Banner, Column, Label, Row, Toggle } from "../../ui";
import { CodeView, FileRow, FilesLayout, FindBar, FileTag, SortBar } from "../../ui/files";
import type { CodeViewHandle } from "../../ui/files";
import { binaryReason } from "../../ui/fileTypes";
import { Breadcrumb, InspectorBody, InspectorButton, InspectorNote } from "../../ui/inspector";
import { onSessionEnd } from "../../store";
import { clockFor } from "../chatTime";
import { chatFolderEpoch, chatRunnerReading, chatRunnerView, chatWorkspaceNote, loadChatRunner } from "../chatRunner/state";
import { openSpaceSettings } from "../space/spaceSettingsState";
import { formatBytes, formatFileTime } from "./format";
import { adopt, discardEdits, drop, dropScope, filesProblem, isDirty, openFileOf, save, setText, startEditing, unsavedCount, clearProblem } from "./filesState";
import type { FilesProblem } from "./filesState";
import { resource } from "./state";
import type { InspectorTarget, Loaded, Problem } from "./state";
import { ExpandButton } from "./WebTab";
import type { WebExpand } from "./WebTab";

export { filesProblem } from "./filesState";

/** The folder each Space's Files tab shows, and the file open in it, for this session (not saved). */
const folders = signal<Record<string, string>>({});
const selected = signal<Record<string, string | null>>({});
const sorting = signal<Sort>({ key: "name", descending: false });
const wrapLines = signal(false);
// Paths only (the server rechecks each read), but none outlive the session.
onSessionEnd(() => { folders.set({}); selected.set({}); });

const join = (dir: string, name: string) => dir === "." ? name : `${dir}/${name}`;
const parentOf = (path: string) => { const i = path.lastIndexOf("/"); return i < 0 ? "." : path.slice(0, i); };
const baseName = (path: string) => path.slice(path.lastIndexOf("/") + 1);

// ---------------------------------------------------------------- sorting

export type SortKey = "name" | "size" | "modified";
export type Sort = { key: SortKey; descending: boolean };
const SORTS: readonly { value: SortKey; label: string }[] = [
  { value: "name", label: "Name" }, { value: "size", label: "Size" }, { value: "modified", label: "Modified" },
];

/** Names compare ignoring case, with runs of digits read as numbers (a2 before a10). Done by hand: a host's own collation can't be relied on. */
export function naturalCompare(a: string, b: string): number {
  const chunks = (s: string) => s.toLowerCase().match(/\d+|\D+/g) ?? [];
  const x = chunks(a), y = chunks(b);
  for (let i = 0; i < Math.min(x.length, y.length); i++) {
    if (x[i] === y[i]) continue;
    const digits = /^\d/.test(x[i]!) && /^\d/.test(y[i]!);
    if (digits) {
      const d = Number(x[i]) - Number(y[i]);
      if (d !== 0) return d;
      continue;
    }
    return x[i]! < y[i]! ? -1 : 1;
  }
  return x.length - y.length || (a < b ? -1 : a > b ? 1 : 0);
}

/** Folders first, then the rest by `sort` (what lacks a value goes last). */
export function sortEntries(entries: readonly FileEntry[], sort: Sort): FileEntry[] {
  const sign = sort.descending ? -1 : 1;
  const byName = (a: FileEntry, b: FileEntry) => naturalCompare(a.name, b.name);
  const number = (a: number | null, b: number | null): number => a === null && b === null ? 0 : a === null ? 1 : b === null ? -1 : sign * (a - b);
  const within = (a: FileEntry, b: FileEntry) => {
    if (sort.key === "size") return number(a.size, b.size) || byName(a, b);
    if (sort.key === "modified") return number(a.modified, b.modified) || byName(a, b);
    return sign * byName(a, b);
  };
  // Folders have no size: by name, whichever way the size sorts.
  const dirs = entries.filter(e => e.type === "dir").sort(sort.key === "size" ? byName : within);
  const rest = entries.filter(e => e.type !== "dir").sort(within);
  return [...dirs, ...rest];
}

// ---------------------------------------------------------------- the tab

/**
 * `target` is a Space room or thread (its runner's workspace, any member may
 * save) or the personal Chat (the Chat's folder on its runner, its own default until one is chosen, only
 * its owner). The same tab serves both: only the routes and the words differ.
 */
export function FilesTab(props: { target: Extract<InspectorTarget, { kind: "room" | "chat" }>; caps: Loaded<SpaceCapabilities> | null; expand?: WebExpand }) {
  const chat = () => props.target.kind === "chat";
  const sid = () => props.target.kind === "room" ? props.target.spaceId : CHAT_SCOPE;
  const owner = () => props.target.kind === "room" ? props.target.owner : true;
  const folder = () => folders()[sid()] ?? ".";
  const file = () => selected()[sid()] ?? null;
  const setFile = (path: string | null) => selected.set({ ...selected(), [sid()]: path });
  const setFolder = (path: string) => { folders.set({ ...folders(), [sid()]: path }); setFile(null); };
  /** Read even while the runner shows offline: the user asked to. */
  const tryAnyway = signal(false);
  const spaceRunner = () => props.caps?.data?.runner;
  const chatView = () => chatRunnerView();
  /** The runner as this tab names it: a Space's capabilities, or the Chat's own runner. */
  const runner = (): { name: string; online: boolean } | null | undefined => chat()
    ? chatView()?.runner : spaceRunner();
  // The Chat's folder isn't usable yet (stale, runner to update or still to report): say so, ask for nothing.
  const blocked = () => chat() ? (chatView() ? chatWorkspaceNote() : { title: sentence("Reading your Chat's runner…"), text: "", settings: false }) : null;
  const known = () => chat() ? !!chatView() : !!props.caps?.data;
  const offline = () => known() && !blocked() && (!runner() || !runner()!.online) && !tryAnyway();
  // A Chat's runner view says whether it can check a save (`files_check`); a server that doesn't say is asked anyway, and an older
  // runner's 409 `conflict_check_unsupported` is shown as the same unchecked-save choice.
  const canCheck = () => chat() ? chatView()?.filesCheck !== false : spaceRunner()?.filesCheck === true;
  const clock = () => clockFor(localeSettings());
  const split = signal(false);

  const listing = resource<FileListing>({
    key: () => offline() || blocked() ? null : `files:${sid()}:${folder()}`,
    load: (c, signal) => chat() ? c.chatFiles(folder(), signal) : c.spaceFiles(sid(), folder(), signal),
  });
  const preview = resource<FilePreview>({
    // A file that is never text is not asked for.
    key: () => { const f = file(); return f && !offline() && !blocked() && !binaryReason(baseName(f)) ? `file:${sid()}:${f}` : null; },
    load: (c, signal) => chat() ? c.chatFileContent(file()!, signal) : c.spaceFileContent(sid(), file()!, signal),
  });
  // A read's answer becomes the open file (its edits and version live in filesState).
  effect(() => {
    const v = preview.value();
    const f = file();
    if (v && v.state === "ready" && v.data && f && v.key === `file:${sid()}:${f}`) adopt(sid(), f, v.data);
  });

  // What was asked while edits are unsaved, until the person answers.
  const leave = signal<{ go: () => void } | null>(null);
  const open = () => openFileOf(sid(), file() ?? "");
  // Leaving a file ends its editing and forgets its version: opening it again reads it afresh.
  const guarded = (go: () => void) => {
    const was = file();
    const done = () => { go(); if (was && file() !== was) drop(sid(), was); };
    const f = was ? open() : null;
    if (f && isDirty(f)) leave.set({ go: done }); else done();
  };
  const reload = () => { const f = file(); if (f) { drop(sid(), f); preview.refresh(); } };
  // The Chat's runner or folder changed: open files belonged to the old folder.
  const folderChanged = signal(false);
  let epoch = untracked(chatFolderEpoch);
  effect(() => {
    const now = chatFolderEpoch();
    if (!chat() || now === epoch) { epoch = now; return; }
    epoch = now;
    untracked(() => {
      dropScope(CHAT_SCOPE);
      selected.set({ ...selected(), [CHAT_SCOPE]: null });
      folders.set({ ...folders(), [CHAT_SCOPE]: "." });
      folderChanged.set(true);
    });
  });
  const refresh = () => {
    if (chat()) void loadChatRunner(true);
    folderChanged.set(false);
    listing.refresh();
    const f = open();
    if (f && !isDirty(f)) reload();
  };
  const doSave = (overwrite = false) => { const f = file(); return f ? save(sid(), f, { overwrite, canCheck: canCheck() }) : Promise.resolve(false); };

  // Ctrl/Cmd+S saves the file being edited; Ctrl/Cmd+F finds in it.
  effect(() => {
    const f = open();
    if (!f?.editing) return;
    return keymap.bind("mod+s", () => { void doSave(); }, { when: "always" });
  });
  const find = signal<{ query: string } | null>(null);
  const matches = signal<{ count: number; current: number | null; error: string | null } | null>(null);
  let code: CodeViewHandle | null = null;
  effect(() => {
    if (!file() || !open()) return;
    return keymap.bind("mod+f", () => find.set(find() ?? { query: "" }), { when: "always" });
  });
  effect(() => { file(); find.set(null); matches.set(null); });

  const crumbs = () => {
    const parts = folder() === "." ? [] : folder().split("/");
    const at = (i: number) => parts.slice(0, i + 1).join("/");
    return [
      { label: chat() ? "Chat Folder" : "Workspace", onPress: parts.length || file() ? () => guarded(() => setFolder(".")) : undefined, testID: "files-crumb:root" },
      ...parts.map((p, i) => ({ label: p, onPress: i < parts.length - 1 || file() ? () => guarded(() => setFolder(at(i))) : undefined, testID: `files-crumb:${at(i)}` })),
    ];
  };

  return (
    <Column grow testID="inspector-files">
      <Row align="center" gap={1} padX={3} padY={2}>
        <Column grow><Breadcrumb testID="files-path" accessibilityLabel={`Path: ${file() ?? folder()}`} parts={crumbs()} /></Column>
        <ExpandButton expand={props.expand ?? null} />
        <InspectorButton glyph="refresh" testID="files-refresh" accessibilityLabel="Refresh" onPress={refresh} />
      </Row>
      <If when={chat() ? null : !props.caps?.data || props.caps.data.runner ? null : true}>
        <InspectorNote testID="files-no-runner" title="No runner" text="Files live on the Space's runner. The owner can attach one.">
          <If when={props.target.kind === "room" && props.target.owner}>
            <Action compact testID="files-runner-settings" label="Runner Settings" onPress={() => openSpaceSettings(sid(), "runner")} />
          </If>
        </InspectorNote>
      </If>
      <If when={blocked()}>
        {note => (
          <InspectorNote testID="files-chat-reason" title={note().title} text={note().text || undefined}>
            <If when={note().title !== "Reading your Chat's runner…"}>
              <Action compact testID="files-chat-recheck" label="Check Again" busy={chatRunnerReading()} busyLabel="Checking…" onPress={() => void loadChatRunner(true)} />
            </If>
          </InspectorNote>
        )}
      </If>
      <If when={folderChanged() && !blocked()}>
        <InspectorNote testID="files-folder-changed" title="The Chat's folder changed" text="Open files were closed, with any edits that weren't saved." />
      </If>
      <If when={runner() && offline()}>
        <InspectorNote testID="files-offline" title="The runner is offline" text={`${runner()!.name} isn't connected. Files show up when it's back.`}>
          <Action compact testID="files-try-anyway" label="Try Anyway" onPress={() => tryAnyway.set(true)} />
        </InspectorNote>
      </If>
      <If when={!blocked()}>
      <FilesLayout testID="files-layout" detailOpen={!!file()} onSplit={split.set}
        list={
          <Listing value={listing.value()} sort={sorting()} onSort={key => sorting.set(sorting().key === key ? { key, descending: !sorting().descending } : { key, descending: false })}
            selected={file() ? baseName(file()!) : null} folder={folder()} clock={clock()} spaceId={sid()} owner={owner()} chat={chat()} blocked={!!blocked()}
            onOpen={e => guarded(() => e.type === "dir" ? setFolder(join(folder(), e.name)) : setFile(join(folder(), e.name)))}
            onUp={folder() === "." ? undefined : () => guarded(() => setFolder(parentOf(folder())))} onRetry={listing.refresh} />
        }
        detail={
          <Detail path={file()} preview={preview.value()} spaceId={sid()} split={split()} canCheck={canCheck()} leave={leave()}
            find={find()} matches={matches()} wrap={wrapLines()}
            onWrap={wrapLines.set} onBack={() => guarded(() => setFile(null))} onRetry={preview.refresh} onReload={reload}
            onSave={doSave} onAsk={() => leave.set({ go: () => {} })} onFind={q => find.set(q)} onMatches={matches.set} onHandle={h => { code = h; }} findNext={() => code?.next()} findPrevious={() => code?.previous()}
            onLeave={(answer) => {
              const pending = leave();
              leave.set(null);
              if (!pending || answer === "keep") return;
              const f = file();
              if (answer === "discard") { if (f) discardEdits(sid(), f); pending.go(); return; }
              void doSave().then(ok => { if (ok) pending.go(); });
            }} />
        } />
      </If>
      <If when={!blocked()}><Row padX={3} padY={2}>
        <Label variant="caption" color="muted" testID="files-note">
          {chat() ? "Only you can save files here, in your Chat's folder. The runner reads and writes files as its own user."
            : "Anyone in this Space can save files here. The runner reads and writes files as its own user."}
        </Label>
      </Row></If>
    </Column>
  );
}

// ---------------------------------------------------------------- the list

function ProblemNote(props: { problem: Problem | FilesProblem; file?: boolean; onRetry: () => void; spaceId: string; owner: boolean; testID: string }) {
  const space = () => props.spaceId !== "" && props.spaceId !== CHAT_SCOPE;
  const p = (): FilesProblem => "title" in props.problem ? props.problem : filesProblem(props.problem, props.file ? "file" : "folder");
  return (
    <InspectorNote testID={props.testID} tone={p().retry ? "danger" : "muted"} title={p().title} text={p().text}>
      <If when={p().retry}><Action compact testID={`${props.testID}-retry`} label="Try Again" onPress={props.onRetry} /></If>
      <If when={p().runnerSettings && props.owner && space()}>
        <Action compact testID={`${props.testID}-runner`} label="Runner Settings" onPress={() => openSpaceSettings(props.spaceId, "runner")} />
      </If>
    </InspectorNote>
  );
}

function Listing(props: {
  value: Loaded<FileListing> | null; sort: Sort; onSort: (key: SortKey) => void; selected: string | null; folder: string;
  clock: ReturnType<typeof clockFor>; spaceId: string; owner: boolean; chat: boolean; blocked: boolean;
  onOpen: (e: FileEntry) => void; onUp?: () => void; onRetry: () => void;
}) {
  const data = () => props.value?.data;
  const entries = () => sortEntries(data()?.entries ?? [], props.sort);
  const detail = (e: FileEntry) => {
    const parts: string[] = [];
    if (e.type === "file" && e.size !== null) parts.push(formatBytes(e.size));
    if (e.type === "symlink") parts.push("Link (not followed)");
    if (e.modified !== null) parts.push(formatFileTime(e.modified, Date.now(), props.clock));
    return parts.join(" · ") || undefined;
  };
  return (
    <Column grow testID="files-listing">
      <If when={(entries().length > 0)}><Row padX={3} padY={1}>
        <SortBar testID="files-sort" options={SORTS} value={props.sort.key} descending={props.sort.descending} onChange={props.onSort} />
      </Row></If>
      <InspectorBody>
        <If when={props.value?.state === "error" ? props.value.problem : null}>
          {p => <ProblemNote testID="files-error" problem={p()} onRetry={props.onRetry} spaceId={props.spaceId} owner={props.owner} />}
        </If>
        <If when={props.value?.state === "loading" && !data()}>
          <InspectorNote testID="files-loading" title="Asking the runner…" />
        </If>
        <If when={data() && props.value?.state !== "error"}>
          <Column>
            <If when={props.onUp}>
              {up => <FileRow testID="files-up" kind="dir" name=".." accessibilityLabel="Up one folder" onPress={() => up()()} />}
            </If>
            <Each of={entries()} key={e => `${e.type}:${e.name}`}>
              {e => (
                <FileRow testID={`files-entry:${e().name}`} kind={e().type === "dir" ? "dir" : e().type === "file" ? "file" : e().type === "symlink" ? "link" : "other"}
                  name={e().name} detail={detail(e())} selected={e().type === "file" && props.selected === e().name}
                  unsaved={e().type === "file" && isDirty(openFileOf(props.spaceId, join(props.folder, e().name)))}
                  accessibilityLabel={e().type === "dir" ? `Open folder ${e().name}` : `Open ${e().name}`}
                  onPress={e().type === "dir" || e().type === "file" ? () => props.onOpen(e()) : undefined} />
              )}
            </Each>
          </Column>
          <If when={entries().length === 0}>
            <InspectorNote testID="files-empty" title="This folder is empty"
              text={props.chat ? "Files the agent or you create on the runner show up in this list." : "Files the agents or people on the runner create here show up in this list."} />
          </If>
          <If when={data()!.truncated}>
            <Label variant="caption" color="muted" testID="files-truncated">Showing the first entries only.</Label>
          </If>
        </If>
      </InspectorBody>
    </Column>
  );
}

// ---------------------------------------------------------------- the open file

function readOnlyReason(base: { editable: boolean; truncated: boolean; sha256: string | null }, locked: string | null): string | null {
  if (base.editable) return null;
  if (locked) return locked;
  if (base.truncated) return "This file is longer than 1 MiB, so it's shown read only.";
  if (base.sha256 === null) return "This Metro server can't save files yet. Update it to edit.";
  return "This file can't be edited.";
}

function Detail(props: {
  path: string | null; preview: Loaded<FilePreview> | null; spaceId: string; split: boolean; canCheck: boolean;
  leave: { go: () => void } | null; find: { query: string } | null; matches: { count: number; current: number | null; error: string | null } | null; wrap: boolean;
  onWrap: (on: boolean) => void; onBack: () => void; onRetry: () => void; onReload: () => void; onSave: (overwrite?: boolean) => Promise<boolean>;
  onFind: (q: { query: string } | null) => void; onMatches: (m: { count: number; current: number | null; error: string | null }) => void;
  onHandle: (h: CodeViewHandle) => void; findNext: () => void; findPrevious: () => void;
  onLeave: (answer: "save" | "discard" | "keep") => void;
  /** Ask what to do with the unsaved edits (nowhere to go yet). */
  onAsk: () => void;
}) {
  const name = () => baseName(props.path ?? "");
  const f = () => props.path ? openFileOf(props.spaceId, props.path) : null;
  const binary = () => props.path ? binaryReason(name()) : null;
  return (
    <If when={props.path} else={
      <InspectorNote testID="files-pick" title="Select a file" text="Text files open here. Press Edit to change one, then Save." />
    }>
      <Column grow gap={2} pad={2} testID="files-preview">
        <Row align="center" gap={2}>
          <If when={!props.split}>
            <InspectorButton glyph="back" testID="files-preview-back" accessibilityLabel="Back to Folder" tooltip="Back to Folder" onPress={props.onBack} />
          </If>
          <Column grow><Label variant="strong" lines={1} testID="files-file-name">{name()}</Label></Column>
          <If when={f() && isDirty(f())}><FileTag tone="warning" label="Unsaved" testID="files-unsaved" /></If>
          <If when={f() && !f()!.editing}><FileTag tone="neutral" label="Read Only" testID="files-readonly" /></If>
          <If when={f()?.saved && !isDirty(f())}><FileTag tone="success" label="Saved" testID="files-saved" /></If>
        </Row>
        <If when={props.leave}>
          <Banner variant="inline" tone="warning" testID="files-leave" title="Unsaved changes"
            message={`${name()} has changes that aren't saved.`}>
            <ActionBar>
              <Action compact variant="primary" testID="files-leave-save" label="Save and Continue" onPress={() => props.onLeave("save")} />
              <Action compact variant="destructive" testID="files-leave-discard" label="Discard and Continue" onPress={() => props.onLeave("discard")} />
              <Action compact variant="ghost" testID="files-leave-keep" label="Keep Editing" onPress={() => props.onLeave("keep")} />
            </ActionBar>
          </Banner>
        </If>
        <If when={binary()}>
          {reason => <InspectorNote testID="files-binary" title="Preview only" text={reason()} />}
        </If>
        <If when={!binary() && props.preview?.state === "error" && !f() ? props.preview.problem : null}>
          {p => <ProblemNote testID="files-preview-error" file problem={p()} onRetry={props.onRetry} spaceId="" owner={false} />}
        </If>
        <If when={!binary() && !f() && props.preview?.state !== "error"}>
          <InspectorNote testID="files-preview-loading" title="Reading the file…" />
        </If>
        <If when={!binary() ? f() : null}>
          {file => <Open file={file} {...props} />}
        </If>
      </Column>
    </If>
  );
}

function Open(props: Parameters<typeof Detail>[0] & { file: () => NonNullable<ReturnType<typeof openFileOf>> }) {
  const f = props.file;
  const dirty = () => isDirty(f());
  const reason = () => readOnlyReason(f().base, f().layout.locked);
  const problem = () => f().problem;
  return (
    <>
      <Row align="center" gap={1} wrap>
        <If when={f().editing} else={
          <>
            <Action compact variant="primary" testID="files-edit" label="Edit" disabled={!f().base.editable} onPress={() => startEditing(props.spaceId, f().path)} />
            <Action compact variant="ghost" testID="files-reload" label="Reload" onPress={props.onReload} />
          </>
        }>
          <Action compact variant="primary" testID="files-save" label="Save" busy={f().saving} busyLabel="Saving…" disabled={!dirty()}
            onPress={() => { void props.onSave(); }} />
          <Action compact variant={dirty() ? "destructive" : "ghost"} testID="files-discard" label={dirty() ? "Discard Changes" : "Done"}
            onPress={() => {
              if (dirty()) props.onAsk();
              else discardEdits(props.spaceId, f().path);
            }} />
        </If>
        <Action compact variant="ghost" testID="files-find" label="Find" onPress={() => props.onFind(props.find ? null : { query: "" })} />
        <Toggle testID="files-wrap" label="Wrap" showLabel checked={props.wrap} onChange={props.onWrap} />
      </Row>
      <If when={!f().editing && reason()}>
        {r => <Label variant="caption" color="muted" testID="files-readonly-reason">{r()}</Label>}
      </If>
      <If when={problem()?.kind === "conflict"}>
        <Banner variant="inline" tone="warning" testID="files-conflict" title="This file changed on the runner"
          message="Someone, or an agent, saved it after you opened it. Reload to see their version (your edits are dropped), or overwrite it with yours.">
          <ActionBar>
            <Action compact variant="primary" testID="files-conflict-reload" label="Reload" onPress={props.onReload} />
            <Action compact variant="destructive" testID="files-conflict-overwrite" label="Overwrite" onPress={() => { void props.onSave(true); }} />
            <Action compact variant="ghost" testID="files-conflict-keep" label="Keep Editing" onPress={() => clearProblem(props.spaceId, f().path)} />
          </ActionBar>
        </Banner>
      </If>
      <If when={problem()?.kind === "unknown"}>
        <Banner variant="inline" tone="warning" testID="files-unknown" title="Not sure whether this saved"
          message="Metro didn't hear back from the runner, so the file may or may not have been written. Reload to see what's there now (your edits are dropped), or save again: if the first save did land, Metro says the file changed instead of overwriting it.">
          <ActionBar>
            <Action compact variant="primary" testID="files-unknown-reload" label="Reload" onPress={props.onReload} />
            <Action compact variant="secondary" testID="files-unknown-again" label="Save Again" onPress={() => { void props.onSave(); }} />
            <Action compact variant="ghost" testID="files-unknown-keep" label="Keep Editing" onPress={() => clearProblem(props.spaceId, f().path)} />
          </ActionBar>
        </Banner>
      </If>
      <If when={problem()?.kind === "unchecked"}>
        <Banner variant="inline" tone="warning" testID="files-unchecked" title="This runner can't check for changes"
          message="It's older than Metro 0.7.5, so Metro can't tell whether the file changed since you opened it. Saving replaces whatever is there now.">
          <ActionBar>
            <Action compact variant="destructive" testID="files-unchecked-overwrite" label="Overwrite Anyway" onPress={() => { void props.onSave(true); }} />
            <Action compact variant="ghost" testID="files-unchecked-cancel" label="Cancel" onPress={() => clearProblem(props.spaceId, f().path)} />
          </ActionBar>
        </Banner>
      </If>
      <If when={(() => { const p = problem(); return p && p.kind === "error" ? p.problem : null; })()}>
        {p => (
          <Banner variant="inline" tone="danger" testID="files-save-error" title={p().title} message={p().text}>
            <ActionBar>
              <Action compact variant="ghost" testID="files-save-error-dismiss" label="Dismiss" onPress={() => clearProblem(props.spaceId, f().path)} />
            </ActionBar>
          </Banner>
        )}
      </If>
      <If when={props.find}>
        {q => (
          <FindBar testID="files-find-bar" query={q().query} onQuery={query => props.onFind({ query })}
            count={props.matches?.count ?? null} current={props.matches?.current ?? null} error={props.matches?.error}
            onNext={props.findNext} onPrevious={props.findPrevious} onClose={() => props.onFind(null)} />
        )}
      </If>
      <If when={f().base.truncated}>
        <Label variant="caption" color="muted" testID="files-preview-truncated">Showing the first part of this file.</Label>
      </If>
      <If when={f().text.length > 0 || f().editing} else={<Label variant="caption" color="muted" testID="files-preview-empty">This file is empty.</Label>}>
        <CodeView testID="files-preview-text" fileName={baseName(f().path)} value={f().text} readOnly={!f().editing} wrap={props.wrap}
          find={props.find} onMatches={props.onMatches} handle={props.onHandle}
          onChange={text => setText(props.spaceId, f().path, text)} />
      </If>
      <If when={f().layout.locked === null && (f().layout.ends.includes("\r\n") || f().layout.bom)}>
        <Label variant="caption" color="muted" testID="files-eol">
          {[f().layout.ends.includes("\r\n") ? (f().layout.ends.includes("\n") ? "Each line keeps its own ending (CRLF and LF)" : "Windows line endings (CRLF)") : "", f().layout.bom ? "a byte order mark" : ""]
            .filter(Boolean).join(" and ")} stay as they are when you save.
        </Label>
      </If>
    </>
  );
}

/** Files with edits not saved yet in this Space, for the tab's attention mark. */
export const unsavedFiles = (spaceId: string) => unsavedCount(spaceId);
