// Settings → Chat: the personal Chat's workspace as the page knows it.
// One read when the page opens (the Chat's runner, its tools, the runner's MCP
// servers and skills, and the runners that could be attached), and one again
// after each action; nothing polls. Every change names the assignment
// revision of the last read, so another window's change fails with a 409
// instead of overwriting it.

import { batch, signal } from "nsh";
import { ApiError } from "../../api/client";
import { capabilitiesLoadError } from "../project/ProjectSettings";
import type { RegisteredRunner } from "../../api/client";
import { parseCapabilities } from "../../api/inspector";
import type { SpaceCapabilities } from "../../api/inspector";
import type { ChatRunnerView, ChatTool, ChatWorkspace } from "../../api/chatRunner";
import type { FolderView } from "../../api/spaces";
import { loadRunners, runners } from "../../settings";
import { apiClient, invalidateComposerSkills, onSessionEnd, sessionGuard } from "../../store";
import { chatRunnerFailure, chatRunnerLoaded, chatRunnerView, loadChatRunner, setChatRunnerView } from "./state";

/** What each tool is called on the page, by id (the server's own casing isn't trusted). */
const TOOL_LABELS: Record<string, string> = {
  "workspace.list": "List Files",
  "workspace.read": "Read Files",
  "workspace.write": "Write Files",
  "workspace.shell": "Run Commands",
  "workspace.mcp": "Use MCP Servers",
  "skill.read": "Read Skills",
  "workspace.tasks": "Background Tasks",
};
const TOOL_ORDER = Object.keys(TOOL_LABELS);

export const toolLabel = (tool: ChatTool): string => TOOL_LABELS[tool.id] ?? tool.label;

/** What each tool lets the Chat agent do. */
const TOOL_ABOUT: Record<string, string> = {
  "workspace.list": "The agent can list the folders and files in your Chat's folder.",
  "workspace.read": "The agent can read files in your Chat's folder.",
  "workspace.write": "The agent can create and change files in your Chat's folder, without asking.",
  "workspace.shell": "The agent can run commands on the runner's computer, in your Chat's folder.",
  "workspace.mcp": "The agent can call the MCP servers the runner offers, switched on below.",
  "skill.read": "The agent can read the skills the runner offers, switched on below.",
  "workspace.tasks": "The agent can start commands that keep running after its answer, and read their output.",
};
export const BACKGROUND_TASKS_NOTE = "Background Tasks also run shell commands, so turning off Run Commands alone doesn't stop them.";
export const DOCKER_NOTE =
  "In a Docker sandbox, commands you approve run without network access. Background tasks use Docker's default network and can send workspace data to reachable destinations, including this computer or your network.";
export const RISK_NOTE =
  "An agent in your Chat can read and change files in its folder on that computer and run commands, with your approval where the shell mode asks. The operator of the runner can see everything it does.";
export const DEFAULT_FOLDER_NOTE = "Your Chat works in its own folder on the runner until you choose another.";
export const USE_DEFAULT_EFFECT = "Moves no files; live background tasks end.";
export const BUILTIN_ATTACH_NOTE = "Your Chat's agent can then read and change files in its own folder on this computer and run commands you approve.";

export const toolAbout = (tool: ChatTool): string =>
  tool.id === "workspace.tasks" ? `${TOOL_ABOUT[tool.id]} ${BACKGROUND_TASKS_NOTE}` : TOOL_ABOUT[tool.id] ?? "";

/** The tools in the page's order; ones this app doesn't know follow. */
export function orderedTools(workspace: ChatWorkspace): ChatTool[] {
  const rank = (t: ChatTool) => { const i = TOOL_ORDER.indexOf(t.id); return i < 0 ? TOOL_ORDER.length : i; };
  return [...workspace.tools].sort((a, b) => rank(a) - rank(b));
}

/** Why a tool can't run now, when its switch is on: its own reason, else the one a withheld rule gave. */
export function toolReason(workspace: ChatWorkspace, tool: ChatTool): string | null {
  if (!tool.enabled || tool.available) return null;
  return tool.reason ?? workspace.withheld?.find(w => w.tools.includes(tool.id))?.reason ?? workspace.reason ?? "This tool can't run right now.";
}

const SHELL_MODES: Record<string, string> = {
  off: "Commands don't run.",
  approve: "Each command asks for approval first.",
  classify: "A command that looks safe runs; any other asks for approval first.",
  allow: "Commands run without asking.",
};
export const shellModeText = (mode: string): string => SHELL_MODES[mode] ?? `Shell mode: ${mode}.`;

/** The folder the dialog and its row read, from the Chat's own view. */
export function folderViewOf(view: ChatRunnerView | null): FolderView | null {
  if (!view) return null;
  const f = view.folder;
  return {
    folder: f.kind === "default" ? { custom: false } : f.kind === "stale" ? { custom: true, stale: true, problem: f.problem }
      : { custom: true, stale: false, path: f.path },
    support: view.folderSupport, revision: view.assignmentRevision,
    organization: view.runner?.visibility === "organization", attached: view.runner !== null,
  };
}

/** The runners this person may attach: their own personal ones (built-in included) and organization runners. Never a dedicated token. */
export const attachable = (list: RegisteredRunner[] | null): RegisteredRunner[] =>
  (list ?? []).filter(r => r.visibility === "organization" || (r.visibility === "personal" && r.canManage));

// ---------------------------------------------------------------- the page

