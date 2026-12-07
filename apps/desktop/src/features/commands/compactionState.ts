import { batch, signal } from "nsh";
import { ApiError } from "../../api/client";
import type { CompactionPrefs } from "../../api/client";
import { apiClient, me, onSessionEnd, onTransientClear, place, readHostedAccess, sessionGuard, settingsSection } from "../../store";

export const compactionSaved = signal<CompactionPrefs | null>(null);
export const compactionAuto = signal(true);
export const compactionPercent = signal("70");
export const compactionProblem = signal<string | null>(null);
export const compactionNotice = signal(false);
export const compactionBusy = signal(false);
export const compactionUnsupported = signal(false);

let loadSeq = 0;

function accept(prefs: CompactionPrefs) {
  batch(() => {
    compactionSaved.set(prefs);
    compactionAuto.set(prefs.auto);
    compactionPercent.set(String(prefs.at_percent));
  });
}

export async function loadCompaction(): Promise<void> {
  const account = me();
  const client = apiClient();
  const seq = ++loadSeq;
  const current = sessionGuard();
  const valid = () => seq === loadSeq && current() && me() === account;
  batch(() => {
    compactionSaved.set(null);
    compactionBusy.set(false);
    compactionProblem.set(null);
    compactionNotice.set(false);
    compactionUnsupported.set(false);
  });
  if (!account || !client) return;
  try {
    const prefs = await readHostedAccess(client, () => client.compactionPrefs());
    if (valid()) accept(prefs);
  } catch (error) {
    if (!valid()) return;
    if (error instanceof ApiError && (error.status === 404 || error.status === 405)) compactionUnsupported.set(true);
    else compactionProblem.set("Couldn't load summary settings.");
  }
}

export function compactionValid(): boolean {
  return /^\d{2}$/.test(compactionPercent()) && Number(compactionPercent()) >= 40 && Number(compactionPercent()) <= 90;
}

export function compactionDirty(): boolean {
  const s = compactionSaved();
  if (!s) return false;
  return compactionAuto() !== s.auto || compactionPercent() !== String(s.at_percent);
}

export function editCompactionAuto(value: boolean) {
  batch(() => {
    compactionNotice.set(false);
    compactionAuto.set(value);
  });
}

export function editCompactionPercent(value: string) {
  batch(() => {
    compactionNotice.set(false);
    compactionPercent.set(value);
  });
}

export function revertCompaction() {
  const s = compactionSaved();
  batch(() => {
    if (s) {
      compactionAuto.set(s.auto);
      compactionPercent.set(String(s.at_percent));
    }
    compactionProblem.set(null);
    compactionNotice.set(false);
  });
}

export async function saveCompaction(): Promise<boolean> {
  const client = apiClient();
  if (!client || !compactionSaved() || !compactionDirty() || !compactionValid() || compactionBusy()) return false;
  const sameSession = sessionGuard();
  const account = me();
  const valid = () => sameSession() && me() === account;
  batch(() => {
    compactionBusy.set(true);
    compactionProblem.set(null);
    compactionNotice.set(false);
  });
  try {
    const prefs = await readHostedAccess(client, () => client.compactionPrefs({ auto: compactionAuto(), at_percent: Number(compactionPercent()) }));
    if (valid()) {
      accept(prefs);
      compactionNotice.set(true);
      return true;
    }
    return false;
  } catch {
    if (valid()) compactionProblem.set("Couldn't save summary settings. Try again.");
    return false;
  } finally {
    if (valid()) compactionBusy.set(false);
  }
}

onTransientClear(() => {
  if (place() !== "settings" || settingsSection() !== "models") return;
  loadSeq++;
  revertCompaction();
});

onSessionEnd(() => {
  loadSeq++;
  batch(() => {
    compactionSaved.set(null);
    compactionAuto.set(true);
    compactionPercent.set("70");
    compactionProblem.set(null);
    compactionNotice.set(false);
    compactionBusy.set(false);
    compactionUnsupported.set(false);
  });
});
