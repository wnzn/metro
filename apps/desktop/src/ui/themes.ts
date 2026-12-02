// JSON themes: the colors, sizes and fonts NSH shows, chosen at runtime.
//
// A theme is `{ "name": string, "version": 1, "cssVars": { "theme"?, "light"?,
// "dark"? } }`: NSH's `Theme` (shadcn-style `cssVars`) plus a name and a
// format version. Only the keys `theme/theme.json` defines are accepted, in the
// group that file defines them in; anything else is refused with an error that
// names it. NSH's `setTheme` replaces the whole built-in theme, so a saved
// theme is laid over the built-in one: a file may hold only the keys it
// changes, and every other key keeps Metro's value.
//
// Saved themes live in the app's local Storage (this computer, or this
// browser on the web app), one entry per theme, with no limit on how many.
// The chosen theme is read at startup, as appearance is: importing this
// module (any import of "../ui" does) applies it as soon as Storage answers,
// with at most the one built-in frame appearance already allows. Dark, Light
// and System (./appearance) still choose which of the theme's two
// appearances shows. A theme NSH can't read is refused with the key named,
// and the theme shown stays.

import { setTheme, signal, Storage } from "nsh";
import builtin from "../../theme/theme.json";

export const THEME_VERSION = 1;
/** The built-in theme's id: it's never stored. */
export const BUILTIN_THEME_ID = "metro";
export const BUILTIN_THEME_NAME = "Metro";
export const EXAMPLE_THEME_FILE = "metro-example-theme.json";

export const THEME_ACTIVE_KEY = "metro.theme.active";
export const THEME_IDS_KEY = "metro.theme.ids";
const ITEM_PREFIX = "metro.theme.item.";
const itemKey = (id: string) => ITEM_PREFIX + id;

export type ThemeVars = Record<string, string | number>;
export type ThemeGroup = "theme" | "light" | "dark";
export const THEME_GROUPS: readonly ThemeGroup[] = ["theme", "light", "dark"];
export interface ThemeCssVars { theme?: ThemeVars; light?: ThemeVars; dark?: ThemeVars }
export interface ThemeDocument { name: string; version: typeof THEME_VERSION; cssVars: ThemeCssVars }
export interface SavedTheme { id: string; name: string; cssVars: ThemeCssVars }
export type ThemeResult<T> = { ok: true; value: T } | { ok: false; error: string };

const base = builtin.cssVars as Required<ThemeCssVars>;

/** The keys the built-in theme defines in `group`: the only keys a theme may use there. */
export const themeKeys = (group: ThemeGroup): string[] => Object.keys(base[group]);

const fail = (error: string): { ok: false; error: string } => ({ ok: false, error });
const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);
const show = (value: unknown) => typeof value === "string" ? JSON.stringify(value) : String(value);

/** Every key of the built-in theme with its value: what people copy and edit. */
export function exampleTheme(): ThemeDocument {
  return {
    name: "Example",
    version: THEME_VERSION,
    cssVars: { theme: { ...base.theme }, light: { ...base.light }, dark: { ...base.dark } },
  };
}

export const exampleThemeJson = () => JSON.stringify(exampleTheme(), null, 2) + "\n";

/** The built-in theme as saved themes hold it. */
export const builtinCssVars = (): ThemeCssVars => exampleTheme().cssVars;

/** A theme document's structure and keys, without asking NSH about values. */
export function checkThemeShape(value: unknown): ThemeResult<ThemeDocument> {
  if (!isRecord(value)) return fail("A theme is a JSON object with \"name\", \"version\" and \"cssVars\".");
  for (const key of Object.keys(value)) {
    if (key !== "name" && key !== "version" && key !== "cssVars") {
      return fail(`Unknown key "${key}". A theme has only "name", "version" and "cssVars".`);
    }
  }
  if (typeof value.name !== "string" || !value.name.trim()) return fail("\"name\" must be a non-empty string.");
  if (value.version !== THEME_VERSION) return fail(`"version" must be ${THEME_VERSION}${value.version === undefined ? "" : `, not ${show(value.version)}`}.`);
  const vars = value.cssVars;
  if (!isRecord(vars)) return fail("\"cssVars\" must be an object with \"theme\", \"light\" and \"dark\".");
  const out: ThemeCssVars = {};
  for (const group of Object.keys(vars)) {
    if (group !== "theme" && group !== "light" && group !== "dark") {
      return fail(`Unknown key "cssVars.${group}". Use "theme", "light" or "dark".`);
    }
    const entries = vars[group];
    if (!isRecord(entries)) return fail(`"cssVars.${group}" must be an object of token names and values.`);
    const allowed = new Set(themeKeys(group));
    const checked: ThemeVars = {};
    for (const [key, entry] of Object.entries(entries)) {
      if (!allowed.has(key)) return fail(`Unknown key "cssVars.${group}.${key}". Metro's ${group} theme has no "${key}".`);
      if (typeof entry === "string" ? !entry.trim() : typeof entry !== "number" || !Number.isFinite(entry)) {
        return fail(`"cssVars.${group}.${key}" must be a color, length or font as a non-empty string (or a number), not ${show(entry)}.`);
      }
      checked[key] = entry as string | number;
    }
    out[group] = checked;
  }
  return { ok: true, value: { name: value.name.trim(), version: THEME_VERSION, cssVars: out } };
}

