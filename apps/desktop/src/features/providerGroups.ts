// How Model providers groups the server's catalog: one entry per provider
// (vendor), each with the ways to connect to it, so OpenAI is one choice
// whose ways are Sign in with ChatGPT on your device, an API key and, where
// the server offers it, embeddings. Pure functions of the catalog the server
// sent (GET /v1/provider-catalog): nothing here adds a provider, a sign-in or
// a capability the catalog doesn't have; it only decides where an entry is
// listed and how its way of connecting is described.
//
// Marks: a provider's bundled mark where Metro ships one (src/ui/icons,
// attributed in LICENSE-brand-marks.txt), else a lettermark from its own name.
// Custom, self-hosted and private endpoints always get a lettermark. Nothing
// is fetched.

import { DESKTOP_ONLY } from "../platform";
import type { Capability, CatalogProvider } from "../settings";
import { hasBrandLogo, sentence } from "../ui";
import type { Mark, Tone } from "../ui";

export type VendorGroup = {
  /** Stable key: "openai", "anthropic", "custom", or the catalog id's vendor part. */
  key: string;
  name: string;
  mark: Mark;
  /** The ways to connect, device ones first, then by capability. */
  paths: CatalogProvider[];
  capabilities: Capability[];
};

/** Vendors Metro knows how to name, and which catalog ids belong to them. */
const KNOWN: readonly { key: string; name: string; letters: string; tone: Tone; ids: (id: string) => boolean }[] = [
  {
    key: "openai",
    name: "OpenAI",
    letters: "AI",
    tone: "success",
    ids: (id) => id === "openai" || id.startsWith("openai/") || id === "openai-embeddings" || id === "openai-transcription" || id === "openai-speech" || id === "device-openai-oauth",
  },
  { key: "anthropic", name: "Anthropic", letters: "A", tone: "warning", ids: (id) => id === "anthropic" || id.startsWith("anthropic/") || id === "device-claude-code" },
  { key: "gemini", name: "Google Gemini", letters: "G", tone: "runner", ids: (id) => id === "gcp.gemini" || id.startsWith("gcp.gemini/") },
  { key: "azure-openai", name: "Azure OpenAI", letters: "Az", tone: "runner", ids: (id) => id === "azure.openai" || id.startsWith("azure.openai/") },
  { key: "systemone", name: "Decisions", letters: "S1", tone: "agent", ids: (id) => id === "systemone" || id === "custom-systemone" || id === "device-systemone" },
  { key: "embeddinggemma", name: "EmbeddingGemma 2", letters: "EG", tone: "system", ids: (id) => id === "embeddinggemma-2" || id === "device-embeddinggemma-2" },
  {
    key: "custom",
    name: "Custom & self-hosted",
    letters: "{}",
    tone: "neutral",
    ids: (id) =>
      id === "custom" || id === "custom-embeddings" || id === "custom-transcription" || id === "custom-speech" ||
      id === "device-openai-compatible" || id === "device-embeddings" || id === "device-transcription" || id === "device-speech",
  },
];

/** Groups listed first, in this order; the rest alphabetically, then these last. */
const FIRST = ["openai", "anthropic", "gemini"];
const LAST = ["systemone", "embeddinggemma", "custom"];
const TONES: readonly Tone[] = ["agent", "runner", "success", "warning", "system", "danger", "neutral"];

/** "OpenAI (OpenAI Responses)" -> "OpenAI"; "Venice" -> "Venice". */
const baseName = (name: string) => name.replace(/\s*\([^)]*\)\s*$/, "").trim() || name;

function lettersOf(name: string): string {
  const words = name.replace(/[^\p{L}\p{N}\s.]/gu, " ").split(/[\s.]+/).filter(Boolean);
  if (words.length >= 2) return (words[0][0] + words[1][0]).toUpperCase();
  const w = words[0] ?? "?";
  return w.length <= 2 ? w.toUpperCase() : w[0].toUpperCase() + w[1].toLowerCase();
}

function toneOf(key: string): Tone {
  let h = 0;
  for (const ch of key) h = (h * 31 + ch.charCodeAt(0)) >>> 0;
  return TONES[h % TONES.length];
}

/** Provider keys that share another key's mark (one company, two products). */
const SAME_MARK: Record<string, string> = { "opencode-go": "opencode" };

/** A mark for `key`: its bundled logo if Metro ships one, plus the lettermark fallback. */
function markOf(key: string, letters: string, tone: Tone): Mark {
  const logo = SAME_MARK[key] ?? key;
  return key !== "custom" && hasBrandLogo(logo) ? { letters, tone, logo } : { letters, tone };
}

