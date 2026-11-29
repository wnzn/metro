// The Files tab (Spaces only): the Space's runner workspace, read only.
// Every read is a list or read job on the Space's own runner, as the person
// asking; the server checks membership and the runner assignment each time
// and never falls back to another runner or its own disk. A preview shows
// text only, cut at the server's limit.

import { signal } from "nsh";
import type { FileEntry, FileListing, FilePreview, SpaceCapabilities } from "../../api/inspector";
import { Action, Column, Label, Row } from "../../ui";
import { Breadcrumb, EntryRow, InspectorBody, InspectorButton, InspectorNote, PreviewText } from "../../ui/inspector";
import { onSessionEnd } from "../../store";
import { openSpaceSettings } from "../space/spaceSettingsState";
import { formatBytes } from "./format";
import { resource } from "./state";
import type { InspectorTarget, Loaded, Problem } from "./state";

/** The folder each Space's Files tab shows, for this session (not saved). */
const folders = signal<Record<string, string>>({});
// Paths only (the server rechecks each read), but none outlive the session.
onSessionEnd(() => folders.set({}));

const join = (dir: string, name: string) => dir === "." ? name : `${dir}/${name}`;
const parentOf = (path: string) => { const i = path.lastIndexOf("/"); return i < 0 ? "." : path.slice(0, i); };

/** What a failed read means for the person: one short title and what to do. */
export function filesProblem(p: Problem): { title: string; text: string; retry: boolean; runnerSettings?: boolean } {
  if (p.offline) return { title: "Metro didn't answer", text: "Check your connection, then try again.", retry: true };
  switch (p.status) {
    case 409: return /no runner/i.test(p.message)
      ? { title: "No runner", text: "Files live on the Space's runner. The owner can attach one.", retry: false, runnerSettings: true }
      : { title: "The runner changed", text: "The Space's runner was replaced or its token rotated. Try again.", retry: true };
    case 404: return { title: "Not available", text: "You may no longer be a member of this Space, or this server can't browse files.", retry: false };
    case 422: return { title: "Can't open this", text: "It may be missing, not allowed, or not that kind of item.", retry: true };
    case 429: return { title: "The runner is busy", text: "Too many requests are waiting. Try again in a moment.", retry: true };
    case 504: return { title: "The runner didn't answer", text: "It may be offline or busy. Try again when it's back.", retry: true };
    case 502: return { title: "The runner's answer was unreadable", text: "Try again. If it keeps happening, update the runner.", retry: true };
    case 400: return { title: "Can't open this path", text: "Paths stay inside the workspace.", retry: false };
    default: return { title: "Couldn't load files", text: "Try again in a moment.", retry: true };
  }
}

export function FilesTab(props: { target: Extract<InspectorTarget, { kind: "room" }>; caps: Loaded<SpaceCapabilities> | null }) {
  const sid = () => props.target.spaceId;
  const folder = () => folders()[sid()] ?? ".";
  const setFolder = (path: string) => { folders.set({ ...folders(), [sid()]: path }); file.set(null); };
  const file = signal<string | null>(null);
  /** Read even while the runner shows offline: the user asked to. */
  const tryAnyway = signal(false);
  const runner = () => props.caps?.data?.runner;
  const offline = () => !!props.caps?.data && (!runner() || !runner()!.online) && !tryAnyway();
  const listing = resource<FileListing>({
    key: () => offline() ? null : `files:${sid()}:${folder()}`,
    load: (c, signal) => c.spaceFiles(sid(), folder(), signal),
  });
  const preview = resource<FilePreview>({
    key: () => { const f = file(); return f ? `file:${sid()}:${f}` : null; },
    load: (c, signal) => c.spaceFileContent(sid(), file()!, signal),
  });
  const crumbs = () => {
    const parts = folder() === "." ? [] : folder().split("/");
    const at = (i: number) => parts.slice(0, i + 1).join("/");
    return [
      { label: "Workspace", onPress: parts.length || file() ? () => setFolder(".") : undefined, testID: "files-crumb:root" },
      ...parts.map((p, i) => ({ label: p, onPress: i < parts.length - 1 || file() ? () => setFolder(at(i)) : undefined, testID: `files-crumb:${at(i)}` })),
      ...(file() ? [{ label: file()!.slice(file()!.lastIndexOf("/") + 1) }] : []),
    ];
  };
  return (
    <InspectorBody testID="inspector-files">
      <Row align="center" gap={1}>
        <Column grow><Breadcrumb testID="files-path" accessibilityLabel={`Path: ${file() ?? folder()}`} parts={crumbs()} /></Column>
        <InspectorButton glyph="refresh" testID="files-refresh" accessibilityLabel="Refresh"
          onPress={() => (file() ? preview : listing).refresh()} />
      </Row>
      <If when={!props.caps?.data || props.caps.data.runner ? null : true}>
        <InspectorNote testID="files-no-runner" title="No runner" text="Files live on the Space's runner. The owner can attach one.">
          <If when={props.target.owner}>
            <Action compact testID="files-runner-settings" label="Runner settings" onPress={() => openSpaceSettings(sid(), "runner")} />
          </If>
        </InspectorNote>
      </If>
      <If when={runner() && offline()}>
        <InspectorNote testID="files-offline" title="The runner is offline" text={`${runner()!.name} isn't connected. Files show up when it's back.`}>
          <Action compact testID="files-try-anyway" label="Try anyway" onPress={() => tryAnyway.set(true)} />
        </InspectorNote>
      </If>
      <If when={file()} else={<Listing value={listing.value()} onOpen={(e) => e.type === "dir" ? setFolder(join(folder(), e.name)) : file.set(join(folder(), e.name))}
        onUp={folder() === "." ? undefined : () => setFolder(parentOf(folder()))} onRetry={listing.refresh} spaceId={sid()} owner={props.target.owner} />}>
        <Preview value={preview.value()} onBack={() => file.set(null)} onRetry={preview.refresh} />
      </If>
      <Label variant="caption" color="muted">Read only. The runner reads files as its own user.</Label>
    </InspectorBody>
  );
}

