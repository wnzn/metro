import { signal } from "nsh";
import type { AvailableModel, TurnModelChoice } from "../../api/client";
import type { Mark } from "../../ui";
import { vendorOf } from "../providerGroups";
import { disclosedName } from "../profile/profileState";

type Scope = string | null;
/** The provider a target is listed under: its visible name and mark, as Model providers shows them. */
export type TargetProvider = { key: string; name: string; mark: Mark };
export type Target = {
  key: string;
  /** "model · connection · provider": what search matches and screen readers say. */
  label: string;
  /** The model as the row and the closed trigger show it: its display name, else its id. */
  model: string;
  /** The model's id, shown muted under its name. */
  modelId?: string;
  /** The connection's own name (two connections of one provider stay apart). */
  connection: string;
  provider: TargetProvider;
  detail?: string;
  /** Exactly the levels the server advertised for this model; nothing is assumed. */
  levels: string[];
  choice: TurnModelChoice;
  fetchFrom?: string;
};
/** A catalog entry's visible name, by provider id (GET /v1/provider-catalog); only used to name groups. */
export type ProviderName = { id: string; name: string };
const keyFor = (c: TurnModelChoice) => JSON.stringify([c.connectionId, c.modelId ?? null]);

/** Listed first, in this order; custom endpoints last; the rest by name. */
const FIRST = ["openai", "anthropic", "gemini"];
const byName = (a: string, b: string) => { const x = a.toLowerCase(), y = b.toLowerCase(); return x < y ? -1 : x > y ? 1 : 0; };
const rank = (key: string) => { const i = FIRST.indexOf(key); return i >= 0 ? i : key === "custom" ? 1000 : 100; };

/**
 * The provider a connection belongs to. Known vendors get their canonical name
 * (device-openai-oauth and openai are both "OpenAI"); others take the server
 * catalog's name, else the provider id, with a lettermark when Metro ships no logo.
 */
function providerOf(providerId: string, names: ReadonlyMap<string, string>): TargetProvider {
  return vendorOf({ id: providerId, name: names.get(providerId) ?? providerId });
}

function targets(rows: AvailableModel[], names: ReadonlyMap<string, string>): Target[] {
  const list = rows.filter(m => m.capability === "chat").flatMap(m => {
    const provider = providerOf(m.providerId, names);
    // Read when shown, so the owner's name appears once their profile loads.
    const detail = (): string | undefined => m.runsOn === "owner_connection"
      ? `${disclosedName(m.ownerId, "The owner")} can see these requests and may pay for them.`
      : m.runsOn === "your_own_sign_in" ? "Shared preset · uses your own sign-in." : undefined;
    const models: { id?: string; reasoningEfforts: string[]; displayName?: string }[] = m.chatModels ?? [{ id: undefined, reasoningEfforts: [] }];
    return models.map(model => {
      const choice = model.id === undefined ? { connectionId: m.connectionId } : { connectionId: m.connectionId, modelId: model.id };
      return {
        key: keyFor(choice), choice, get detail() { return detail(); }, levels: model.reasoningEfforts,
        fetchFrom: m.owned && m.execution === "server" && m.runsOn === "your_connection" ? m.name || m.providerId : undefined,
        label: [model.displayName && model.displayName !== model.id ? model.displayName : null, model.id ?? m.model, m.name, provider.name].filter(Boolean).join(" · "),
        model: model.displayName ?? model.id ?? m.model ?? m.name, modelId: model.id ?? m.model ?? undefined, connection: m.name, provider,
      };
    });
  });
  // Grouped by provider; a provider's targets keep the server's order.
  return list.map((t, i) => ({ t, i }))
    .sort((a, b) => rank(a.t.provider.key) - rank(b.t.provider.key) || byName(a.t.provider.name, b.t.provider.name)
      || a.t.provider.key.localeCompare(b.t.provider.key) || a.i - b.i)
    .map(x => x.t);
}

type Fields = {
  scope: Scope; valid: () => boolean; phase: "loading" | "ready" | "failed";
  rows: AvailableModel[]; systemOne: boolean; pin?: TurnModelChoice; ticket: number;
};
type Snapshot = Fields & { readonly targets: Target[] };

/** One active scope only. Refresh drops catalog metadata immediately, retaining only the
 * wire choice so loss of access or removal of an effort can never imply Default. */