/** Which group a catalog id belongs to, and that group's name and mark. */
export function vendorOf(provider: Pick<CatalogProvider, "id" | "name">): { key: string; name: string; mark: Mark } {
  const known = KNOWN.find((k) => k.ids(provider.id));
  if (known) return { key: known.key, name: known.name, mark: markOf(known.key, known.letters, known.tone) };
  // A registered vendor in a second API family is `vendor/format`; it joins its vendor.
  const key = provider.id.split("/")[0];
  const name = baseName(provider.name);
  return { key, name, mark: markOf(key, lettersOf(name), toneOf(key)) };
}

const CAPABILITY_ORDER: Record<Capability, number> = { chat: 0, system_one: 1, embeddings: 2, transcription: 3, speech: 4 };

/**
 * Each capability's badge tone, the same wherever a capability is named
 * (saved connections, ways to connect, a new connection's summary). The
 * other badges on a connection (Default, Key saved) are outlined, so a
 * capability's color always means the capability.
 */
export const CAPABILITY_TONE: Record<Capability, Tone> = { chat: "runner", system_one: "agent", embeddings: "success", transcription: "warning", speech: "system" };

/** The catalog grouped by provider, in a stable, readable order. */
export function groupCatalog(providers: readonly CatalogProvider[]): VendorGroup[] {
  const groups = new Map<string, VendorGroup>();
  for (const p of providers) {
    const v = vendorOf(p);
    let g = groups.get(v.key);
    if (!g) {
      g = { key: v.key, name: v.name, mark: v.mark, paths: [], capabilities: [] };
      groups.set(v.key, g);
    }
    g.paths.push(p);
    if (!g.capabilities.includes(p.capability)) g.capabilities.push(p.capability);
  }
  for (const g of groups.values()) {
    g.paths.sort(
      (a, b) =>
        (a.execution === "device" ? 0 : 1) - (b.execution === "device" ? 0 : 1) ||
        CAPABILITY_ORDER[a.capability] - CAPABILITY_ORDER[b.capability] ||
        a.name.localeCompare(b.name),
    );
    g.capabilities.sort((a, b) => CAPABILITY_ORDER[a] - CAPABILITY_ORDER[b]);
  }
  const rank = (key: string) => {
    const first = FIRST.indexOf(key);
    if (first >= 0) return first;
    const last = LAST.indexOf(key);
    return last >= 0 ? 1000 + last : 100;
  };
  return [...groups.values()].sort((a, b) => rank(a.key) - rank(b.key) || a.name.localeCompare(b.name));
}

/** How one way of connecting works, in a few words each: what you use, where it runs, who pays, and what it's for. */
export type PathSummary = {
  /** "Sign in with ChatGPT", "API key", "Approved endpoint", ... */
  method: string;
  /** The API family when the catalog names one ("OpenAI Responses"). */
  variant: string | null;
  where: string;
  billing: string;
  /** The default scope of a new connection: always the person's own. */
  scope: string;
};

const CAPABILITY_WORD: Record<Capability, string> = { chat: "Chat", system_one: "Decisions", embeddings: "Embeddings", transcription: "Speech to text", speech: "Text to speech" };
/** The capability inside a phrase: "chat", "embeddings", but "System One". */
const capWord = (c: Capability) => (c === "system_one" ? CAPABILITY_WORD[c] : CAPABILITY_WORD[c].toLowerCase());

/** Speech to text and text to speech: offered three ways (OpenAI, a custom endpoint the server calls, this computer). */
export const isVoiceCapability = (c: Capability) => c === "transcription" || c === "speech";

/** The three ways to add a voice connection, by catalog id; only those the server's catalog lists are offered. */
export const VOICE_WAYS: Record<"transcription" | "speech", { openai: string; custom: string; device: string }> = {
  transcription: { openai: "openai-transcription", custom: "custom-transcription", device: "device-transcription" },
  speech: { openai: "openai-speech", custom: "custom-speech", device: "device-speech" },
};

/**
 * A way's name in a provider's list, which tells two ways of one provider
 * apart: "Chat API key" and "Embeddings API key", not "API key" twice. The
 * device ways already say what they are ("Sign in with ChatGPT").
 */
export function wayLabel(p: CatalogProvider, opts: { packaged?: boolean } = {}): string {
  const how = describePath(p, opts);
  const cap = CAPABILITY_WORD[p.capability];
  if (isVoiceCapability(p.capability) && !p.id.startsWith("openai")) {
    // "Custom speech to text endpoint (server)", "Speech to text on this computer".
    if (p.execution === "server") return sentence(`Custom ${capWord(p.capability)} endpoint (server)`);
    return opts.packaged ? sentence(`${cap} on this computer`) : sentence(`Your ${capWord(p.capability)} endpoint, via metro-connector`);
  }
  let method = how.method;
  if (p.execution === "server") {
    if (how.method === "API key") method = `${cap} API key`;
    else if (how.method === "API key optional") method = `${cap} API, key optional`;
    else if (how.method === "Approved endpoint") method = `Approved ${capWord(p.capability)} endpoint`;
  } else if (how.method.startsWith("Your endpoint")) {
    method = how.method.replace("Your endpoint", `Your ${capWord(p.capability)} endpoint`);
  }
  return how.variant ? `${method} · ${how.variant}` : method;
}

