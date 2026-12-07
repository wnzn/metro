// The Files tab's state: the files opened in a Space's runner workspace,
// the edits made to them and the save. Everything is in memory for this
// session only (never stored or sent anywhere but to the Space's runner by
// a Save): an edit survives switching tabs and minimizing the inspector,
// and is dropped on sign-out or when the Space goes away. A Save is checked
// against the version that was opened; a file that changed since is a
// conflict the person resolves (Reload or Overwrite), never a silent
// overwrite.

import { sentence } from "../../ui/titleCase";
import { signal, untracked } from "nsh";
import { ApiError } from "../../api/client";
import type { FilePreview } from "../../api/inspector";
import { SAVE_FAILURES } from "../../api/inspector";
import type { SaveFailure } from "../../api/inspector";
import { CHAT_SCOPE } from "../../api/chatRunner";
import { apiClient, onSessionEnd, onSpacePurged, sessionGuard } from "../../store";
import { chatCodeNote } from "../chatRunner/state";
import { problemOf } from "./state";
import type { Problem } from "./state";

/** The most a save takes: `workspace.write`'s limit, in bytes of UTF-8. */
export const MAX_SAVE_BYTES = 1024 * 1024;

/** What a failed read or save means for the person: one short title and what to do. */
export type FilesProblem = { title: string; text: string; retry: boolean; runnerSettings?: boolean };

export function filesProblem(p: Problem, subject: "folder" | "file" = "folder"): FilesProblem {
  if (p.offline) return { title: sentence("Metro didn't answer"), text: "Check your connection, then try again.", retry: true };
  // The Chat's own reasons (no folder, a stale one, a runner to update or still to report).
  const chat = p.status === 409 ? chatCodeNote(p.code ?? null) : null;
  if (chat) return { title: chat.title, text: chat.text, retry: !chat.settings && chat.title !== "Update the runner" };
  switch (p.status) {
    case 409: return /no runner/i.test(p.message)
      ? { title: sentence("No runner"), text: "Files live on the Space's runner. The owner can attach one.", retry: false, runnerSettings: true }
      : { title: sentence("The runner changed"), text: "The Space's runner was replaced or its token rotated. Try again.", retry: true };
    case 404: return { title: sentence("Not available"), text: "You may no longer be a member of this Space, or this server can't browse files.", retry: false };
    case 422: return subject === "file"
      ? { title: sentence("Can't open this"), text: "It may be missing, not allowed, or not UTF-8 text. Files only opens (and never rewrites) text it can read exactly.", retry: true }
      : { title: sentence("Can't open this"), text: "It may be missing, not allowed, or not that kind of item.", retry: true };
    case 429: return { title: sentence("The runner is busy"), text: "Too many requests are waiting. Try again in a moment.", retry: true };
    case 504: return { title: sentence("The runner didn't answer"), text: "It may be offline or busy. Try again when it's back.", retry: true };
    case 502: return { title: sentence("The runner's answer was unreadable"), text: "Try again. If it keeps happening, update the runner.", retry: true };
    case 400: return { title: sentence("Can't open this path"), text: "Paths stay inside the workspace.", retry: false };
    default: return { title: sentence("Couldn't load files"), text: "Try again in a moment.", retry: true };
  }
}

// ---------------------------------------------------------------- text

/**
 * How a file's bytes map to the editor's text, so a save changes only what
 * was edited. The editor works in LF with no byte order mark, so the file's
 * own line endings (one per line break, CRLF and LF may mix), its BOM and
 * whether it ends in a newline are kept here and put back on save.
 * `locked` is why a file can't be edited without changing something the
 * editor can't hold (null when it can).
 */
export type Layout = {
  bom: boolean;
  /** The text the editor shows: LF only, no BOM. */
  text: string;
  /** The editor's lines of `text`, as they were opened. */
  lines: string[];
  /** The ending after each line but the last (a file without a final newline has an empty last line only when it ends in one). */
  ends: ("\n" | "\r\n")[];
  /** What new line breaks use: CRLF when most of the file's do. */
  dominant: "\n" | "\r\n";
  locked: string | null;
};

export function layoutOf(file: string): Layout {
  const bom = file.startsWith("\uFEFF");
  const body = bom ? file.slice(1) : file;
  const lines: string[] = [];
  const ends: ("\n" | "\r\n")[] = [];
  let crlf = 0, start = 0;
  for (let i = 0; i < body.length; i++) {
    if (body[i] !== "\n") continue;
    const cr = i > start && body[i - 1] === "\r";
    lines.push(body.slice(start, cr ? i - 1 : i));
    ends.push(cr ? "\r\n" : "\n");
    if (cr) crlf++;
    start = i + 1;
  }
  lines.push(body.slice(start));
  let locked: string | null = null;
  // A lone CR (an old Mac line break) or a NUL can't be shown or kept by the editor.
  if (/\r(?!\n)/.test(body.replace(/\r\n/g, ""))) locked = "This file has old-style line breaks (a lone CR) that the editor can't keep, so it's shown read only.";
  else if (body.includes("\u0000")) locked = "This file contains NUL characters that the editor can't keep, so it's shown read only.";
  return { bom, text: lines.join("\n"), lines, ends, dominant: crlf * 2 > ends.length ? "\r\n" : "\n", locked };
}