function ProblemNote(props: { problem: Problem; onRetry: () => void; spaceId: string; owner: boolean; testID: string }) {
  const p = () => filesProblem(props.problem);
  return (
    <InspectorNote testID={props.testID} tone={p().retry ? "danger" : "muted"} title={p().title} text={p().text}>
      <If when={p().retry}><Action compact testID={`${props.testID}-retry`} label="Try again" onPress={props.onRetry} /></If>
      <If when={p().runnerSettings && props.owner}>
        <Action compact testID={`${props.testID}-runner`} label="Runner settings" onPress={() => openSpaceSettings(props.spaceId, "runner")} />
      </If>
    </InspectorNote>
  );
}

function Listing(props: { value: Loaded<FileListing> | null; onOpen: (e: FileEntry) => void; onUp?: () => void; onRetry: () => void; spaceId: string; owner: boolean }) {
  const data = () => props.value?.data;
  const entries = () => {
    const list = data()?.entries ?? [];
    return [...list.filter(e => e.type === "dir"), ...list.filter(e => e.type !== "dir")];
  };
  return (
    <Column gap={1} testID="files-listing">
      <If when={props.value?.state === "error" ? props.value.problem : null}>
        {p => <ProblemNote testID="files-error" problem={p()} onRetry={props.onRetry} spaceId={props.spaceId} owner={props.owner} />}
      </If>
      <If when={props.value?.state === "loading" && !data()}>
        <InspectorNote testID="files-loading" title="Asking the runner…" />
      </If>
      <If when={data() && props.value?.state !== "error"}>
        <If when={props.onUp}>
          {up => <EntryRow testID="files-up" glyph="folder" title=".." accessibilityLabel="Up one folder" onPress={() => up()()} />}
        </If>
        <Each of={entries()} key={e => `${e.type}:${e.name}`}>
          {e => (
            <EntryRow testID={`files-entry:${e().name}`} glyph={e().type === "dir" ? "folder" : "file"} mono
              title={e().type === "dir" ? `${e().name}/` : e().name}
              detail={e().type === "file" && e().size !== null ? formatBytes(e().size!) : e().type === "symlink" ? "Link (not followed)" : undefined}
              accessibilityLabel={e().type === "dir" ? `Open folder ${e().name}` : `Preview ${e().name}`}
              onPress={e().type === "dir" || e().type === "file" ? () => props.onOpen(e()) : undefined} />
          )}
        </Each>
        <If when={entries().length === 0}>
          <Label variant="caption" color="muted" testID="files-empty">This folder is empty.</Label>
        </If>
        <If when={data()!.truncated}>
          <Label variant="caption" color="muted" testID="files-truncated">Showing the first entries only.</Label>
        </If>
      </If>
    </Column>
  );
}

function Preview(props: { value: Loaded<FilePreview> | null; onBack: () => void; onRetry: () => void }) {
  const data = () => props.value?.data;
  return (
    <Column gap={2} testID="files-preview">
      <Row><Action compact variant="ghost" edgeAligned testID="files-preview-back" label="Back to folder" onPress={props.onBack} /></Row>
      <If when={props.value?.state === "error" ? props.value.problem : null}>
        {p => <ProblemNote testID="files-preview-error" problem={p()} onRetry={props.onRetry} spaceId="" owner={false} />}
      </If>
      <If when={props.value?.state === "loading" && !data()}>
        <InspectorNote testID="files-preview-loading" title="Reading the file…" />
      </If>
      <If when={data() && props.value?.state !== "error" ? data() : null}>
        {d => (
          <Column gap={2}>
            <If when={d().truncated}>
              <Label variant="caption" color="muted" testID="files-preview-truncated">Showing the first 256 KB of this file.</Label>
            </If>
            <If when={d().text.length > 0} else={<Label variant="caption" color="muted">This file is empty.</Label>}>
              <PreviewText testID="files-preview-text" text={d().text} />
            </If>
          </Column>
        )}
      </If>
    </Column>
  );
}