/** `cssVars` over the built-in theme, as NSH's `setTheme` takes it. */
export function mergedTheme(cssVars: ThemeCssVars) {
  return { cssVars: {
    theme: { ...base.theme, ...cssVars.theme },
    light: { ...base.light, ...cssVars.light },
    dark: { ...base.dark, ...cssVars.dark },
  } };
}

// What NSH shows right now (null: the built-in theme) and what's chosen.
let shown: ThemeCssVars | null = null;

function applyNow(cssVars: ThemeCssVars | null) {
  setTheme(cssVars ? mergedTheme(cssVars) : null);
  shown = cssVars;
}

const LENGTH = /^-?(\d+\.?\d*|\.\d+)(px|rem)?$/;
const LENGTH_FUNCTION = /^(var|calc|min|max|clamp)\(.+\)$/;

/** Whether NSH reads `value` as a color (it only checks the color tokens of `light` and `dark`, so ask it through one of those). */
function readsAsColor(value: string | number): boolean {
  const before = shown;
  try {
    setTheme(mergedTheme({ light: { ring: value } })); // dark keeps its color: a non-color then clashes
    return true;
  } catch {
    return false;
  } finally {
    restore(before);
  }
}

/**
 * NSH checks only the colors of `light` and `dark`. The `theme` group's
 * lengths and colors get the same check here, by the kind of the built-in
 * value the key has.
 */
function sharedProblem(cssVars: ThemeCssVars): string | null {
  for (const [key, value] of Object.entries(cssVars.theme ?? {})) {
    const own = base.theme[key as keyof typeof base.theme] as string | number | undefined;
    if (own === undefined) continue;
    const length = typeof own === "number" || LENGTH.test(own);
    const color = typeof own === "string" && /^#[0-9a-f]{3,8}$/i.test(own);
    if (length && !(typeof value === "number" || LENGTH.test(value) || LENGTH_FUNCTION.test(value))) {
      return `"cssVars.theme.${key}" (${show(value)}) isn't a length. Use a number or a size such as "12px" or "0.75rem".`;
    }
    if (color && !readsAsColor(value)) return `"cssVars.theme.${key}" (${show(value)}) isn't a color NSH can read.`;
  }
  return null;
}

/**
 * Shows `cssVars` (null: the built-in theme), or says why NSH can't read it,
 * naming the key and leaving the theme that was shown in place.
 */
export function showTheme(cssVars: ThemeCssVars | null): string | null {
  const before = shown;
  if (cssVars) {
    const problem = sharedProblem(cssVars);
    if (problem) return problem;
  }
  try {
    applyNow(cssVars);
    return null;
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    if (cssVars) {
      // NSH reads the whole theme: find which of the file's own keys it refuses.
      for (const group of THEME_GROUPS) {
        for (const [key, value] of Object.entries(cssVars[group] ?? {})) {
          try {
            setTheme(mergedTheme({ [group]: { [key]: value } }));
          } catch (single) {
            restore(before);
            const why = (single instanceof Error ? single.message : String(single)).replace(/^setTheme:\s*/, "");
            return `"cssVars.${group}.${key}" (${show(value)}) isn't a value NSH can read: ${why}`;
          }
        }
      }
    }
    restore(before);
    return `NSH can't read this theme: ${message.replace(/^setTheme:\s*/, "")}`;
  }
}

function restore(cssVars: ThemeCssVars | null) {
  try { setTheme(cssVars ? mergedTheme(cssVars) : null); shown = cssVars; } catch { /* the one that was shown stays */ }
}

/** Shows the chosen theme again: an edit's live preview that wasn't applied goes away. */
export function showChosenTheme() {
  const chosen = active() === BUILTIN_THEME_ID ? null : saved().find(t => t.id === active())?.cssVars ?? null;
  restore(chosen);
}

/** Whether NSH can show `cssVars`, without changing what's shown. */
export function themeProblem(cssVars: ThemeCssVars): string | null {
  const before = shown;
  const problem = showTheme(cssVars);
  if (!problem) restore(before);
  return problem;
}