/**
 * The file's bytes for the editor's `text`: lines that weren't edited keep
 * their own ending, the BOM and the (missing) final newline stay, and only
 * lines the edit added take the file's dominant ending.
 */
export function forFile(text: string, layout: Layout): string {
  const now = text.split("\n"), was = layout.lines;
  let head = 0;
  while (head < now.length && head < was.length && now[head] === was[head]) head++;
  let tail = 0;
  while (tail < now.length - head && tail < was.length - head && now[now.length - 1 - tail] === was[was.length - 1 - tail]) tail++;
  const endOf = (i: number): string => {
    if (i >= now.length - 1) return "";
    if (i < head) return layout.ends[i] ?? layout.dominant;
    if (i >= now.length - tail) return layout.ends[was.length - (now.length - i)] ?? layout.dominant;
    // Inside the edit: line for line when the count is the same, else the file's usual ending.
    return now.length === was.length ? layout.ends[i] ?? layout.dominant : layout.dominant;
  };
  let out = layout.bom ? "\uFEFF" : "";
  for (let i = 0; i < now.length; i++) out += now[i] + endOf(i);
  return out;
}

/** Bytes of `text` as UTF-8. */
export function utf8Length(text: string): number {
  let n = 0;
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i);
    if (c < 0x80) n += 1;
    else if (c < 0x800) n += 2;
    else if (c >= 0xd800 && c < 0xdc00 && i + 1 < text.length && (text.charCodeAt(i + 1) & 0xfc00) === 0xdc00) { n += 4; i++; }
    else n += 3;
  }
  return n;
}

// ---------------------------------------------------------------- open files

/** Why a save didn't happen: the file changed on the runner, the runner can't check that, nobody can say what happened, or something else. */
export type SaveProblem =
  | { kind: "conflict" }
  /** No answer came back: the runner may or may not have written the file. */
  | { kind: "unknown" }
  | { kind: "unchecked" }
  | { kind: "error"; problem: FilesProblem };

export type OpenFile = {
  spaceId: string;
  path: string;
  /** The file as the runner last had it, as opened or last saved. */
  base: { text: string; sha256: string | null; size: number | null; editable: boolean; truncated: boolean };
  /** How the file's bytes map to the editor's text (line endings, BOM). */
  layout: Layout;
  /** The editor's text (LF). */
  text: string;
  editing: boolean;
  saving: boolean;
  /** Saved just now, until the next edit. */
  saved: boolean;
  problem: SaveProblem | null;
};

export const fileKey = (spaceId: string, path: string) => `${spaceId}\u0001${path}`;

const files = signal<Record<string, OpenFile>>({});
onSessionEnd(() => files.set({}));
onSpacePurged(sid => files.set(Object.fromEntries(Object.entries(files()).filter(([, f]) => f.spaceId !== sid))));

export const openFileOf = (spaceId: string, path: string): OpenFile | null => files()[fileKey(spaceId, path)] ?? null;

/** Edits not saved yet. */
export const isDirty = (f: OpenFile | null | undefined): boolean => !!f && f.text !== f.layout.text;

/** How many files in `spaceId` (every Space without it) have unsaved edits. */
export const unsavedCount = (spaceId?: string): number =>
  Object.values(files()).filter(f => (!spaceId || f.spaceId === spaceId) && isDirty(f)).length;

/** The files with unsaved edits, as `space path` for the quit dialog (every Space). */
export const unsavedPaths = (): string[] => Object.values(files()).filter(isDirty).map(f => f.path);

function update(spaceId: string, path: string, change: (f: OpenFile) => OpenFile) {
  const key = fileKey(spaceId, path);
  const current = untracked(files)[key];
  if (current) files.set({ ...untracked(files), [key]: change(current) });
}

/**
 * A read answered: the file as opened. A file already open keeps its edits
 * and the version it was opened at; only a Reload (which drops it first)
 * takes the new text.
 */
export function adopt(spaceId: string, path: string, preview: FilePreview) {
  const key = fileKey(spaceId, path);
  if (untracked(files)[key]) return;
  const layout = layoutOf(preview.text);
  files.set({
    ...untracked(files),
    [key]: {
      spaceId, path,
      base: { text: preview.text, sha256: preview.sha256, size: preview.size, editable: preview.editable && layout.locked === null, truncated: preview.truncated },
      layout, text: layout.text,
      editing: false, saving: false, saved: false, problem: null,
    },
  });
}

