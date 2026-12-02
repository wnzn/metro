// The personal Chat's runner as the app knows it: one read of
// `GET /v1/chat/runner` (the runner, its chosen folder, and what the Chat's
// tools can do now), kept for the session. It's read once when the Chat
// opens and again after a change (Settings writes the answer it got back
// with `setChatRunnerView`), when the app comes back into use, and when the
// Files or Tasks tab opens. A Chat has no default folder: whatever can't be
// used is said by `chatWorkspaceNote`, never replaced.
//
// Owner only (it's your Chat), so nothing here is shared or sent anywhere
// but to the server that holds the Chat.

import { batch, signal, untracked } from "nsh";
import type { ChatRunnerView, ChatWorkspaceState } from "../../api/chatRunner";
import { apiClient, isAborted, onSessionEnd, readHostedAccess, sessionGuard } from "../../store";

type Read = { view: ChatRunnerView; at: number } | null;

const current = signal<Read>(null);
const failure = signal<string | null>(null);
const reading = signal(false);
/** Tasks listed while the tasks tool is off or can't run: they keep the tab (set by the inspector). */
export const chatTasksSeen = signal(false);

/**
 * Counts the times the Chat's runner or folder changed under what was open
 * (another runner, another folder, detached). Open files belong to one
 * folder, so the Files tab drops them when this moves.
 */
export const chatFolderEpoch = signal(0);
const identity = (v: ChatRunnerView | null) => v ? `${v.runner?.id ?? ""}|${v.assignmentRevision}|${v.folder.kind === "chosen" ? v.folder.path : v.folder.kind}` : "";
let lastIdentity = "";
function keep(view: ChatRunnerView | null) {
  const id = identity(view);
  if (lastIdentity && id !== lastIdentity) chatFolderEpoch.set(untracked(chatFolderEpoch) + 1);
  lastIdentity = id;
}

let inflight: Promise<void> | null = null;
let seq = 0;
const FRESH_MS = 5_000;

onSessionEnd(() => {
  seq++;
  inflight = null;
  lastIdentity = "";
  batch(() => { current.set(null); failure.set(null); reading.set(false); chatTasksSeen.set(false); });
});

/** The last answer; null until read (or after sign-out). */
export const chatRunnerView = (): ChatRunnerView | null => current()?.view ?? null;
export const chatRunnerLoaded = () => current() !== null;
export const chatRunnerReading = () => reading();
/** Why the last read failed (the answer before it stays). */
export const chatRunnerFailure = () => failure();

/** A change's own answer (attach, detach, folder), so the next read isn't needed. */
export function setChatRunnerView(view: ChatRunnerView) {
  seq++;
  keep(view);
  batch(() => { current.set({ view, at: Date.now() }); failure.set(null); });
}

/** Reads the Chat's runner; joins a read in flight and skips a fresh answer unless `force`. */
export function loadChatRunner(force = false): Promise<void> {
  const c = apiClient();
  if (!c) return Promise.resolve();
  const last = untracked(current);
  if (inflight && !force) return inflight;
  if (!force && last && Date.now() - last.at < FRESH_MS) return Promise.resolve();
  const same = sessionGuard();
  const mine = ++seq;
  reading.set(true);
  let run: Promise<void> | undefined;
  run = (async () => {
    try {
      const view = await readHostedAccess(c, () => c.getChatRunner());
      if (!same() || mine !== seq) return;
      keep(view);
      batch(() => { current.set({ view, at: Date.now() }); failure.set(null); });
    } catch (error) {
      if (!same() || mine !== seq || isAborted(error)) return;
      failure.set(error instanceof Error ? error.message : "Couldn't read the Chat's runner.");
    } finally {
      if (inflight === run) inflight = null;
      if (mine === seq) reading.set(false);
    }
  })();
  inflight = run;
  return run;
}

// ---------------------------------------------------------------- what the Chat can use

export const chatHasRunner = () => !!current()?.view.runner;
export const chatWorkspaceState = (): ChatWorkspaceState | null => current()?.view.workspace.state ?? null;
/** The Chat's runner and folder can browse and run right now. */
export const chatWorkspaceReady = () => chatWorkspaceState() === "ready";

/** The tasks tool is on and the Chat's runner can run it now. */
export const chatTasksAvailable = () => !!current()?.view.workspace.tools.find(t => t.id === "workspace.tasks")?.available;

/**
 * Whether the inspector offers a Chat tab: Files needs a runner on the Chat
 * (the tab itself says what's missing); Tasks also needs the tasks tool, or
 * tasks already listed.
 */
export function chatTabAvailable(tab: "files" | "tasks"): boolean {
  if (!chatHasRunner()) return false;
  return tab === "files" || chatTasksAvailable() || chatTasksSeen();
}

/** Why the Chat's workspace can't be used, in words (null when it can, or isn't known yet). */
export function chatWorkspaceNote(): { title: string; text: string; settings: boolean } | null {
  const view = chatRunnerView();
  if (!view) return null;
  const w = view.workspace;
  const reason = w.reason ? `${w.reason.charAt(0).toUpperCase()}${w.reason.slice(1)}${/[.!?]$/.test(w.reason) ? "" : "."}` : null;
  switch (w.state) {
    case "ready": return null;
    case "no_runner": return { title: "Your Chat has no runner", text: "Attach one in Settings to browse its files and run commands.", settings: true };
    case "needs_folder": return { title: "Choose a folder for your Chat", text: "A Chat has no default folder. Choose the folder its runner may use in Settings.", settings: true };
    case "stale_folder": return {
      title: "The Chat's folder can't be used now",
      text: view.folder.kind === "stale" ? `${view.folder.problem} Choose another folder in Settings; Metro won't fall back to a default.` : reason ?? "Choose another folder in Settings.",
      settings: true,
    };
    case "update_required": return { title: "Update the runner", text: "This runner is too old to use a chosen folder. Update it, then try again.", settings: false };
    case "waiting_for_runner": return { title: "Waiting for the runner", text: reason ?? "The runner hasn't reported yet. Files and tasks show up when it connects.", settings: false };
  }
}

/** A 409 code from a Chat files route, as the same notes. */
export function chatCodeNote(code: string | null): { title: string; text: string; settings: boolean } | null {
  switch (code) {
    case "runner_not_configured": return { title: "Your Chat has no runner", text: "Attach one in Settings to browse its files.", settings: true };
    case "needs_folder": return { title: "Choose a folder for your Chat", text: "A Chat has no default folder. Choose the folder its runner may use in Settings.", settings: true };
    case "stale_folder": return { title: "The Chat's folder can't be used now", text: "Choose another folder in Settings; Metro won't fall back to a default.", settings: true };
    case "update_required": return { title: "Update the runner", text: "This runner is too old to use a chosen folder. Update it, then try again.", settings: false };
    case "waiting_for_runner": return { title: "Waiting for the runner", text: "The runner hasn't reported yet. Files show up when it connects.", settings: false };
    default: return null;
  }
}
