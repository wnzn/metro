import { signal } from "nsh";
import type { SpaceRunner } from "../../api/client";
import { onSessionEnd, onSpacePurged } from "../../store";

/** Confirmed Settings writes only. They invalidate a composer read; they never supply its policy or revision. */
const changes = signal<ReadonlyMap<string, ReadonlyMap<string, number>>>(new Map());
export const settingsPolicyChanges = (spaceId: string) => changes().get(spaceId);

export const registeredPolicyKey = (runnerId: string) => `registered:${runnerId}`;
export function settingsPolicyKey(runner: SpaceRunner) {
  return runner.kind === "registered" ? registeredPolicyKey(runner.id) : `dedicated:${runner.assignmentRevision ?? ""}`;
}

export function noteSettingsPolicySaved(spaceIds: readonly string[], runner: string) {
  if (!spaceIds.length) return;
  const next = new Map(changes());
  for (const id of spaceIds) {
    const current = new Map(next.get(id));
    current.set(runner, (current.get(runner) ?? 0) + 1);
    next.set(id, current);
  }
  changes.set(next);
}

onSessionEnd(() => changes.set(new Map()));
onSpacePurged(id => {
  const next = new Map(changes());
  if (next.delete(id)) changes.set(next);
});
