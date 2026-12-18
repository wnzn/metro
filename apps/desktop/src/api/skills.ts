// The skills a person can invoke from the composer (Metro 0.7.7): the
// enabled runner skills and project skills (`.agents/skills/*` in the
// assigned folder) of a Space or of the personal Chat. Members read a
// Space's list; only the owner reads the Chat's. `command` is the slash name
// the app offers, or null when only `/skill [project:]name` reaches it (a
// built-in's name, or a project skill shadowed by a runner skill).
//
// - GET /v1/spaces/{sid}/skills
// - GET /v1/chat/skills

import type { RequestFn } from "./client";
import type { ProjectReason } from "./inspector";

export type SkillSource = "runner" | "project";
export type InvokableSkill = { name: string; description: string; source: SkillSource; command: string | null };
export type SkillList = {
  skills: InvokableSkill[];
  /** Whether the project part could be read; its reason when not. */
  project: { available: boolean; reason: ProjectReason | null };
};
/** What a message names as the skill it invokes. */
export type SkillInvocation = { name: string; source: SkillSource };

const isRecord = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v);
const enc = encodeURIComponent;
/** The same rule as the runner's skill names (`valid_skill_name`): a-z, 0-9 and single hyphens inside, at most 64. */
export const SKILL_NAME = /^(?!.*--)[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?$/;
const REASONS: readonly ProjectReason[] = ["no_runner", "runner_offline", "runner_unsupported", "timeout", "error"];
const MAX_SKILLS = 256;

export function parseSkillList(v: unknown): SkillList | null {
  if (!isRecord(v) || !Array.isArray(v.skills)) return null;
  const seen = new Set<string>();
  const skills: InvokableSkill[] = [];
  for (const s of v.skills) {
    if (skills.length >= MAX_SKILLS) break;
    if (!isRecord(s) || typeof s.name !== "string" || !SKILL_NAME.test(s.name)) continue;
    const source: SkillSource = s.source === "project" ? "project" : "runner";
    if (seen.has(`${source}:${s.name}`)) continue;
    seen.add(`${source}:${s.name}`);
    skills.push({
      name: s.name, source,
      description: typeof s.description === "string" ? s.description.slice(0, 300) : "",
      command: typeof s.command === "string" && SKILL_NAME.test(s.command) ? s.command : null,
    });
  }
  const p = isRecord(v.project) ? v.project : null;
  return {
    skills,
    project: {
      available: p?.available === true,
      reason: p && REASONS.includes(p.reason as ProjectReason) ? p.reason as ProjectReason : null,
    },
  };
}

/** A message's `skill`, as an event carries it. */
export function readSkillInvocation(v: unknown): SkillInvocation | undefined {
  if (!isRecord(v) || typeof v.name !== "string" || !SKILL_NAME.test(v.name)) return undefined;
  return { name: v.name, source: v.source === "project" ? "project" : "runner" };
}

export function skillsApi(request: RequestFn) {
  const read = (data: unknown): SkillList => {
    const list = parseSkillList(data);
    if (!list) throw new Error("Metro sent a skill list this app can't read.");
    return list;
  };
  return {
    /** The Space's enabled skills (any member). The server may wait up to 10 s for the runner. */
    async spaceSkills(spaceId: string, signal?: AbortSignal): Promise<SkillList> {
      return read(await request("GET", `/v1/spaces/${enc(spaceId)}/skills`, undefined, signal, 15_000));
    },
    /** The personal Chat's enabled skills (its owner only). */
    async chatSkills(signal?: AbortSignal): Promise<SkillList> {
      return read(await request("GET", "/v1/chat/skills", undefined, signal, 15_000));
    },
  };
}
