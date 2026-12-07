import { announce, signal } from "nsh";
import type { ArchiveTarget } from "../api/archive";
import { archiveKey } from "../api/archive";
import { applyPageArchiveFlag } from "../pagesState";
import { apiClient, applyArchiveFlag, ApiError, describe, onSessionEnd, readHostedAccess, sessionGuard } from "../store";
import type { NavQuickAction } from "../ui/primitives";

export type ArchiveErrorOrigin = "sidebar" | "rail" | "chat-header" | "thread-pane" | "pages-home";
export const archiveError = signal("");
export const archiveErrorOrigin = signal<ArchiveErrorOrigin>("sidebar");
export function clearArchiveError() { archiveError.set(""); }
const pending = signal<ReadonlySet<string>>(new Set());
export const archiveBusy = (target: ArchiveTarget) => pending().has(archiveKey(target));

onSessionEnd(() => { pending.set(new Set()); archiveError.set(""); });

export function archiveProblem(error: unknown) {
  if (error instanceof ApiError && error.status === 404) return "This item or Archive isn't available on this server.";
  return describe(error, "Couldn't update Archive.");
}

/** Preserve the open conversation or Page: archive changes its list entry, not its access. */
export async function changeArchive(target: ArchiveTarget, archived: boolean): Promise<boolean> {
  const client = apiClient();
  if (!client || archiveBusy(target)) return false;
  const current = sessionGuard();
  const access = sessionGuard(target.kind === "space" ? target.id : target.spaceId);
  const key = archiveKey(target);
  pending.set(new Set([...pending(), key]));
  try {
    await readHostedAccess(client, () => client.setArchived(target, archived));
    if (!access()) return false;
    if (target.kind === "page") applyPageArchiveFlag(target.id, archived);
    else applyArchiveFlag(target.kind, target.id, target.spaceId, archived);
    announce(archived ? "Archived for you." : "Unarchived.");
    return true;
  } finally {
    if (current()) pending.set(new Set([...pending()].filter(id => id !== key)));
  }
}

export function archiveAction(target: ArchiveTarget, testID: string, archived = false, origin: ArchiveErrorOrigin = "sidebar"): NavQuickAction & { active: boolean } {
  return {
    id: testID,
    active: archived,
    label: archived ? "Unarchive" : "Archive",
    icon: archived ? "archive-restore" : "archive",
    disabled: archiveBusy(target),
    onPress: () => {
      const current = sessionGuard();
      archiveError.set("");
      void changeArchive(target, !archived).catch(error => {
        if (current()) {
          const message = archiveProblem(error);
          archiveErrorOrigin.set(origin);
          archiveError.set(message);
          announce(message);
        }
      });
    },
  };
}
