// The Files tab's state: the files opened in a Space's runner workspace,
// the edits made to them and the save. Everything is in memory for this
// session only (never stored or sent anywhere but to the Space's runner by
// a Save): an edit survives switching tabs and minimizing the inspector,
// and is dropped on sign-out or when the Space goes away. A Save is checked
// against the version that was opened; a file that changed since is a
// conflict the person resolves (Reload or Overwrite), never a silent
// overwrite.

import { signal, untracked } from "nsh";
import { ApiError } from "../../api/client";
import type { FilePreview } from "../../api/inspector";
import { SAVE_FAILURES } from "../../api/inspector";
import type { SaveFailure } from "../../api/inspector";
import { apiClient, onSessionEnd, onSpacePurged, sessionGuard } from "../../store";
import { problemOf } from "./state";
import type { Problem } from "./state";

/** The most a save takes: `workspace.write`'s limit, in bytes of UTF-8. */
export const MAX_SAVE_BYTES = 1024 * 1024;

/** What a failed read or save means for the person: one short title and what to do. */
export type FilesProblem = { title: string; text: string; retry: boolean; runnerSettings?: boolean };

export function filesProblem(p: Problem): FilesProblem {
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

// ---------------------------------------------------------------- text

/** The line endings a file uses: CRLF only when every line break is one. The editor works in LF. */
export function eolOf(text: string): "\n" | "\r\n" {
  return text.includes("\r\n") && !/(?:^|[^\r])\n/.test(text) ? "\r\n" : "\n";
}

/** What the editor shows for a file's text. */
export const forEditor = (text: string) => text.replace(/\r\n/g, "\n");

/** What a save writes for the editor's text: the file's own line endings. */
export const forFile = (text: string, eol: "\n" | "\r\n") => eol === "\r\n" ? text.replace(/\r?\n/g, "\r\n") : text;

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

/** Why a save didn't happen: the file changed on the runner, the runner can't check that, or something else. */
export type SaveProblem =
  | { kind: "conflict" }
  | { kind: "unchecked" }
  | { kind: "error"; problem: FilesProblem };

export type OpenFile = {
  spaceId: string;
  path: string;
  /** The file as the runner last had it, as opened or last saved. */
  base: { text: string; sha256: string | null; size: number | null; editable: boolean; truncated: boolean };
  eol: "\n" | "\r\n";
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
export const isDirty = (f: OpenFile | null | undefined): boolean => !!f && f.text !== forEditor(f.base.text);

/** How many files in `spaceId` (every Space without it) have unsaved edits. */
export const unsavedCount = (spaceId?: string): number =>
  Object.values(files()).filter(f => (!spaceId || f.spaceId === spaceId) && isDirty(f)).length;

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
  files.set({
    ...untracked(files),
    [key]: {
      spaceId, path,
      base: { text: preview.text, sha256: preview.sha256, size: preview.size, editable: preview.editable, truncated: preview.truncated },
      eol: eolOf(preview.text), text: forEditor(preview.text),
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
  update(spaceId, path, f => ({ ...f, editing: false, text: forEditor(f.base.text), saved: false, problem: null }));

export const clearProblem = (spaceId: string, path: string) => update(spaceId, path, f => ({ ...f, problem: null }));

/** What a failed save is, as the tab explains it. */
export function saveProblem(error: unknown): SaveProblem {
  const code = error instanceof ApiError && error.details && typeof error.details === "object" && "code" in error.details
    ? (error.details as { code?: unknown }).code : undefined;
  const known = SAVE_FAILURES.find(c => c === code) as SaveFailure | undefined;
  if (known === "file_changed") return { kind: "conflict" };
  if (known === "conflict_check_unsupported") return { kind: "unchecked" };
  if (known === "file_too_large") {
    return { kind: "error", problem: { title: "Too large to save", text: "A file can be saved up to 1 MiB.", retry: false } };
  }
  if (known === "workspace_path_unavailable") {
    return { kind: "error", problem: { title: "Couldn't save this file", text: "It may be a folder or a link, not allowed, or not writable.", retry: false } };
  }
  const p = filesProblem(problemOf(error));
  return { kind: "error", problem: { ...p, title: p.title === "Can't open this" ? "Couldn't save this file" : p.title } };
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
  const content = forFile(f.text, f.eol);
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
    const saved = await client.saveSpaceFile(spaceId, path, content, checked ? f.base.sha256 : null);
    if (!same()) return false;
    update(spaceId, path, g => ({
      ...g, saving: false, saved: true, problem: null,
      // What the runner holds now; edits typed while it saved stay as unsaved ones.
      base: { ...g.base, text: content, sha256: saved.sha256, size: saved.bytes, editable: true, truncated: false },
    }));
    return true;
  } catch (error) {
    if (!same()) return false;
    update(spaceId, path, g => ({ ...g, saving: false, problem: saveProblem(error) }));
    return false;
  }
}
