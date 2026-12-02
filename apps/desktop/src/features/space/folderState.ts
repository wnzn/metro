// What an assignment's folder row and its Change Folder… dialog know and do.
// One controller per place a folder can be chosen: it takes the routes as
// data (a Space's runner, the built-in runner's Space, the Chat's), so
// the same row and dialog serve them all.
//
// - Everything happens on a press: the dialog reads the assignment and lists
//   a directory when it opens and again when a directory is opened; nothing
//   polls.
// - Choose names the assignment revision the dialog read when it opened. If
//   the assignment moved meanwhile the server says 409 and nothing changes.
// - The server's refusal is shown as it said it. A chosen folder that can't
//   be used never turns into the default one here.
// - A path is host data: the owner sees it, a member only "Default" or
//   "Custom folder". Nothing here logs one.

import { batch, signal } from "nsh";
import { ApiError } from "../../api/client";
import { FOLDER_UPDATE_REQUIRED, folderRefusal } from "../../api/spaces";
import type { FolderListing, FolderRefusal, FolderRoutes, FolderView } from "../../api/spaces";
import { sessionGuard } from "../../store";

// ---------------------------------------------------------------- the row

export type FolderRowModel = {
  /** One line of what the row says (no path). */
  summary: string;
  /** The chosen folder, for the owner only. */
  path: string | null;
  /** Why a chosen folder can't be used, in the server's words. */
  problem: string | null;
  updateRequired: boolean;
  /** Change Folder… */
  canChange: boolean;
  /** Use Default is offered (enabled or not): a custom folder is chosen, and the assignment has a default (a Space's and a Chat's do). */
  offerUseDefault: boolean;
  /** Use Default is enabled. */
  canUseDefault: boolean;
};

/** The row for `view`, or null when the server holds no folders (nothing to show). */
export function folderRowModel(view: FolderView | null, owner: boolean, hasClear = true): FolderRowModel | null {
  if (!view || !view.folder || !view.attached) return null;
  const f = view.folder;
  const updateRequired = view.support === "unsupported";
  const usable = owner && !updateRequired && view.support !== "none" && view.revision !== null;
  const custom = f.custom;
  const stale = f.custom && f.stale;
  const base = {
    path: owner && f.custom && !f.stale ? f.path : null,
    problem: f.custom && f.stale ? f.problem || "This folder can't be used any more." : null,
    updateRequired,
    canChange: usable,
    offerUseDefault: owner && custom && hasClear,
    canUseDefault: usable && custom && hasClear,
  };
  if (updateRequired) return { ...base, summary: FOLDER_UPDATE_REQUIRED };
  if (stale) return { ...base, summary: "Custom folder that can't be used" };
  if (!custom) return { ...base, summary: "Default" };
  return { ...base, summary: "Custom folder" };
}

/** What choosing or clearing a folder does, said before the person confirms. */
export const FOLDER_CHANGE_EFFECT =
  "Changing the folder moves no files. Jobs running now fail, and live background tasks end.";
export const FOLDER_ORGANIZATION_NOTE =
  "This is an organization runner. Its operator can see everything in the folder you choose, and may limit which folders can be chosen.";
export const FOLDER_UNUSABLE = "Metro can't use this folder.";

// ---------------------------------------------------------------- paths

/** A path as pressable parts, root first: `/home/me` → Root, home, me; `C:\Users` → C:\, Users. */
export function pathCrumbs(path: string): { label: string; path: string }[] {
  if (!path) return [];
  const windows = /^[A-Za-z]:[\\/]/.test(path) || path.startsWith("\\\\");
  if (windows) {
    const sep = path.includes("\\") ? "\\" : "/";
    const parts = path.split(/[\\/]+/).filter(Boolean);
    if (!parts.length) return [];
    const head = path.startsWith("\\\\") ? `\\\\${parts[0]}` : parts[0]!;
    const rest = path.startsWith("\\\\") ? parts.slice(1) : parts.slice(1);
    const out = [{ label: path.startsWith("\\\\") ? head : `${head}${sep}`, path: path.startsWith("\\\\") ? head : `${head}${sep}` }];
    let acc = head;
    for (const p of rest) {
      acc = `${acc}${sep}${p}`;
      out.push({ label: p, path: acc });
    }
    return out;
  }
  const out = [{ label: "Root", path: "/" }];
  let acc = "";
  for (const p of path.split("/").filter(Boolean)) {
    acc = `${acc}/${p}`;
    out.push({ label: p, path: acc });
  }
  return out;
}

/** The directory `name` under `path`, in `path`'s own separator style. */
export function joinPath(path: string, name: string): string {
  const sep = path.includes("\\") && !path.includes("/") ? "\\" : "/";
  return path.endsWith(sep) ? `${path}${name}` : `${path}${sep}${name}`;
}

