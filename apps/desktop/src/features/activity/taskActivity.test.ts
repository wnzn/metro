import { expect, test } from "nsh/test";
import { toActivity } from "../../api/client";
import { MAX_TASK_END_EVENT_BYTES, readTaskEnd } from "./taskActivity";

const task = { task_id: "tk-0123456789abcdef", label: "dev server", state: "stopped" };
const read = (extra: Record<string, unknown>) => readTaskEnd(JSON.stringify({ ...task, ...extra }));

test("task ends accept max L4 command and tail even with JSON expansion, but reject oversized UTF-8 events", () => {
  const command = "\x01".repeat(2_000);
  const tail = "\x01".repeat(2_048);
  const widestPerson = { id: "\\".repeat(255), name: "\\".repeat(512) };
  const maximal = read({ command, tail, stop_reason: "person",
    stopped_by: { kind: "person", ...widestPerson }, started_by: widestPerson });
  expect(maximal?.tail).toBe(tail);
  expect(maximal?.stoppedBy).toBe(widestPerson.name);
  const oversized = JSON.stringify({ ...task, extra: "🧪".repeat(MAX_TASK_END_EVENT_BYTES / 4) });
  expect(oversized.length < MAX_TASK_END_EVENT_BYTES).toBe(true);
  expect(readTaskEnd(oversized)).toBe(null);
});

test("task stop attribution requires a validated person or an agent and the matching reason", () => {
  const person = { kind: "person", id: "oidc|bob", name: "Bob" };
  const agent = { kind: "agent", run_id: `run_${"1".repeat(32)}`,
    agent: { id: "ag-0123456789abcdef", handle: "_builder", name: "Builder" } };
  expect(read({ stop_reason: "person", stopped_by: person })?.stoppedBy).toBe("Bob");
  expect(read({ stop_reason: "agent", stopped_by: agent })?.stoppedBy).toBe("@_builder");
  expect(read({ stop_reason: "agent", stopped_by: { ...agent, agent: null } })?.stoppedBy).toBe("");
  expect(read({ stop_reason: "person", stopped_by: { kind: "other", id: "bob", name: "Bob" } })?.stoppedBy).toBe("");
  expect(read({ stop_reason: "person", stopped_by: { name: "Bob" } })?.stoppedBy).toBe("");
  expect(read({ stop_reason: "person", stopped_by: { ...person, id: "" } })?.stoppedBy).toBe("");
  expect(read({ stop_reason: "person", stopped_by: { ...person, name: "Bo\u202eb" } })?.stoppedBy).toBe("");
  expect(read({ stop_reason: "agent", stopped_by: { ...agent, run_id: null } })?.stoppedBy).toBe("");
  expect(read({ stop_reason: "person", stopped_by: agent })?.stoppedBy).toBe("");
  expect(read({ stop_reason: "runner_changed", stopped_by: person })?.stoppedBy).toBe("");
  expect(read({ state: "lost", stop_reason: "person", stopped_by: person })?.stoppedBy).toBe("");
});

test("wake IDs are validated in delivery order without imposing a count cap", () => {
  const ids = Array.from({ length: 600 }, (_, i) => `tk-${i.toString(16).padStart(16, "0")}`);
  const woken_by = [...ids.slice(0, 7), {}, "malformed", ...ids.slice(7)];
  expect(toActivity({ id: "wake", source: "agent", phase: "started", woken_by })?.wokenBy).toEqual(ids);
  expect(toActivity({ id: "wake", source: "agent", phase: "completed", woken_by })?.wokenBy).toBe(undefined);
});