/** Text to a theme NSH can show, or the error naming the key. Nothing is shown or saved. */
export function parseTheme(text: string): ThemeResult<ThemeDocument> {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch (error) {
    const reason = error instanceof Error ? error.message : String(error);
    return fail(`That isn't valid JSON: ${reason}`);
  }
  const doc = checkThemeShape(value);
  if (!doc.ok) return doc;
  const problem = themeProblem(doc.value.cssVars);
  return problem ? fail(problem) : doc;
}

// ---------------------------------------------------------------- state

const saved = signal<SavedTheme[]>([]);
const active = signal<string>(BUILTIN_THEME_ID);
const notice = signal<string | null>(null);
let chosenThisSession = false;
let loaded: Promise<void> | undefined;
let writes: Promise<unknown> = Promise.resolve();

/** The saved themes, in the order they were saved (reactive; call `loadSavedThemes` first). */
export const savedThemes = () => saved();
/** The id of the chosen theme: `BUILTIN_THEME_ID` or a saved theme's (reactive). */
export const activeThemeId = () => active();
/** Why the saved choice couldn't be applied at startup, or null (reactive). */
export const themeStartupNotice = () => notice();
export const activeThemeName = () => active() === BUILTIN_THEME_ID ? BUILTIN_THEME_NAME : saved().find(t => t.id === active())?.name ?? BUILTIN_THEME_NAME;

const queue = <T>(job: () => Promise<T>): Promise<T> => {
  const next = writes.then(job, job);
  writes = next.catch(() => undefined);
  return next;
};

const newId = () => `t${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}`;

function readStored(raw: string | null): { name: string; cssVars: ThemeCssVars } | null {
  if (!raw) return null;
  try {
    const parsed = JSON.parse(raw);
    const doc = checkThemeShape({ version: THEME_VERSION, ...(isRecord(parsed) ? parsed : {}) });
    return doc.ok ? { name: doc.value.name, cssVars: doc.value.cssVars } : null;
  } catch {
    return null;
  }
}

async function readIds(): Promise<string[]> {
  try {
    const raw = await Storage.getItem(THEME_IDS_KEY);
    const ids = raw ? JSON.parse(raw) : [];
    return Array.isArray(ids) ? ids.filter((id): id is string => typeof id === "string") : [];
  } catch {
    return [];
  }
}

/** Reads every saved theme from Storage (the Appearance page does this when it opens). */
export function loadSavedThemes(): Promise<SavedTheme[]> {
  const read = readAll();
  listLoad = read;
  return read;
}

async function readAll(): Promise<SavedTheme[]> {
  const ids = await readIds();
  const out: SavedTheme[] = [];
  for (const id of ids) {
    let raw: string | null = null;
    try { raw = await Storage.getItem(itemKey(id)); } catch { /* skip an unreadable entry */ }
    const stored = readStored(raw);
    if (stored) out.push({ id, ...stored });
  }
  saved.set(out);
  return out;
}

/**
 * Applies the chosen theme from Storage. Idempotent; this module calls it on
 * import. A choice made before Storage answers wins over the saved one.
 */
export function restoreTheme(): Promise<void> {
  loaded ??= (async () => {
    let id: string | null = null;
    let raw: string | null = null;
    try {
      id = await Storage.getItem(THEME_ACTIVE_KEY);
      if (id && id !== BUILTIN_THEME_ID) raw = await Storage.getItem(itemKey(id));
    } catch {
      return; // storage unavailable: keep the built-in theme
    }
    if (chosenThisSession || !id || id === BUILTIN_THEME_ID) return;
    const stored = readStored(raw);
    if (!stored) { notice.set("The saved theme couldn't be read, so Metro is showing its built-in theme."); return; }
    const problem = showTheme(stored.cssVars);
    if (problem) { notice.set(`The saved theme "${stored.name}" couldn't be applied, so Metro is showing its built-in theme. ${problem}`); return; }
    active.set(id);
  })();
  return loaded;
}

async function persistIds(list: readonly SavedTheme[]) {
  await Storage.setItem(THEME_IDS_KEY, JSON.stringify(list.map(t => t.id)));
}

const storageProblem = (error: unknown) =>
  `Couldn't save the theme in this storage: ${error instanceof Error ? error.message : String(error)}`;

/** A theme name that's free: names are unique, ignoring case, and "Metro" is the built-in theme's. */
export function nameProblem(name: string, except?: string): string | null {
  const wanted = name.trim();
  if (!wanted) return "Give the theme a name.";
  const key = wanted.toLowerCase();
  if (key === BUILTIN_THEME_NAME.toLowerCase()) return `"${BUILTIN_THEME_NAME}" is the built-in theme's name. Choose another.`;
  if (saved().some(t => t.id !== except && t.name.toLowerCase() === key)) return `A theme named "${wanted}" already exists. Choose another name.`;
  return null;
}