// ---------------------------------------------------------------- the dialog

export type FolderChange = { folder: string | null };

export type FolderController = ReturnType<typeof createFolderController>;

/**
 * One assignment's folder: the last view read (its revision), the dialog and
 * Use Default. `changed` runs after the server confirmed a change so the page
 * can read the assignment again (a folder change moves its revision).
 */
export function createFolderController(
  routes: () => FolderRoutes, changed: (c: FolderChange) => void | Promise<void>, onView?: (view: FolderView) => void,
) {
  const view = signal<FolderView | null>(null);
  const viewError = signal<string | null>(null);
  const dialog = signal(false);
  const draft = signal("");
  const listing = signal<FolderListing | null>(null);
  const browsing = signal(false);
  const browseError = signal<string | null>(null);
  const choosing = signal(false);
  const clearing = signal(false);
  const refusal = signal<FolderRefusal | null>(null);
  /** The revision the open dialog was opened at. */
  const revision = signal<string | null>(null);
  let seq = 0;
  let live = sessionGuard();

  const current = (mine: number) => mine === seq && live();
  const ownText = (error: unknown) => error instanceof ApiError && error.kind === "aborted" ? null : folderRefusal(error);

  /** Read the assignment (on a press or when the row appears). */
  async function load(): Promise<FolderView | null> {
    const mine = ++seq;
    live = sessionGuard();
    try {
      const v = await routes().view();
      if (!current(mine)) return null;
      batch(() => { view.set(v); viewError.set(null); });
      onView?.(v);
      return v;
    } catch (error) {
      if (current(mine) && !(error instanceof ApiError && error.kind === "aborted")) viewError.set("Couldn't read this folder.");
      return null;
    }
  }

  async function browse(path?: string): Promise<void> {
    const mine = ++seq;
    const guard = live;
    browsing.set(true);
    browseError.set(null);
    try {
      const l = await routes().browse(path);
      if (mine !== seq || !guard()) return;
      batch(() => {
        listing.set(l);
        draft.set(l.path);
        refusal.set(null);
      });
    } catch (error) {
      if (mine !== seq || !guard()) return;
      const r = ownText(error);
      if (r) batch(() => { browseError.set(r.text); listing.set(null); });
    } finally {
      browsing.set(false);
    }
  }

  /** Change Folder… was pressed: read the assignment, then list its starting folder. */
  async function open(): Promise<void> {
    if (dialog()) return;
    const v = await load();
    if (!v) return;
    batch(() => {
      dialog.set(true);
      refusal.set(null);
      listing.set(null);
      browseError.set(null);
      revision.set(v.revision);
      const f = v.folder;
      draft.set(f && f.custom && !f.stale && f.path ? f.path : "");
    });
    await browse(undefined);
  }

  function close() {
    seq++;
    batch(() => { dialog.set(false); browsing.set(false); choosing.set(false); listing.set(null); refusal.set(null); browseError.set(null); });
  }

  /** The assignment changed under the open dialog: read it again and start from its starting folder. */
  async function refresh(): Promise<void> {
    const v = await load();
    if (!v) return;
    batch(() => { revision.set(v.revision); refusal.set(null); });
    await browse(undefined);
  }

  async function choose(): Promise<void> {
    const folder = draft().trim();
    const rev = revision();
    if (choosing() || !rev) return;
    if (!folder) {
      refusal.set({ status: null, text: "Enter the full path of an existing folder.", code: null });
      return;
    }
    const mine = ++seq;
    const guard = live;
    choosing.set(true);
    refusal.set(null);
    try {
      const done = await routes().choose(folder, rev);
      if (mine !== seq || !guard()) return;
      batch(() => { dialog.set(false); choosing.set(false); });
      await changed({ folder: done.folder });
      await load();
    } catch (error) {
      if (mine !== seq || !guard()) return;
      const r = ownText(error);
      if (r) refusal.set(r);
    } finally {
      choosing.set(false);
    }
  }

  /** Use Default was confirmed. Returns the server's refusal text, if any. */
  async function useDefault(): Promise<string | null> {
    const clear = routes().clear;
    const rev = view()?.revision ?? null;
    if (!clear || !rev || clearing()) return null;
    const mine = ++seq;
    const guard = live;
    clearing.set(true);
    try {
      await clear(rev);
      if (mine !== seq || !guard()) return null;
      await changed({ folder: null });
      await load();
      return null;
    } catch (error) {
      if (mine !== seq || !guard()) return null;
      const r = ownText(error);
      if (r?.code === "assignment_changed") await load();
      return r?.text ?? null;
    } finally {
      clearing.set(false);
    }
  }

  return { view, viewError, dialog, draft, listing, browsing, browseError, choosing, clearing, refusal, revision, load, browse, open, close, refresh, choose, useDefault };
}