/** Forgets a file: its edits and its version. */
export function drop(spaceId: string, path: string) {
  const key = fileKey(spaceId, path);
  const { [key]: _gone, ...rest } = untracked(files);
  files.set(rest);
}

export const startEditing = (spaceId: string, path: string) =>
  update(spaceId, path, f => f.base.editable ? { ...f, editing: true, saved: false, problem: null } : f);

export const setText = (spaceId: string, path: string, text: string) =>
  update(spaceId, path, f => f.editing && text !== f.text ? { ...f, text, saved: false } : f);

/** Back to read only: what was typed is thrown away. */
export const discardEdits = (spaceId: string, path: string) =>
  update(spaceId, path, f => ({ ...f, editing: false, text: f.layout.text, saved: false, problem: null }));

/** Forgets every open file of one scope (the Chat's, when its folder changed). */
export function dropScope(scope: string) {
  files.set(Object.fromEntries(Object.entries(untracked(files)).filter(([, f]) => f.spaceId !== scope)));
}

export const clearProblem = (spaceId: string, path: string) => update(spaceId, path, f => ({ ...f, problem: null }));

/** What a failed save is, as the tab explains it. */
export function saveProblem(error: unknown): SaveProblem {
  const code = error instanceof ApiError && error.details && typeof error.details === "object" && "code" in error.details
    ? (error.details as { code?: unknown }).code : undefined;
  const known = SAVE_FAILURES.find(c => c === code) as SaveFailure | undefined;
  if (known === "file_changed") return { kind: "conflict" };
  if (known === "conflict_check_unsupported") return { kind: "unchecked" };
  if (known === "file_too_large") {
    return { kind: "error", problem: { title: sentence("Too large to save"), text: "A file can be saved up to 1 MiB.", retry: false } };
  }
  if (known === "workspace_path_unavailable") {
    return { kind: "error", problem: { title: sentence("Couldn't save this file"), text: "It may be a folder or a link, not allowed, or not writable.", retry: false } };
  }
  // No answer, a timeout, a runner swapped while it ran, a server error: the job may have run.
  const status = error instanceof ApiError ? error.status : null;
  const silent = error instanceof ApiError && (error.kind === "timeout" || error.kind === "network");
  if (silent || status === 504 || status === 502 || (status !== null && status >= 500) || (status === 409 && known === "runner_changed")) return { kind: "unknown" };
  const p = filesProblem(problemOf(error));
  return { kind: "error", problem: { ...p, title: p.title === "Can't open this" ? sentence("Couldn't save this file") : p.title } };
}

/**
 * Saves the file on the Space's runner. Unless `overwrite`, the runner is
 * asked to write only if the file still has the version that was opened.
 * `canCheck` says whether this runner can do that (a runner older than 0.7.5
 * can't); if not, nothing is sent until the person confirms an overwrite.
 */
export async function save(spaceId: string, path: string, opts: { overwrite?: boolean; canCheck: boolean }): Promise<boolean> {
  const f = openFileOf(spaceId, path);
  const client = apiClient();
  if (!f || !client || f.saving || !f.editing) return false;
  const content = forFile(f.text, f.layout);
  if (utf8Length(content) > MAX_SAVE_BYTES) {
    update(spaceId, path, g => ({ ...g, problem: saveProblem(new ApiError("http", "too large", 413, { code: "file_too_large" })) }));
    return false;
  }
  const checked = !opts.overwrite && f.base.sha256 !== null;
  if (checked && !opts.canCheck) {
    update(spaceId, path, g => ({ ...g, problem: { kind: "unchecked" } }));
    return false;
  }
  const same = sessionGuard(spaceId);
  update(spaceId, path, g => ({ ...g, saving: true, problem: null }));
  try {
    const saved = spaceId === CHAT_SCOPE
      ? await client.saveChatFile(path, content, checked ? f.base.sha256 : null)
      : await client.saveSpaceFile(spaceId, path, content, checked ? f.base.sha256 : null);
    if (!same()) return false;
    update(spaceId, path, g => ({
      ...g, saving: false, saved: true, problem: null,
      // What the runner holds now; edits typed while it saved stay as unsaved ones.
      base: { ...g.base, text: content, sha256: saved.sha256, size: saved.bytes, editable: true, truncated: false },
      layout: layoutOf(content),
    }));
    return true;
  } catch (error) {
    if (!same()) return false;
    update(spaceId, path, g => ({ ...g, saving: false, problem: saveProblem(error) }));
    return false;
  }
}
