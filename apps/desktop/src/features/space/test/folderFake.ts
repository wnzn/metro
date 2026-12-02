// Test-only: an assignment's folder routes as crates/server/src/folders.rs and
// runners.rs answer them, layered over the shared fake server (test/fakeServer.ts):
// the runner view carries `folder`, `folder_support` and the assignment revision
// (owner only; members learn only that it is custom), choosing and clearing
// are guarded by the revision (409 `assignment_changed`), browse lists
// directories only and flags unusable ones. Fake tokens and paths only.

import { BASE, header, TOKENS } from "../../../../test/fakeServer";

type Req = { method: string; url: string; headers: unknown; body?: string | null };
type World = { state: any; network: Record<string, (req: Req) => unknown>; addRunner: (...a: any[]) => { id: string } };

export type FakeFolder =
  | { custom: false }
  | { custom: true; path: string }
  | { custom: true; stale: true; problem: string };

export type Dir = { name: string; usable: boolean };

export function folderFake(f: World, sid: string, init: { folder?: FakeFolder; support?: string; organization?: boolean; holds?: boolean; runnerId?: string } = {}) {
  const st = {
    folder: init.folder ?? ({ custom: false } as FakeFolder),
    support: init.support ?? "supported",
    revision: 5,
    /** Which folder state the server holds at all (false: a server before 0.7.5 sends none). */
    holds: init.holds ?? true,
    /** Folders the runner's host has: path → its directories. */
    tree: {
      "/home/me": [{ name: "projects", usable: true }, { name: "Library", usable: false }, { name: "notes", usable: true }],
      "/home/me/projects": [{ name: "metro", usable: true }],
      "/home/me/projects/metro": [],
    } as Record<string, Dir[]>,
    start: "/home/me",
    truncated: false,
    /** folder → refusal text (422) for choose. */
    refuse: new Map<string, string>(),
    log: [] as { method: string; path: string; body: any }[],
  };
  const runnerSid = init.runnerId ? { id: init.runnerId } : f.addRunner("Laptop", init.organization ? "organization" : "personal", "alice");
  const space = f.state.spaces.get(sid);
  space.runnerToken = null;
  f.state.attached.set(sid, runnerSid.id);

  const userOf = (req: Req) => {
    const auth = header(req as any, "authorization") ?? "";
    return Object.keys(TOKENS).find((u) => auth === `Bearer ${TOKENS[u]}`) ?? "";
  };
  const reply = (status: number, body: unknown) => ({ status, body });
  const folderJson = (owner: boolean) => {
    const x = st.folder;
    if (!x.custom) return { custom: false };
    if ("stale" in x) return { custom: true, stale: true, problem: x.problem };
    return owner ? { custom: true, path: x.path } : { custom: true };
  };
  const base = f.network[`GET ${BASE}/v1/*`]!;
  const net: Record<string, (req: Req) => unknown> = {};
  const root = `${BASE}/v1/spaces/${sid}/runner`;

  net[`GET ${root}`] = (req) => {
    const answer = base(req) as { status: number; body: any };
    st.log.push({ method: "GET", path: `/v1/spaces/${sid}/runner`, body: null });
    if (answer.status !== 200 || !answer.body?.runner) return answer;
    const owner = space.owner === userOf(req);
    const body = { ...answer.body, runner: { ...answer.body.runner, visibility: init.organization ? "organization" : "personal" } };
    if (owner) body.assignment_revision = String(st.revision);
    if (st.holds) body.folder = folderJson(owner);
    if (st.holds && owner) body.folder_support = st.support;
    return { status: 200, body };
  };
  const owned = (req: Req) => {
    if (!space.members.has(userOf(req))) return reply(404, { error: "no such Space" });
    if (space.owner !== userOf(req)) return reply(403, { error: "only the owner can do that" });
    return null;
  };
  // Same codes as the server, different wording to catch prose-dependent recovery.
  const stale = () => reply(409, { error: "That revision is no longer current.", code: "assignment_changed" });
  const updateRequired = () => reply(409, { error: "A newer runner is needed.", code: "runner_update_required" });
  const noRunner = () => reply(409, { error: "There is no runner attached here.", code: "runner_not_configured" });
  net[`POST ${root}/folders/browse`] = (req) => {
    const body = req.body ? JSON.parse(req.body) : {};
    st.log.push({ method: "POST", path: `/v1/spaces/${sid}/runner/folders/browse`, body });
    const denied = owned(req);
    if (denied) return denied;
    if (!f.state.attached.has(sid)) return noRunner();
    if (st.support === "unsupported") return updateRequired();
    const path = body.path ?? st.start;
    const entries = st.tree[path];
    if (!entries) return reply(422, { error: "That folder doesn't exist.", code: "folder_missing" });
    const parent = path === "/" ? null : path.slice(0, path.lastIndexOf("/")) || "/";
    return reply(200, { path, parent, entries, truncated: st.truncated });
  };
  net[`POST ${root}/folder`] = (req) => {
    const body = JSON.parse(req.body ?? "{}");
    st.log.push({ method: "POST", path: `/v1/spaces/${sid}/runner/folder`, body });
    const denied = owned(req);
    if (denied) return denied;
    if (body.assignment_revision !== String(st.revision)) return stale();
    if (!f.state.attached.has(sid)) return noRunner();
    if (st.support === "unsupported") return updateRequired();
    const refusal = st.refuse.get(body.folder);
    if (refusal) return reply(422, { error: refusal, code: "folder_overlaps" });
    st.folder = { custom: true, path: body.folder };
    st.revision++;
    return reply(200, { folder: body.folder, assignment_revision: String(st.revision) });
  };
  net[`POST ${root}/folder/clear`] = (req) => {
    const body = JSON.parse(req.body ?? "{}");
    st.log.push({ method: "POST", path: `/v1/spaces/${sid}/runner/folder/clear`, body });
    const denied = owned(req);
    if (denied) return denied;
    if (body.assignment_revision !== String(st.revision)) return stale();
    if (!f.state.attached.has(sid)) return noRunner();
    if (!st.folder.custom) return reply(409, { error: "This Space already uses the default folder.", code: "folder_not_set" });
    st.folder = { custom: false };
    st.revision++;
    return reply(200, { assignment_revision: String(st.revision) });
  };
  return { st, net, runnerId: runnerSid.id, calls: (method: string, suffix = "") => st.log.filter((l) => l.method === method && l.path === `/v1/spaces/${sid}/runner${suffix}`) };
}