/**
 * `packaged`: the desktop app sets device connections up itself, so a way is
 * described by what the person does in Metro, never by a helper's name.
 */
export function describePath(p: CatalogProvider, opts: { packaged?: boolean } = {}): PathSummary {
  // A server adapter's API family, as the catalog names it ("OpenAI (OpenAI Responses)").
  // A device entry's parenthesis says where it runs, which `where` already says.
  const variant = p.execution === "server" ? /\(([^)]*)\)\s*$/.exec(p.name)?.[1] ?? null : null;
  const scope = "Only you, until you share it";
  if (p.id === "device-openai-oauth") {
    return { method: "Sign in with ChatGPT", variant: null, where: "On your device", billing: "Your own ChatGPT plan; can't be shared or lent", scope };
  }
  if (p.id === "device-claude-code") {
    return { method: "Claude Code with your API key", variant: null, where: "On your device", billing: "Anthropic API billing on your key (not a Pro or Max sign-in)", scope };
  }
  if (p.execution === "device" && isVoiceCapability(p.capability)) {
    return {
      method: opts.packaged ? "On This Computer" : "Your endpoint, via metro-connector",
      variant: null,
      where: p.capability === "transcription" ? "Such as a local Whisper server" : "Such as a local text to speech server",
      billing: "Your key stays on this computer",
      scope,
    };
  }
  if (p.execution === "device") {
    return { method: opts.packaged ? "Your endpoint, from this computer" : "Your endpoint, via metro-connector", variant, where: "On your device", billing: "Whoever runs the endpoint", scope };
  }
  if (p.requiresKey) {
    return { method: "API key", variant, where: "Key stored encrypted on the server", billing: "Billed to the key's account", scope };
  }
  if (p.allowCustomUrl && !p.defaultBaseUrl) {
    return { method: "Approved endpoint", variant, where: "Called by the server", billing: "Whoever runs the endpoint", scope };
  }
  return { method: "API key optional", variant, where: "Called by the server", billing: "Whoever runs the endpoint", scope };
}

// ------------------------------------------------------------------ the add-connection picker

/** What the picker is narrowed to: typed words, one capability, one provider. */
export type PickerFilter = { query: string; capability: Capability | "all"; vendor: string | null };

/**
 * A way's one line in the picker: where it runs and who pays (or, for a
 * subscription sign-in, that it can't be shared).
 */
export function methodDetail(p: CatalogProvider, opts: { packaged?: boolean; devices?: boolean } = {}): string {
  if (opts.devices === false && p.execution === "device") return DESKTOP_ONLY;
  const how = describePath(p, opts);
  return `${how.where} · ${how.billing}`;
}

/** Every typed word appears in the provider's name, the way's name or its capability. */
export function matchesQuery(vendorName: string, p: CatalogProvider, query: string, opts: { packaged?: boolean } = {}): boolean {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return true;
  const how = describePath(p, opts);
  // A voice server on this computer is found by its example too ("whisper").
  const example = p.execution === "device" && isVoiceCapability(p.capability) ? how.where : "";
  const hay = [vendorName, p.name, wayLabel(p, opts), how.method, CAPABILITY_WORD[p.capability], example].join(" ").toLowerCase();
  return words.every((w) => hay.includes(w));
}

/**
 * The catalog as the picker lists it: providers in catalog order, each with
 * the ways that pass the filter, chat first, then on-device before
 * server-stored. Providers with no way left are dropped. Only what the server
 * offers is ever listed.
 */
export function pickerGroups(providers: readonly CatalogProvider[], filter: PickerFilter, opts: { packaged?: boolean; devices?: boolean } = {}): VendorGroup[] {
  // `devices: false` (the web app): ways that run on the person's computer are set up from the desktop app.
  // Voice ways stay listed there, saying so (methodDetail), so all three ways to add one are visible.
  return groupCatalog(opts.devices === false ? providers.filter((p) => p.execution !== "device" || isVoiceCapability(p.capability)) : providers)
    .filter((g) => filter.vendor === null || g.key === filter.vendor)
    .map((g) => ({
      ...g,
      paths: g.paths
        .filter((p) => (filter.capability === "all" || p.capability === filter.capability) && matchesQuery(g.name, p, filter.query, opts))
        .sort(
          (a, b) =>
            CAPABILITY_ORDER[a.capability] - CAPABILITY_ORDER[b.capability] ||
            (a.execution === "device" ? 0 : 1) - (b.execution === "device" ? 0 : 1) ||
            a.name.localeCompare(b.name),
        ),
    }))
    .filter((g) => g.paths.length > 0);
}