export const tools = signal<ChatWorkspace | null>(null);
export const caps = signal<SpaceCapabilities | null>(null);
export const capsError = signal<string | null>(null);
export const problem = signal<string | null>(null);
/** What is in flight: "attach:<id>", "detach", "tool:<id>", "mcp:<name>", "skill:<name>". */
export const busy = signal<string | null>(null);
export const loading = signal(false);

export const runnerCandidates = () => attachable(runners());
export const chatRunnerError = chatRunnerFailure;
export const chatRunnerKnown = chatRunnerLoaded;

/** The Chat's current tools: the last read of them, else the ones in the runner view. */
export const workspace = (): ChatWorkspace | null => tools() ?? chatRunnerView()?.workspace ?? null;

const changeText = (error: unknown, what: string): string => {
  if (error instanceof ApiError) {
    const code = error.details && typeof error.details === "object" ? (error.details as { code?: unknown }).code : undefined;
    if (error.status === 409 && (code === "assignment_changed" || code === "runner_present")) return "Your Chat's runner changed since this page loaded. It was read again; nothing was changed. Try again.";
    if (error.status === 404) return "That runner isn't available to you any more.";
    if (error.status === 403) return "Only you can change your Chat's workspace.";
  }
  return `${what} Nothing was changed.`;
};

/** Reads everything the page shows. Runs when it opens and after each action. */
export async function loadChatSettings(): Promise<void> {
  const c = apiClient();
  if (!c) return;
  const same = sessionGuard();
  loading.set(true);
  try {
    const [, , read] = await Promise.all([
      loadChatRunner(true),
      loadRunners(),
      c.getChatRunnerTools().then(t => ({ ok: true as const, t }), () => ({ ok: false as const })),
    ]);
    if (!same()) return;
    tools.set(read.ok ? read.t : null);
    const view = chatRunnerView();
    if (!view?.runner) { batch(() => { caps.set(null); capsError.set(null); }); return; }
    try {
      const raw = await c.getChatRunnerCapabilities();
      if (!same()) return;
      const parsed = parseCapabilities(raw);
      batch(() => { caps.set(parsed); capsError.set(parsed ? null : "Metro sent a tools list this app can't read."); });
    } catch (error) {
      if (same()) batch(() => { caps.set(null); capsError.set(capabilitiesLoadError(error, "chat", "runner MCP servers and skills in Chat")); });
    }
  } finally {
    if (same()) loading.set(false);
  }
}

/** Runs one change, shows its failure as the page's problem, and reads everything again. */
async function act(key: string, run: () => Promise<void>, failed: string): Promise<void> {
  if (busy()) return;
  const same = sessionGuard();
  batch(() => { busy.set(key); problem.set(null); });
  try {
    await run();
    if (!same()) return;
  } catch (error) {
    if (!same()) return;
    problem.set(changeText(error, failed));
  }
  // Switches, the runner and its folder decide which skills / offers in the Chat.
  if (same()) invalidateComposerSkills({ chat: true });
  try { await loadChatSettings(); } finally { if (same()) busy.set(null); }
}

/** Attaches `runnerId`; `replace` names the assignment revision being replaced, else the Chat must be empty. */
export function attachRunner(runnerId: string, replace: boolean): Promise<void> {
  const c = apiClient();
  const view = chatRunnerView();
  if (!c || !view) return Promise.resolve();
  return act(`attach:${runnerId}`, async () => {
    setChatRunnerView(await c.attachChatRunner(runnerId, replace ? view.assignmentRevision : null));
  }, "Couldn't attach that runner.");
}

export function detachRunner(): Promise<void> {
  const c = apiClient();
  const view = chatRunnerView();
  if (!c || !view?.runner) return Promise.resolve();
  return act("detach", async () => { setChatRunnerView(await c.detachChatRunner(view.assignmentRevision)); }, "Couldn't detach the runner.");
}

export function setTool(id: string, on: boolean): Promise<void> {
  const c = apiClient();
  if (!c) return Promise.resolve();
  return act(`tool:${id}`, async () => { tools.set(await c.setChatRunnerTools({ [id]: on })); }, "Couldn't save that switch.");
}

export function setCapability(kind: "mcp_servers" | "skills", name: string, on: boolean): Promise<void> {
  const c = apiClient();
  if (!c) return Promise.resolve();
  return act(`${kind === "skills" ? "skill" : "mcp"}:${name}`, async () => {
    await c.setChatRunnerCapabilities({ [kind]: { [name]: on } });
  }, "Couldn't save that switch.");
}

/** The Chat's project instructions switch (the folder's AGENTS.md or CLAUDE.md). */
export function setProjectInstructions(on: boolean): Promise<void> {
  const c = apiClient();
  if (!c) return Promise.resolve();
  return act("project:instructions", async () => { await c.setChatRunnerCapabilities({ project_instructions: on }); }, "Couldn't save that switch.");
}

/** One project skill's switch (`.agents/skills/<name>` in the Chat's folder). */
export function setProjectSkill(name: string, on: boolean): Promise<void> {
  const c = apiClient();
  if (!c) return Promise.resolve();
  return act(`project-skill:${name}`, async () => { await c.setChatRunnerCapabilities({ project_skills: { [name]: on } }); }, "Couldn't save that switch.");
}

/** Called after the folder dialog changed the folder: read everything again. */
export const folderChanged = () => { invalidateComposerSkills({ chat: true }); return loadChatSettings(); };

/** Leaves nothing of a signed-out session on the page. */
export function resetChatSettings() {
  batch(() => { tools.set(null); caps.set(null); capsError.set(null); problem.set(null); busy.set(null); loading.set(false); });
}

onSessionEnd(resetChatSettings);
