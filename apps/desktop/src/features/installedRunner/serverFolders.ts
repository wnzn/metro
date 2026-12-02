// Where this session's server keeps runner folders, for the built-in runner's
// rows. Since 0.7.5 the server holds each assignment's folder; a server before
// that holds none and the app's launcher keeps them in `folders.json`.
//
// - Known only from a read of a Space's runner view: `folder` is there on a
//   server that holds folders (for an attached runner), absent on an older one.
//   Nothing is guessed from a Space without a runner.
// - The launcher imports its old `folders.json` by itself, silently. What it
//   couldn't apply stays in that file and shows in its folder list
//   (`chosenFolders`): with a server that holds folders those are leftovers,
//   and the section says so. The launcher exposes nothing more about them.

import { signal } from "nsh";
import { ApiError } from "../../api/client";
import type { FolderView } from "../../api/spaces";
import { apiClient, onSessionEnd, spaces } from "../../store";

/** True: this server holds folders; false: it doesn't (older); null: not known yet. */
export const serverHoldsFolders = signal<boolean | null>(null);

onSessionEnd(() => serverHoldsFolders.set(null));

/** A runner view was read: remember what it says about where folders live. */
export function noteFolderView(view: FolderView) {
  if (view.folder) serverHoldsFolders.set(true);
  else if (view.attached && serverHoldsFolders() === null) serverHoldsFolders.set(false);
}

let probing = false;

/**
 * Learn where folders live from the Spaces named by leftover entries (a read,
 * a few at most), when no attached row has said yet. Quiet: a failure leaves
 * it unknown.
 */
export async function probeServerFolders(sids: readonly string[]): Promise<void> {
  const c = apiClient();
  if (!c || probing || serverHoldsFolders() !== null) return;
  probing = true;
  try {
    for (const sid of sids.slice(0, 3)) {
      if (serverHoldsFolders() !== null) return;
      try {
        noteFolderView(await c.spaceFolderRoutes(sid).view());
      } catch (error) {
        if (error instanceof ApiError && error.kind === "auth") return;
      }
    }
  } finally {
    probing = false;
  }
}

/** Names for Space ids (the id when the Space isn't in the list). */
export const spaceNameOf = (sid: string) => spaces().find((s) => s.id === sid)?.name ?? sid;