export function createComposerCatalog() {
  const state = signal<Snapshot | undefined>(undefined);
  /** Provider names for one load: they only rename groups, never change a snapshot or its choices. */
  const names = signal<{ ticket: number; map: ReadonlyMap<string, string> }>({ ticket: 0, map: new Map() });
  const none: ReadonlyMap<string, string> = new Map();
  let generation = 0;
  /** A snapshot whose targets follow the names as they arrive, keeping its identity (so a pin,
   * the open picker and an in-progress fetch stay valid across the rename). */
  function snapshot(f: Fields): Snapshot {
    let cache: { map: ReadonlyMap<string, string>; targets: Target[] } | undefined;
    return {
      ...f,
      get targets() {
        const n = names();
        const map = n.ticket === f.ticket ? n.map : none;
        if (!cache || cache.map !== map) cache = { map, targets: targets(f.rows, map) };
        return cache.targets;
      },
    };
  }
  const fields = (s: Snapshot): Fields => ({ scope: s.scope, valid: s.valid, phase: s.phase, rows: s.rows, systemOne: s.systemOne, pin: s.pin, ticket: s.ticket });
  function clear() {
    generation++;
    state.set(undefined);
  }
  /**
   * `providers` only names groups. Rows are usable as soon as they arrive, named
   * from what Metro knows (else the provider id); names that arrive later apply
   * only while this load is still the current one. A failed name request changes nothing.
   */
  async function load(scope: Scope, valid: () => boolean, fetch: () => Promise<AvailableModel[]>,
    providers?: () => Promise<readonly ProviderName[]>) {
    const ticket = ++generation;
    const old = state();
    const base = { scope, valid, ticket, pin: old?.scope === scope && old.valid() ? old.pin : undefined };
    state.set(snapshot({ ...base, phase: "loading", rows: [], systemOne: false }));
    const current = () => ticket === generation && valid();
    // The rows go out first; the names never hold them up.
    const pending = (async () => fetch())();
    if (providers) {
      void (async () => providers())().then(list => {
        if (current()) names.set({ ticket, map: new Map(list.map(p => [p.id, p.name])) });
      }, () => {});
    }
    try {
      const rows = await pending;
      if (!current()) return;
      const usable = rows.filter(m => m.ready !== false && (m.runsOn !== "your_own_sign_in" || m.ready === true)
        && (m.owned || m.visibility === "organization" || (scope !== null && m.visibility === "spaces")));
      state.set(snapshot({ ...base, phase: "ready", rows: usable, systemOne: usable.some(m => m.capability === "system_one") }));
    } catch {
      if (current()) state.set(snapshot({ ...base, phase: "failed", rows: [], systemOne: false }));
    }
  }
  function current(scope: Scope | undefined) {
    const s = state();
    return s && s.scope === scope && s.valid() ? s : undefined;
  }
  function selected(s?: Snapshot) {
    return s?.pin ? s.targets.find(t => t.key === keyFor(s.pin!)) : undefined;
  }
  function select(s: Snapshot, key: string | null, level?: string) {
    if (current(s.scope) !== s || s.phase !== "ready") return;
    if (key === null) { state.set(snapshot({ ...fields(s), pin: undefined })); return; }
    const t = s.targets.find(t => t.key === key);
    if (!t || (level !== undefined && !t.levels.includes(level))) return;
    state.set(snapshot({ ...fields(s), pin: level === undefined ? t.choice : { ...t.choice, reasoningEffort: level } }));
  }
  function choice(scope: Scope | undefined): { choice?: TurnModelChoice; error?: string } {
    const s = state();
    if (!s || s.scope !== scope || !s.pin) return {};
    const t = s.valid() ? selected(s) : undefined;
    if (s.phase !== "ready" || !t || (s.pin.reasoningEffort !== undefined && !t.levels.includes(s.pin.reasoningEffort)))
      return { error: "The selected model or thinking level is unavailable. Open Model to choose again." };
    return { choice: { ...s.pin } };
  }
  function knownNoSystemOne(scope: Scope | undefined) {
    const s = current(scope);
    return !!s && s.phase === "ready" && !s.systemOne && s.targets.length > 0 && !choice(scope).error;
  }
  return { clear, load, current, select, selected, choice, knownNoSystemOne };
}
