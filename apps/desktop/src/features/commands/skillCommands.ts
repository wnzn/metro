// Skill commands in the composer (Metro 0.7.7): `/<name> [input]` for an
// enabled skill whose list entry has a `command`, and `/skill [project:]<name>
// [input]` for any enabled skill. Metro's own commands keep their names: a
// draft naming one is never a skill. The message is sent as typed with
// `skill: {name, source}`; the server rechecks the skill is still enabled.
// Pure: the list comes from the caller (the store's per-conversation cache).

import { SKILL_NAME } from "../../api/skills";
import type { InvokableSkill, SkillInvocation, SkillList, SkillSource } from "../../api/skills";
import { commandSuggestions, isCommandDraft, parseCommand } from "./registry";
import type { CommandPlace } from "./registry";

/** What a skill list looks like to the composer right now. */
export type SkillListState = { state: "ready"; list: SkillList } | { state: "loading" } | { state: "error" } | null;

export type SkillDraft =
  /** Send it with `skill`; `entry` is null when the list isn't known yet (the server checks). */
  | { kind: "skill"; skill: SkillInvocation; entry: InvokableSkill | null }
  /** Not sendable: the hint says why. */
  | { kind: "problem"; hint: string };

export const sourceLabel = (source: SkillSource) => source === "project" ? "Project" : "Runner";
const genericToken = (s: { name: string; source: SkillSource }) => s.source === "project" ? `project:${s.name}` : s.name;

/**
 * The skill a command draft invokes, a reason it can't, or null when the
 * draft isn't about a skill (not a command, or one of Metro's own commands).
 */
export function resolveSkillDraft(draft: string, place: CommandPlace, skills: SkillListState): SkillDraft | null {
  const parsed = parseCommand(draft, place);
  if (!parsed || parsed.command) return null;
  const list = skills?.state === "ready" ? skills.list : null;
  if (parsed.name === "skill") {
    const token = /^\S*/.exec(parsed.args)![0];
    if (!token) return { kind: "problem", hint: "Name the skill to run: /skill <name>, or /skill project:<name> for one in the project folder." };
    const project = token.startsWith("project:");
    const name = project ? token.slice("project:".length) : token;
    if (!SKILL_NAME.test(name)) return { kind: "problem", hint: `“${token.slice(0, 48)}” isn't a skill name.` };
    const source: SkillSource = project ? "project" : "runner";
    const entry = list?.skills.find(s => s.name === name && s.source === source) ?? null;
    if (list && !entry) {
      const other = list.skills.find(s => s.name === name);
      return { kind: "problem", hint: !other ? `No skill named ${name} is turned on here.`
        : project ? `There's no project skill named ${name} here. Use /skill ${name} for the runner's.`
        : `There's no runner skill named ${name} here. Use /skill project:${name} for the project's.` };
    }
    return { kind: "skill", skill: { name, source }, entry };
  }
  if (!parsed.name) return null;
  if (list) {
    const entry = list.skills.find(s => s.command === parsed.name);
    return entry ? { kind: "skill", skill: { name: entry.name, source: entry.source }, entry } : null;
  }
  if (skills?.state === "loading") return { kind: "problem", hint: "Checking the skills you can use here…" };
  if (skills?.state === "error") return { kind: "problem", hint: `Couldn't check for a /${parsed.name.slice(0, 48)} skill. Try again, or use /skill ${parsed.name.slice(0, 48)}.` };
  return null;
}

/** One row of the / list. `insert` replaces the draft when it's picked. */
export type SlashSuggestion = { key: string; title: string; detail: string; note?: string; insert: string };

const MAX_SUGGESTIONS = 50;

/**
 * Metro's own commands first, then `/skill`, then each skill by its slash
 * name, then the skills only the generic form reaches. After `/skill `, the
 * skills in that form.
 */
export function slashSuggestions(draft: string, place: CommandPlace, skills: SkillListState): SlashSuggestion[] {
  if (!isCommandDraft(draft)) return [];
  const out: SlashSuggestion[] = commandSuggestions(draft, place).map(c => ({
    key: `command:${c.name}`, title: `/${c.name}${c.args ? ` ${c.args}` : ""}`, detail: c.description, insert: `/${c.name} `,
  }));
  const list = skills?.state === "ready" ? skills.list.skills : [];
  const generic = (s: InvokableSkill): SlashSuggestion => ({
    key: `skill:${s.source}:${s.name}:generic`, title: `/skill ${genericToken(s)}`, detail: s.description,
    note: sourceLabel(s.source), insert: `/skill ${genericToken(s)} `,
  });
  const genericMatch = /^\/skill\s+(\S*)$/.exec(draft);
  if (genericMatch) {
    const typed = genericMatch[1];
    for (const s of list) {
      const token = genericToken(s);
      if (token !== typed && (token.startsWith(typed) || s.name.startsWith(typed))) out.push(generic(s));
    }
    return out.slice(0, MAX_SUGGESTIONS);
  }
  if (/\s/.test(draft)) return out;
  const typed = draft.slice(1);
  if (list.length && "skill".startsWith(typed) && typed !== "skill") {
    out.push({ key: "skill", title: "/skill <name> [input]", detail: "Run a skill by name", insert: "/skill " });
  }
  for (const s of list) {
    if (s.command && s.command !== typed && s.command.startsWith(typed)) {
      out.push({ key: `skill:${s.source}:${s.name}`, title: `/${s.command}`, detail: s.description, note: sourceLabel(s.source), insert: `/${s.command} ` });
    }
  }
  for (const s of list) {
    if (!s.command && (s.name.startsWith(typed) || genericToken(s).startsWith(typed))) out.push(generic(s));
  }
  return out.slice(0, MAX_SUGGESTIONS);
}