/** A free name from `wanted`: "Orange copy", "Orange copy 2". */
export function freeName(wanted: string): string {
  let name = wanted.trim() || "Theme";
  for (let n = 2; nameProblem(name); n++) name = `${wanted.trim() || "Theme"} ${n}`;
  return name;
}

/** Validates and stores a theme (a new one, or `id` replaced). It doesn't choose it. */
export async function saveTheme(input: { id?: string; name: string; cssVars: ThemeCssVars }): Promise<ThemeResult<SavedTheme>> {
  await loadedList();
  const doc = checkThemeShape({ name: input.name, version: THEME_VERSION, cssVars: input.cssVars });
  if (!doc.ok) return doc;
  const taken = nameProblem(doc.value.name, input.id);
  if (taken) return fail(taken);
  const problem = themeProblem(doc.value.cssVars);
  if (problem) return fail(problem);
  const id = input.id ?? newId();
  const theme: SavedTheme = { id, name: doc.value.name, cssVars: doc.value.cssVars };
  return queue(async () => {
    try {
      await Storage.setItem(itemKey(id), JSON.stringify({ name: theme.name, cssVars: theme.cssVars }));
      const next = saved().some(t => t.id === id) ? saved().map(t => t.id === id ? theme : t) : [...saved(), theme];
      await persistIds(next);
      saved.set(next);
      // The chosen theme was edited: show the edit.
      if (active() === id) showTheme(theme.cssVars);
      return { ok: true as const, value: theme };
    } catch (error) {
      return fail(storageProblem(error));
    }
  });
}

/** Parses and saves pasted or picked JSON. `name` replaces the file's own. */
export async function importTheme(text: string, name?: string): Promise<ThemeResult<SavedTheme>> {
  const doc = parseTheme(text);
  if (!doc.ok) return doc;
  return saveTheme({ name: name?.trim() || doc.value.name, cssVars: doc.value.cssVars });
}

/** Chooses a saved theme, or the built-in one (`BUILTIN_THEME_ID`), and remembers it. */
export async function selectTheme(id: string): Promise<ThemeResult<void>> {
  await loadedList();
  let cssVars: ThemeCssVars | null = null;
  if (id !== BUILTIN_THEME_ID) {
    const theme = saved().find(t => t.id === id);
    if (!theme) return fail("That theme is no longer saved.");
    cssVars = theme.cssVars;
  }
  const problem = showTheme(cssVars);
  if (problem) return fail(problem);
  chosenThisSession = true;
  active.set(id);
  notice.set(null);
  return queue(async () => {
    try {
      if (id === BUILTIN_THEME_ID) await Storage.removeItem(THEME_ACTIVE_KEY);
      else await Storage.setItem(THEME_ACTIVE_KEY, id);
      return { ok: true as const, value: undefined };
    } catch (error) {
      return fail(`The theme is shown, but couldn't be remembered for next time: ${error instanceof Error ? error.message : String(error)}`);
    }
  });
}

/** Saves a copy of a saved theme, or of the built-in one, under a free name. */
export async function duplicateTheme(id: string): Promise<ThemeResult<SavedTheme>> {
  await loadedList();
  if (id === BUILTIN_THEME_ID) return saveTheme({ name: freeName(`${BUILTIN_THEME_NAME} copy`), cssVars: builtinCssVars() });
  const source = saved().find(t => t.id === id);
  if (!source) return fail("That theme is no longer saved.");
  return saveTheme({ name: freeName(`${source.name} copy`), cssVars: JSON.parse(JSON.stringify(source.cssVars)) as ThemeCssVars });
}

/** Removes a saved theme; if it was chosen, the built-in theme returns. */
export async function deleteTheme(id: string): Promise<ThemeResult<void>> {
  await loadedList();
  if (!saved().some(t => t.id === id)) return { ok: true, value: undefined };
  if (active() === id) {
    const back = await selectTheme(BUILTIN_THEME_ID);
    if (!back.ok) return back;
  }
  return queue(async () => {
    try {
      const next = saved().filter(t => t.id !== id);
      await persistIds(next);
      await Storage.removeItem(itemKey(id));
      saved.set(next);
      return { ok: true as const, value: undefined };
    } catch (error) {
      return fail(`Couldn't delete the theme: ${error instanceof Error ? error.message : String(error)}`);
    }
  });
}

let listLoad: Promise<SavedTheme[]> | undefined;
const loadedList = () => (listLoad ??= readAll());

// Before mount(): the chosen theme as soon as Storage answers.
void restoreTheme();
