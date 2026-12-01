#!/usr/bin/env python3
"""Background tasks through the real server and standalone runner on Linux.

Only a loopback scripted model is used. Commands use files in a temporary
workspace as barriers so delivery does not depend on a task's sleep duration.
Optional gates: METRO_TEST_TASK_DOCKER_IMAGE (pinned Node Alpine image,
already present locally), or METRO_TEST_BUILTIN_DESKTOP_BIN (Linux launcher).
METRO_TEST_STANDALONE_PAGING=1 uses the real negotiated standalone wire;
METRO_TEST_STANDALONE_PAGING=wide also exercises a full multi-page snapshot.
METRO_TEST_STANDALONE_RECEIPTS=1 checks terminal commit and lost-ACK replay.
"""

from collections import deque
from contextlib import ExitStack, closing
from functools import partial
import hashlib
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import ipaddress
import json
import os
from pathlib import Path
import re
import secrets
import shlex
import shutil
import signal
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from urllib.parse import urlencode, urlsplit

from smoke import (
    HOST, MAX_BODY, SPACES, OpenAIModel, check_processes, clean_env, content_parts, create_space,
    issue_token, launch_server, main, proc_identity, read_events, remaining, request, require,
    start_child, start_server, temp_state, terminate, text_reply, tool_reply, wait_for_server,
)


TASK_TOOLS = {"workspace_task_" + name for name in ("start", "list", "output", "stop")}
FIXTURE_LIFETIME = 90


def fixture_process(root, tag, release, exit_code, tree, lifetime=FIXTURE_LIFETIME, final_line=None):
    """An in-group watchdog; it can clean up even after the runner is gone."""
    root = Path(root)
    group = os.getpgrp()
    require(group == os.getpid(), "fixture must exec as its own group leader")
    deadline = time.monotonic() + int(lifetime)

    def kill_own_group():
        require(os.getpgrp() == group, "fixture left its own group")
        # The caller is still a member, so this group cannot be recycled.
        os.killpg(group, signal.SIGKILL)

    try:
        (root / f"{tag}.expires").write_text(str(deadline), encoding="ascii")
        if tree == "tree":
            os.fork()  # Both members watch cleanup, even if the leader dies first.
        pid = os.getpid()
        record = root / f"{tag}.{pid}"
        temp = record.with_suffix(f".{pid}.tmp")
        temp.write_text(proc_identity(pid), encoding="ascii")
        temp.rename(record)
    except FileNotFoundError:
        kill_own_group()  # The harness closed before this task got to run.
    while True:
        if not root.is_dir() or (root / "cleanup").exists():
            kill_own_group()
        if time.monotonic() >= deadline:
            try:
                (root / f"{tag}.watchdog").touch()
            except FileNotFoundError:
                pass
            kill_own_group()
        if release == "release" and (root / f"release-{tag}").is_file():
            if final_line is not None:
                print(final_line, flush=True)
            return int(exit_code)
        time.sleep(0.05)


def fixture_identities(root, tag="*"):
    return [(int(p.suffix[1:]), p.read_text(encoding="ascii"))
            for p in root.glob(f"{tag}.*") if p.suffix[1:].isdigit()]


def fixture_cleanup(root):
    """Tell the exact owned groups to stop, then verify identities disappeared."""
    root = Path(root)
    (root / "cleanup").touch()
    deadline = time.monotonic() + 5
    while any(proc_identity(pid) == identity for pid, identity in fixture_identities(root)):
        require(time.monotonic() < deadline, "fixture process group survived independent cleanup")
        time.sleep(0.05)


def fixture_command(root, tag, output=None, *, gated=False, exit_code=0, tree=False,
                    check_env=False, lifetime=FIXTURE_LIFETIME, final_line=None):
    prefix = ('if [ "${METRO_RUNNER_TOKEN+x}" = x ]; then echo token-present; '
              'else echo clean-env; fi; ') if check_env else ""
    if output is not None:
        prefix += f"printf '%s\\n' {shlex.quote(output)}; "
    return prefix + "exec " + shlex.join([
        sys.executable, str(Path(__file__).resolve()), "--fixture-process", str(root), tag,
        "release" if gated else "-", str(exit_code), "tree" if tree else "-",
        str(lifetime), *([] if final_line is None else [final_line]),
    ])


def wait_for(children, model, deadline, probe, what):
    while True:
        check_processes(children, model)
        found = probe()
        if found:
            return found
        if time.monotonic() >= deadline:
            raise RuntimeError(f"timed out waiting for {what}")
        time.sleep(min(0.05, remaining(deadline)))


def text(message):
    return "\n".join(content_parts(message.get("content")))


def start_id(result, first_output=None):
    # Only the leading Start header identifies this call's task. The echoed
    # command and output are data and can contain other task IDs or fake blocks.
    header, _, _ = result.partition("\n")
    label = r'"(?:[^"\\]|\\.)*"'
    task = (re.match(rf'^Started background task (tk-[a-f0-9]{{16}}) {label}: ', header)
            or re.match(rf'^Background task (tk-[a-f0-9]{{16}}) {label} already ended: ', header))
    require(task, "task Start result has no id")
    tid = task[1]
    if first_output is not None:
        block = re.search(rf'(?:^|\n)<task-output id="{tid}">\n(.*?)\n</task-output>$',
                          result, re.DOTALL)
        require(block and first_output in block[1].splitlines(),
                f"task Start result did not contain {first_output!r} in its output block")
    return tid


def check_start_id_examples():
    tid, other = "tk-" + "0" * 16, "tk-" + "1" * 16
    header = f'Started background task {tid} "{other}": "echo ready {other}".'
    block = f'<task-output id="{tid}">\nready\n</task-output>'
    require(start_id(f"{header}\n{block}", "ready") == tid, "wrong running Start id")
    ended = f'Background task {tid} "quick" already ended: finished. Its output:'
    require(start_id(f"{ended}\n{block}", "ready") == tid, "wrong quick Start id")
    for bogus in (
        f"Echo {tid}.\n{block}",
        f"{header} No output yet.",
        f"{header}\n{block.replace(tid, other)}",
        f"{header}\n{block.replace('ready', 'not ready')}",
        f"{header}\n{block}\nextra text",
    ):
        try:
            start_id(bogus, "ready")
        except RuntimeError:
            continue
        raise RuntimeError("Start parser accepted unrelated output")


CLAIM_PATH = "/v1/runner/claim"
LEGACY_REPORT = "/v1/runner/tasks"
PAGED_OPEN = f"{LEGACY_REPORT}/paged/open"
PAGED_REPORT = f"{LEGACY_REPORT}/paged"


class RunnerWire(ThreadingHTTPServer):
    """Loopback-only relay; do not retain credentials, commands or output."""
    def __init__(self, backend, *, legacy):
        super().__init__((HOST, 0), RunnerWireHandler)
        self.backend = backend
        self.legacy = legacy
        self.lock = threading.Lock()
        self.error = None
        self.offers = 0
        self.legacy_reports = 0
        self.paged_requests = 0
        self.heads = set()
        self.pages = {}
        self.stops = set()
        self.read_orders = set()
        self.read_answers = set()
        self.terminal_acks = []
        self.hold_after_first_terminal = False
        self.drop_first_terminal = False
        self.paused = False

    def observe(self, path, body, status, headers, response):
        with self.lock:
            self.offers += int("metro-tasks-paging" in headers)
            if path == LEGACY_REPORT and status == 200:
                self.legacy_reports += 1
            if path in (PAGED_OPEN, PAGED_REPORT):
                self.paged_requests += 1
            if status != 200 or path not in (PAGED_OPEN, PAGED_REPORT):
                return
            reply = json.loads(response)
            if path == PAGED_OPEN:
                self.heads.add(reply["epoch"])
                return
            sent = json.loads(body)
            page = sent.get("page")
            disposition = reply["progress"]["disposition"]
            drop_reply = False
            if page and disposition.get("kind") == "ack" and disposition.get("accepted") == page["position"]:
                pos = page["position"]
                self.pages[sent["epoch"], pos["snapshot"], pos["page"]] = (
                    page["final"], {task["id"] for task in page["tasks"] if task["state"] == "running"},
                )
                ids = disposition.get("terminal_ids", [])
                if ids:
                    self.terminal_acks.append((sent["epoch"], pos["snapshot"], pos["page"],
                                               hashlib.sha256(body).digest(), tuple(ids)))
                    if self.hold_after_first_terminal and len(self.terminal_acks) == 1:
                        self.paused = True
                        drop_reply = self.drop_first_terminal
            self.stops.update(reply["orders"].get("stop", []))
            self.read_orders.update((r["id"], r["task_id"]) for r in reply["orders"].get("reads", []))
            self.read_answers.update((r["id"], r["task_id"]) for r in sent.get("reads", []) if r["ok"])
            return drop_reply

    def assert_legacy(self):
        with self.lock:
            require(not self.error, self.error)
            require(self.legacy_reports > 0 and not self.offers and not self.paged_requests,
                    "legacy-peer simulation unexpectedly negotiated or never reported")


class RunnerWireHandler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        relay = self.server
        conn = http.client.HTTPConnection(HOST, relay.backend, timeout=10)
        try:
            require(self.path in (CLAIM_PATH, LEGACY_REPORT, PAGED_OPEN, PAGED_REPORT,
                                  "/v1/runner/capabilities")
                    or re.fullmatch(r"/v1/runner/jobs/[a-zA-Z0-9_-]+/(result|heartbeat)", self.path),
                    "unexpected runner relay path")
            length = int(self.headers.get("Content-Length", "0"))
            require(0 <= length <= MAX_BODY, "runner relay request exceeds its bound")
            self.connection.settimeout(10)
            body = self.rfile.read(length)
            with relay.lock:
                paused = relay.paused
            if paused:
                self.send_error(503)
                return
            if relay.legacy and self.path == CLAIM_PATH:
                claim = json.loads(body)
                if isinstance(claim.get("runner"), dict):
                    advertised = claim["runner"]
                    advertised["features"] = [f for f in advertised.get("features", [])
                                              if f != "tasks_paged_v1"]
                    advertised.pop("task_paging", None)
                    body = json.dumps(claim).encode()
            conn.request("POST", self.path, body, {
                name: self.headers[name]
                for name in ("Authorization", "Content-Type", "Accept", "X-Metro-Runner-Protocol")
                if name in self.headers
            })
            with conn.getresponse() as upstream:
                response = upstream.read(MAX_BODY + 1)
                require(len(response) <= MAX_BODY, "runner relay response exceeds its bound")
                forwarded = {name.lower(): value for name, value in upstream.getheaders()
                             if name.lower() in ("content-type", "metro-tasks-paging", "metro-tasks-fence",
                                                 "x-metro-runner-update")}
                if relay.observe(self.path, body, upstream.status, forwarded, response):
                    self.close_connection = True  # Deliberately lose one committed ACK.
                    return
                self.send_response(upstream.status)
            for name, value in forwarded.items():
                self.send_header(name, value)
            self.send_header("Content-Length", str(len(response)))
            self.end_headers()
            self.wfile.write(response)
        except (BrokenPipeError, ConnectionResetError):
            pass  # A stopped runner may disconnect an in-flight exchange.
        except Exception:
            with relay.lock:
                relay.error = "runner wire relay failed while forwarding an exchange"
            self.send_error(502)
        finally:
            conn.close()


def runner_wire(stack, port, *, legacy=False):
    wire = stack.enter_context(RunnerWire(port, legacy=legacy))
    thread = threading.Thread(target=wire.serve_forever, kwargs={"poll_interval": 0.05})
    thread.start()
    stack.callback(thread.join, 3)
    stack.callback(wire.shutdown)
    return wire


class TaskModel(OpenAIModel):
    def __init__(self):
        super().__init__()
        self.steps = deque()

    def respond(self, request):
        require(self.steps, "unexpected extra completion (possibly a duplicate wake)")
        return self.steps.popleft()(request)

    def call(self, name, **arguments):
        return tool_reply(f"task-test-{self.stage}", {
            "name": name, "arguments": json.dumps(arguments),
        })

    def first(self, tag, response, *, legacy=False, docker=False):
        def respond(request):
            messages = request["messages"]
            require(tag in text(messages[-1]), f"{tag}: missing the triggering message")
            system = "\n".join(text(m) for m in messages if m["role"] == "system")
            tools = {t["function"]["name"] for t in request.get("tools", [])}
            if legacy:
                require(not TASK_TOOLS & tools, "task tools offered to a legacy runner")
                require("it needs Metro 0.7.4" in system, "missing legacy-runner explanation")
            else:
                require(TASK_TOOLS <= tools, "runner task tools not offered")
                phrase = ("workspace_shell has no network access, background tasks do."
                          if docker else "This Space's runner is Linux")
                require(phrase in system, "runner platform or network rule missing from prompt")
            return response()
        return respond

    def result(self, response, *needles):
        def respond(request):
            results = [text(m) for m in request["messages"] if m["role"] == "tool"]
            require(results and all(n in results[-1] for n in needles),
                    f"missing expected strings in latest tool result: {needles}")
            return response(results[-1])
        return respond

    def notice(self, ids, response, *, wake, tail=None):
        def respond(request):
            messages = request["messages"]
            users = "\n".join(text(m) for m in messages if m["role"] == "user")
            system = "\n".join(text(m) for m in messages if m["role"] == "system")
            require((("because a background task ended" in system) == wake),
                    "task notice used the wrong delivery path")
            require(ids and '"kind":"task_ended"' in users and all(tid in users for tid in ids),
                    "structured task notice missing from the model request")
            if tail:
                require(f"<task-output id=\"{ids[0]}\">" in users and tail in users,
                        "task notice omitted the output tail")
            return response()
        return respond


def run_tasks(server, runner, timeout):
    require(sys.platform == "linux" and Path("/proc/self/stat").is_file(),
            "the task gate requires Linux procfs for process-tree checks")
    check_start_id_examples()
    alice, bob, outsider = (secrets.token_hex(24) for _ in range(3))
    with temp_state() as directory, ExitStack() as stack:
        state = Path(directory)
        control = state / "fixture-processes"
        control.mkdir(mode=0o700)
        # Runs after the child shutdown callbacks, including after SIGKILL
        # of a runner whose replacement failed to sweep the orphan group.
        stack.callback(fixture_cleanup, control)
        workspace = state / "workspace"
        workspace.mkdir()
        model = TaskModel()
        deadline = time.monotonic() + timeout
        env = clean_env(directory)
        port, children = start_server(stack, server, state, env,
                                      {"alice": alice, "bob": bob, "outsider": outsider},
                                      model, deadline)
        wire = runner_wire(stack, port, legacy=True)
        call = partial(request, port, deadline)
        sid = create_space(call, alice, "Background task gate")
        space = f"{SPACES}/{sid}"
        room = f"{space}/rooms/lobby"
        call(alice, "POST", f"{space}/members", body={"user_id": "bob"})
        token = issue_token(call, alice, f"{space}/runner-token", "issue standalone token")
        runner_env = env | {
            "METRO_RUNNER_TOKEN": token,
            "METRO_SERVER_URL": f"http://{HOST}:{wire.server_port}",
            "METRO_WORKSPACE": str(workspace),
            "METRO_RUNNER_STATE_DIR": str(state / "runner-state"),
        }

        def start_runner():
            child = start_child(stack, "runner", runner, state, runner_env)
            children.append(child)
            return child

        standalone = start_runner()

        wait = partial(wait_for, children, model, deadline)

        def events(after=0, *, where=room):
            return read_events(call, alice, where, after)

        def since(after, pred, what, *, where=room):
            return wait(lambda: next((e for e in events(after, where=where) if pred(e)), None),
                        what)

        def mark(where=room):
            return max((e["id"] for e in events(where=where)), default=0)

        def ask(tag, who=alice, *, where=room):
            call(who, "POST", f"{where}/messages", body={"text": f"@agent {tag}",
                                                       "invoke_agent": True})

        def reply(after, tag, *, where=room):
            return since(after, lambda e: e["kind"] == "agent" and e["text"] == tag, tag,
                         where=where)

        def list_tasks(who=alice, **params):
            return call(who, "GET", f"{space}/tasks?{urlencode({'room_id': 'lobby'} | params)}",
                        read_json=True)

        def row(label):
            return next((t for t in list_tasks()["tasks"] if t["label"] == label), None)

        def end(after, task, *, where=room):
            e = since(after, lambda e: e["kind"] == "task_ended"
                      and json.loads(e["text"])["task_id"] == task["id"],
                      f"{task['label']} to end", where=where)
            return e, json.loads(e["text"])

        def wake_marks(evs, tid):
            return [e for e in evs if tid in (e.get("activity") or {}).get("woken_by", [])]

        def assert_wake(after, task):
            wakes = wake_marks(events(after), task["id"])
            require(len(wakes) == 1, "expected exactly one new wake run")
            activity = wakes[0]["activity"]
            require(activity["id"] != task["run_id"]
                    and activity["agent"]["id"] == task["agent"]["id"],
                    "wake didn't use the task's original agent in a distinct run")
            runs = call(alice, "GET", "/v1/runs", read_json=True)["runs"]
            require(any(r["id"] == activity["id"] and r["actor"] == task["started_by"]["id"]
                        and r["room_id"] == task["room_id"] for r in runs),
                    "wake didn't act as the task's starter in its source room")

        def begin(label, command, *, who=alice, where=room, allow_quick=False, first_output=None):
            after = mark(where)
            ack = f"accepted {label}"
            result_ids = []

            def started(result):
                result_ids.append(start_id(result, first_output))
                return text_reply(ack)

            model.steps.extend([
                model.first(label, lambda: model.call("workspace_task_start",
                                                     label=label, command=command)),
                model.result(started, label, *(() if allow_quick else ("Started background task",))),
            ])
            ask(label, who, where=where)
            return after, ack, result_ids

        def wait_row(label, result_ids, state="running"):
            def find():
                if not result_ids:
                    return None
                task = row(label)
                if task:
                    require(task["id"] == result_ids[0], f"{label}: Start and authenticated task row disagree")
                return task if task and task["state"] == state else None
            return wait(find, f"{label} in state {state}")

        def gated(tag, output, exit_code=0):
            return fixture_command(control, tag, output, gated=True, exit_code=exit_code)

        def release(tag):
            (control / f"release-{tag}").touch()

        def process_tree(tag, output=None):
            return fixture_command(control, tag, output, tree=True)

        def identities(tag):
            def pair():
                ids = fixture_identities(control, tag)
                return ids if len(ids) == 2 else None
            ids = wait(pair, f"parent and child PIDs for {tag}")
            require(all(proc_identity(pid) == identity for pid, identity in ids),
                    f"fixture process for {tag} already gone before Stop")
            return ids

        def death_check(tag, ids):
            expiry = float((control / f"{tag}.expires").read_text(encoding="ascii"))
            cutoff = min(deadline, time.monotonic() + 15, expiry - 1)
            require(cutoff > time.monotonic(), f"{tag}: fixture is too old to prove process death")
            require(all(proc_identity(p) == identity for p, identity in ids),
                    f"{tag}: process already gone before the operation")

            def prove():
                def disappeared():
                    require(not (control / f"{tag}.watchdog").exists(),
                            f"{tag}: the fixture watchdog fired instead of runner cleanup")
                    require(time.monotonic() < cutoff, f"{tag}: process-death deadline exceeded")
                    return all(proc_identity(p) != identity for p, identity in ids)
                wait_for(children, model, cutoff, disappeared, f"{tag} process group to die")
            return prove

        caps = wait(lambda: (lambda r: r if r and r["tasks"] == "supported" else None)(
            call(alice, "GET", f"{space}/capabilities", read_json=True)["runner"]),
            "standalone task capability")
        platform = caps["platform"]
        require(platform["os"] == "linux"
                and all(platform[key] for key in ("os_version", "arch", "shell")),
                "real runner did not report OS, version, architecture and shell")

        legacy = f"{SPACES}/{create_space(call, alice, 'Legacy task capability')}"
        legacy_room = f"{legacy}/rooms/lobby"
        old_token = issue_token(call, alice, f"{legacy}/runner-token", "issue legacy token")
        call(old_token, "POST", "/v1/runner/claim", body={"version": "0.7.3"})
        old_caps = call(alice, "GET", f"{legacy}/capabilities", read_json=True)["runner"]
        require(old_caps["tasks"] == "unsupported", "old claim incorrectly supports tasks")
        model.steps.append(model.first("legacy probe", lambda: text_reply("legacy checked"),
                                       legacy=True))
        ask("legacy probe", where=legacy_room)
        reply(0, "legacy checked", where=legacy_room)

        # Start under the default policy. The originating run completes, but
        # the task and its whole process tree are still live.
        after, ack, result_ids = begin("stop fixture", process_tree("stop", "ready"),
                                       first_output="ready")
        approval = since(after, lambda e: e["kind"] == "shell_approval", "task approval")
        approve = json.loads(approval["text"])["approval_id"]
        require(not fixture_identities(control, "stop"), "task ran before approval")
        call(alice, "POST", f"{space}/shell-approvals/{approve}", body={"decision": "approve"})
        reply(after, ack)
        task = wait_row("stop fixture", result_ids)
        ids = identities("stop")
        page = wait(lambda: (lambda p: p if any(t["id"] == task["id"] and "ready" in
                                               (t["tail"] or "") for t in p["tasks"]) else None)(
            list_tasks(bob, state="running")), "member's live task output")
        require(page["counts"] == {"running": 1, "running_here": 1}
                and task["started_by"]["id"] == "alice" and task["room_id"] == "lobby",
                "member's task count or origin was wrong")
        model.steps.extend([
            model.first("list running fixtures", lambda: model.call("workspace_task_list")),
            model.result(lambda _: text_reply("task tools listed the task"), task["id"],
                         "stop fixture", "running"),
        ])
        ask("list running fixtures", bob)
        reply(after, "task tools listed the task")
        stop = f"{space}/tasks/{task['id']}/stop"
        call(outsider, "GET", f"{space}/tasks", expect=(404,))
        call(outsider, "POST", stop, body={}, expect=(404,))
        call(alice, "POST", f"{legacy}/tasks/{task['id']}/stop", body={}, expect=(404,))
        model.steps.append(model.notice([task["id"]], lambda: text_reply("stop wake"),
                                        wake=True, tail="ready"))
        died = death_check("stop", ids)
        call(bob, "POST", stop, body={}, expect=(202,))
        died()
        _, payload = end(after, task)
        require(payload["state"] == "stopped" and payload["stop_reason"] == "person"
                and payload["stopped_by"]["id"] == "bob", "wrong Stop attribution")
        reply(after, "stop wake")
        assert_wake(after, task)
        call(bob, "POST", stop, body={}, expect=(409,))

        call(alice, "PUT", f"{space}/shell-policy", body={"shell_mode": "allow", "approver": "owner"})
        # Observe that the actual task environment lacks the runner token.
        # Only print a sentinel, so a regression cannot put a secret in the transcript.
        after, ack, result_ids = begin("failure fixture", fixture_command(
            control, "failure", "failure-tail", gated=True, exit_code=3, check_env=True))
        reply(after, ack)
        task = wait_row("failure fixture", result_ids)
        model.steps.extend([
            model.notice([task["id"]], lambda: model.call("workspace_task_output",
                                                         task_id=task["id"], offset=0),
                         wake=True, tail="failure-tail"),
            model.result(lambda result: text_reply("failure wake") if "token-present" not in result
                         else text_reply("unexpected environment"), "clean-env\nfailure-tail"),
        ])
        release("failure")
        _, payload = end(after, task)
        require(payload["state"] == "exited" and payload["exit_code"] == 3, "wrong exit status")
        reply(after, "failure wake")
        assert_wake(after, task)

        # Same live run is held in a foreground tool until the task has
        # ended. Its next completion gets the notice, not a second run.
        after = mark()
        live_id = []
        def hold(result):
            live_id.append(start_id(result))
            return model.call("workspace_shell", command=fixture_command(control, "hold", gated=True))

        model.steps.extend([
            model.first("live fixture", lambda: model.call("workspace_task_start",
                                                           label="live fixture",
                                                           command=gated("live", "live-tail"))),
            model.result(hold, "Started background task"),
            model.notice(live_id, lambda: text_reply("live delivery"), wake=False, tail="live-tail"),
        ])
        ask("live fixture")
        task = wait_row("live fixture", live_id)
        since(after, lambda e: e["kind"] == "tool_call" and "workspace.shell" in e["text"],
              "the starting run's foreground tool call")
        release("live")
        ended, _ = end(after, task)
        release("hold")
        reply(after, "live delivery")
        receipts = [e for e in events(after) if e["kind"] == "steered"
                    and e["activity"]["steered"] == ended["id"]]
        require(len(receipts) == 1 and receipts[0]["activity"]["id"] == task["run_id"]
                and not wake_marks(events(after), task["id"]), "live notice was duplicated or rerouted")

        # Immediate exit returns either a start result with a following notice
        # or the already-ended result. Both orders must produce one end event
        # and must not start a second run.
        after, ack, result_ids = begin("quick fixture", "printf 'ready\\n'; exit 0",
                                       allow_quick=True, first_output="ready")
        reply(after, ack)
        task = wait_row("quick fixture", result_ids, "exited")
        _, payload = end(after, task)
        require(payload["exit_code"] == 0 and "ready" in (payload["tail"] or ""),
                "quick exit lost its result")
        require(not wake_marks(events(after), task["id"]), "quick exit started a duplicate run")

        # Membership is checked again at termination, and a member can stop
        # the task even after the starter loses access.
        after, ack, result_ids = begin("removed fixture", gated("removed", "left-running"), who=bob)
        reply(after, ack)
        task = wait_row("removed fixture", result_ids)
        call(alice, "DELETE", f"{space}/members", body={"user_id": "bob"})
        require(not row("removed fixture")["started_by"]["member"],
                "removed starter is still shown as a member")
        stop = f"{space}/tasks/{task['id']}/stop"
        call(bob, "GET", f"{space}/tasks", expect=(404,))
        call(bob, "POST", stop, body={}, expect=(404,))
        call(alice, "POST", stop, body={}, expect=(202,))
        end(after, task)
        since(after, lambda e: e["kind"] == "error" and "no longer a member" in e["text"]
              and "removed fixture" in e["text"], "the removed starter's visible refusal note")
        require(not wake_marks(events(after), task["id"]), "removed member's agent was woken")

        # Keep the host and credential, but replace a crashed runner. The
        # real journal sweep must kill the orphan and report it lost.
        after, ack, result_ids = begin("restart fixture", process_tree("crash"))
        reply(after, ack)
        task = wait_row("restart fixture", result_ids)
        ids = identities("crash")
        model.steps.append(model.notice([task["id"]], lambda: text_reply("restart wake"), wake=True))
        died = death_check("crash", ids)
        child, _ = standalone
        child.kill()
        child.wait(timeout=remaining(deadline))
        children.remove(standalone)
        require(all(proc_identity(pid) == identity for pid, identity in ids),
                "the recorded task processes did not survive the old runner's SIGKILL")
        start_runner()
        died()
        _, payload = end(after, task)
        require(payload["state"] == "lost" and payload["stop_reason"] == "runner_restarted",
                "replacement runner did not report a restart loss")
        reply(after, "restart wake")
        assert_wake(after, task)

        after, ack, result_ids = begin("chain source", gated("chain-source", "first-tail"))
        reply(after, ack)
        task = wait_row("chain source", result_ids)
        chain_ids = []

        def chain_started(result):
            chain_ids.append(start_id(result))
            return text_reply("chain child started")

        model.steps.extend([
            model.notice([task["id"]], lambda: model.call("workspace_task_start",
                         label="chain child", command=gated("chain-child", "second-tail")), wake=True),
            model.result(chain_started, "Started background task"),
        ])
        release("chain-source")
        reply(after, "chain child started")
        assert_wake(after, task)
        chain_child = wait_row("chain child", chain_ids)
        require(chain_child["run_id"] == wake_marks(events(after), task["id"])[0]["activity"]["id"],
                "the new task did not originate in the wake run")
        model.steps.append(model.notice([chain_child["id"]], lambda: text_reply("chain child ended"),
                                        wake=True, tail="second-tail"))
        release("chain-child")
        reply(after, "chain child ended")
        assert_wake(after, chain_child)

        after, ack, result_ids = begin("agent stop target", process_tree("agent"))
        reply(after, ack)
        task = wait_row("agent stop target", result_ids)
        ids = identities("agent")
        model.steps.extend([
            model.first("agent stop request", lambda: model.call("workspace_task_stop",
                                                                task_id=task["id"])),
            model.result(lambda _: text_reply("agent stop finished"), "stopped by"),
        ])
        died = death_check("agent", ids)
        ask("agent stop request")
        died()
        reply(after, "agent stop finished")
        _, payload = end(after, task)
        require(payload["state"] == "stopped" and payload["stop_reason"] == "agent"
                and payload["wake"] == "none" and not wake_marks(events(after), task["id"]),
                "agent Stop didn't suppress the redundant wake")

        after = mark()
        call(alice, "POST", f"{room}/messages", body={"text": "thread deletion anchor"})
        anchor_event = since(after, lambda e: e["kind"] == "message"
                             and e["text"] == "thread deletion anchor", "thread anchor")
        thread = call(alice, "POST", f"{room}/events/{anchor_event['id']}/thread", body={},
                      read_json=True)
        thread_path = f"{space}/rooms/{thread['id']}"
        after, ack, result_ids = begin("thread task", process_tree("thread"), where=thread_path)
        reply(after, ack, where=thread_path)
        ids = identities("thread")
        thread_task = wait_row("thread task", result_ids)
        require(thread_task["room_id"] == thread["id"] and thread_task["thread"],
                "task didn't keep its source thread")
        after = mark()
        died = death_check("thread", ids)
        call(alice, "DELETE", thread_path)
        died()
        call(alice, "GET", f"{thread_path}/events", expect=(404,))
        require(row("thread task") is None and not any(e["kind"] == "task_ended" for e in events(after)),
                "deleted thread left a task row or posted an end to its parent")

        detach = []
        after = mark()
        for i in (1, 2):
            label = f"detach fixture {i}"
            tag = f"detach{i}"
            started, ack, result_ids = begin(label, process_tree(tag))
            reply(started, ack)
            detach.append((wait_row(label, result_ids), tag, identities(tag)))
        model.steps.append(model.notice([t["id"] for t, _, _ in detach],
                                        lambda: text_reply("batched detach wake"), wake=True))
        checks = [death_check(tag, ids) for _, tag, ids in detach]
        call(alice, "DELETE", f"{space}/runner-token")
        for check in checks:
            check()
        for task, _, _ in detach:
            _, payload = end(after, task)
            require(payload["state"] == "stopped" and payload["stop_reason"] == "runner_changed",
                    "detach did not end every task as stopped")
        reply(after, "batched detach wake")
        batches = wake_marks(events(after), detach[0][0]["id"])
        require(len(batches) == 1 and batches == wake_marks(events(after), detach[1][0]["id"]),
                "detach wakes weren't batched into one run")

        # People list pagination isn't runner report paging. This gate
        # deliberately exercises the older task-capable peer's claim shape.
        first = list_tasks(state="ended", limit=1)
        require(len(first["tasks"]) == 1 and first["next_cursor"], "missing task list cursor")
        second = list_tasks(state="ended", limit=1, cursor=first["next_cursor"])
        require(len(second["tasks"]) == 1 and first["tasks"][0]["id"] != second["tasks"][0]["id"]
                and first["counts"] == second["counts"] == {"running": 0, "running_here": 0},
                "task list cursor repeated a row or changed totals")

        ends = [json.loads(e["text"])["task_id"] for e in events() if e["kind"] == "task_ended"]
        require(len(ends) == len(set(ends)) == 11, "a task end event was missing or duplicated")
        require(not model.steps, "the scripted model did not receive every expected turn")
        check_processes(children, model)
        wire.assert_legacy()
    print("PASS: simulated legacy task-report peer and 0.7.3 claim; runner OS; "
          "approval, initial Start output, running count; "
          "member Stop and process tree; exit, wake and live delivery; quick exit; "
          "membership revocation; crash recovery; wake chains; agent Stop; "
          "thread deletion; batched detach; task list cursor.")


def docker_fixture_env(directory, deadline):
    """Use the caller's local Docker daemon without reusing their Docker config."""
    docker = shutil.which("docker")
    require(docker, "Docker fixture needs the Docker CLI on PATH")
    # Resolve the caller's selection before replacing HOME. In particular,
    # rootless CI pulls the image into a non-default daemon via DOCKER_HOST.
    try:
        selected = subprocess.run(
            [docker, "context", "inspect", "--format", "{{.Endpoints.docker.Host}}"],
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
            timeout=remaining(deadline), check=False,
        )
    except (OSError, subprocess.TimeoutExpired):
        raise RuntimeError("Docker fixture could not inspect the active Docker context") from None
    require(selected.returncode == 0,
            "Docker fixture could not resolve the active daemon; check DOCKER_HOST and DOCKER_CONTEXT")
    endpoint = selected.stdout.strip()
    require(endpoint.startswith("unix:///") and len(endpoint) > len("unix:///")
            and not any(ord(c) < 32 or ord(c) == 127 for c in endpoint),
            "Docker fixture needs a local Unix-socket Docker context for the workspace bind mount")
    return os.path.abspath(docker), clean_env(directory) | {"DOCKER_HOST": endpoint}


def check_docker_runner_start(runner, state, env, deadline):
    """Classify the preflight failure, never print child output or env values."""
    try:
        checked = subprocess.run(
            [str(runner), "--check-start"], cwd=state, env=env, stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, timeout=remaining(deadline),
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired):
        raise RuntimeError("Docker runner startup check could not run; check the extracted executable") from None
    if checked.returncode:
        diagnostic = checked.stderr
        if b"docker sandbox preflight failed" in diagnostic:
            hint = "check access to the selected Docker daemon and pull the pinned fixture image there"
        elif b"cannot open workspace" in diagnostic:
            hint = "check host permissions and kernel support for the temporary workspace"
        elif b"configuration error" in diagnostic:
            hint = "check the fixture runner configuration and local Docker context"
        else:
            hint = "check that the extracted runner binary can execute on this host"
        raise RuntimeError(f"Docker runner startup check failed (status {checked.returncode}); {hint}")


_DOCKER_TOOL_DIAGNOSTIC = re.compile(
    r"\b(?:workspace\.shell|stdout|stderr|ok|failed|docker|oci runtime|runc|"
    r"error response from daemon|unable to start container process|permission denied|"
    r"invalid mount config|bind source path does not exist|"
    r"operation not permitted|no such file or directory|not supported|"
    r"cgroup(?:s|2)?|cpu|memory(?:-swap)?|pids|systemd|mount|sandbox|"
    r"no route to host|network unreachable|connection refused|timed out|wget|"
    r"shell-network-denied|unexpected-shell-network|metro-task-http-ok)\b",
    re.IGNORECASE,
)
_SHELL_EXIT = re.compile(r"exit: (-?[0-9]{1,3}|signal [0-9]{1,3})", re.ASCII)


def require_networkless_shell(result):
    # Report only fixed diagnostic vocabulary and a numeric exit status:
    # Docker errors may include paths, environment values or credentials.
    lines = ["".join(c for c in line if c.isprintable()).strip()
             for line in result[:4096].splitlines()]
    exit_line = next((line for line in lines if _SHELL_EXIT.fullmatch(line)), None)
    checks = {
        "exit-zero": exit_line == "exit: 0",
        "denial-marker-present": "shell-network-denied" in lines,
        "http-marker-absent": "metro-task-http-ok" not in result,
        "unexpected-success-marker-absent": "unexpected-shell-network" not in result,
    }
    if all(checks.values()):
        return
    failed = ", ".join(name for name, passed in checks.items() if not passed)
    excerpt = " ".join(match.group().lower()
                       for match in _DOCKER_TOOL_DIAGNOSTIC.finditer(" ".join(lines)))[:240]
    raise RuntimeError(
        f"foreground Docker shell probe failed [{failed}]; "
        f"reported exit={exit_line or '(missing)'}; "
        f"safe excerpt: {excerpt or '(no recognized text)'}"
    )


def run_docker_network(server, runner, timeout):
    """Docker CI only: real default-bridge HTTP vs. a networkless shell."""
    image = os.environ["METRO_TEST_TASK_DOCKER_IMAGE"]
    require(re.fullmatch(r"[a-z0-9/._-]+@sha256:[a-f0-9]{64}", image),
            "the Docker test needs a pinned Node Alpine fixture image")
    deadline = time.monotonic() + timeout
    alice = secrets.token_hex(24)
    # The Actions service uses PrivateTmp, but its separate Docker daemon
    # resolves host bind mounts in its own namespace. RUNNER_TEMP is under
    # the shared runner work tree, not the service's private /tmp.
    runner_temp = os.environ.get("RUNNER_TEMP")
    try:
        state_dir = (tempfile.TemporaryDirectory(prefix="metro-docker-task-", dir=runner_temp)
                     if runner_temp else temp_state())
    except OSError:
        raise RuntimeError("Docker fixture could not create its state; check RUNNER_TEMP permissions") from None
    with state_dir as directory, ExitStack() as stack:
        docker_bin, docker_env = docker_fixture_env(directory, deadline)

        def docker(*args, hint):
            try:
                result = subprocess.run([docker_bin, *args], env=docker_env, stdout=subprocess.PIPE,
                                        stderr=subprocess.DEVNULL, text=True,
                                        timeout=remaining(deadline), check=False)
            except (OSError, subprocess.TimeoutExpired):
                raise RuntimeError(f"Docker fixture {args[0]} could not complete; {hint}") from None
            require(result.returncode == 0, f"Docker fixture {args[0]} failed; {hint}")
            return result.stdout.strip()

        state = Path(directory)
        workspace = state / "workspace"
        workspace.mkdir()
        probe = workspace / "bind-probe"
        probe.write_text("metro-docker-workspace\n", encoding="ascii")
        # Docker mounts only the workspace. Let the sandbox UID read it
        # even under umask 077, without opening the private state directory.
        workspace.chmod(0o755)
        probe.chmod(0o644)
        mounted = docker("run", "--pull=never", "--rm", "--network=none", "--user", "65534:65534",
                         "--mount", f"type=bind,source={workspace},target=/workspace,readonly",
                         "--entrypoint", "/bin/cat", image, "/workspace/bind-probe",
                         hint="the Docker daemon must see and read the workspace bind mount; "
                              "use a shared RUNNER_TEMP rather than service-private /tmp")
        require(mounted == "metro-docker-workspace", "Docker bind-mount probe returned the wrong workspace")

        fixture = docker("run", "--pull=never", "--rm", "-d", "--network", "bridge", image,
                         "node", "-e", "setTimeout(() => process.exit(0), 90000); "
                         "require('node:http').createServer((_, res) => "
                         "res.end('metro-task-http-ok\\n')).listen(8080, '0.0.0.0')",
                         hint="check access to the selected daemon and pull the pinned image there")
        require(re.fullmatch(r"[0-9a-f]{64}", fixture), "Docker did not return a full container ID")

        def remove_fixture():
            try:
                subprocess.run([docker_bin, "rm", "-f", fixture], env=docker_env,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                               timeout=5, check=False)  # May already have self-expired.
            except (OSError, subprocess.TimeoutExpired):
                raise RuntimeError("Docker fixture cleanup could not complete on the selected daemon") from None

        stack.callback(remove_fixture)
        raw_host = docker("inspect", "--format", "{{.NetworkSettings.Networks.bridge.IPAddress}}",
                          fixture, hint="check that the HTTP fixture is running on Docker's default bridge")
        try:
            host = ipaddress.IPv4Address(raw_host)
        except ValueError:
            raise RuntimeError("Docker fixture did not get an IPv4 address on the default bridge") from None
        require(host.is_private and not host.is_loopback, "fixture is not on a private bridge")
        fetch = f"wget -qO- -T 3 http://{host}:8080/"
        model = TaskModel()
        env = clean_env(directory)
        port, children = start_server(stack, server, state, env, {"alice": alice}, model, deadline)
        call = partial(request, port, deadline)
        space = f"{SPACES}/{create_space(call, alice, 'Docker task network')}"
        room = f"{space}/rooms/lobby"
        token = issue_token(call, alice, f"{space}/runner-token", "issue Docker runner token")
        runner_env = docker_env | {
            "METRO_RUNNER_TOKEN": token,
            "METRO_SERVER_URL": f"http://{HOST}:{port}",
            "METRO_WORKSPACE": str(workspace),
            "METRO_RUNNER_STATE_DIR": str(state / "runner-state"),
            "METRO_SANDBOX": "docker",
            "METRO_SANDBOX_IMAGE": image,
            "METRO_DOCKER_BIN": docker_bin,
        }
        check_docker_runner_start(runner, state, runner_env, deadline)
        children.append(start_child(stack, "docker runner", runner, state, runner_env))
        while True:
            check_processes(children, model)
            caps = call(alice, "GET", f"{space}/capabilities", read_json=True)["runner"]
            if caps and caps["tasks"] == "supported":
                require(caps["platform"]["sandbox"] == "docker", "runner is not sandboxed")
                break
            time.sleep(min(0.1, remaining(deadline)))
        call(alice, "PUT", f"{space}/shell-policy", body={"shell_mode": "allow", "approver": "owner"})

        test_task_id = []

        def check_no_network(result):
            require_networkless_shell(result)
            return model.call("workspace_task_start", command=fetch, label="Docker HTTP probe")

        def started(result):
            test_task_id.append(start_id(result))
            return text_reply("Docker probes dispatched")

        model.steps.extend([
            model.first("Docker network probe", lambda: model.call("workspace_shell",
                command=f"if {fetch}; then echo unexpected-shell-network; "
                        "else echo shell-network-denied; fi"), docker=True),
            model.result(check_no_network),
            model.result(started, "Docker HTTP probe"),
            # A quick HTTP result may be returned by start itself, delivered
            # live, or wake a finished run. The API verifies the actual output.
            model.notice(test_task_id, lambda: text_reply("Docker task ended"), wake=True),
        ])
        call(alice, "POST", f"{room}/messages", body={"text": "@agent Docker network probe",
                                                   "invoke_agent": True})
        while True:
            check_processes(children, model)
            page = call(alice, "GET", f"{space}/tasks", read_json=True)
            task = next((t for t in page["tasks"] if t["id"] in test_task_id
                         and t["state"] == "exited"), None)
            if task and any(e["kind"] == "agent" and e["text"] == "Docker probes dispatched"
                            for e in read_events(call, alice, room)):
                require(task["exit_code"] == 0 and "metro-task-http-ok" in (task["tail"] or ""),
                        "background task couldn't reach the local HTTP fixture")
                break
            time.sleep(min(0.1, remaining(deadline)))
    print("PASS: Docker background task reached a private HTTP fixture; foreground shell could not.")


def run_standalone_paging(server, runner, timeout):
    """Real negotiated wire, observed without changing either peer's payload."""
    wide = os.environ["METRO_TEST_STANDALONE_PAGING"] == "wide"
    # 68 simultaneous nonempty tails of quote bytes exceed the 512 KiB
    # encoded page budget, without spawning hundreds of tasks in normal CI.
    count = 68 if wide else 3
    deadline = time.monotonic() + timeout
    alice, bob = (secrets.token_hex(24) for _ in range(2))
    with temp_state() as directory, ExitStack() as stack:
        state = Path(directory)
        control = state / "fixture-processes"
        control.mkdir(mode=0o700)
        stack.callback(fixture_cleanup, control)
        workspace = state / "workspace"
        workspace.mkdir()
        model = TaskModel()
        env = clean_env(directory)
        port, children = start_server(stack, server, state, env, {"alice": alice, "bob": bob},
                                      model, deadline)
        call = partial(request, port, deadline)
        wait = partial(wait_for, children, model, deadline)
        wire = runner_wire(stack, port)
        name = "Standalone paging gate"
        sid = create_space(call, alice, name)
        space = f"{SPACES}/{sid}"
        room = f"{space}/rooms/lobby"
        call(alice, "POST", f"{space}/members", body={"user_id": "bob"})
        if wide:
            call(alice, "PUT", "/v1/compaction", body={"auto": False})
        token = issue_token(call, alice, f"{space}/runner-token", "issue paged runner token")
        children.append(start_child(stack, "paged standalone runner", runner, state, env | {
            "METRO_RUNNER_TOKEN": token,
            "METRO_SERVER_URL": f"http://{HOST}:{wire.server_port}",
            "METRO_WORKSPACE": str(workspace),
            "METRO_RUNNER_STATE_DIR": str(state / "runner-state"),
        }))
        call(alice, "PUT", f"{space}/shell-policy", body={"shell_mode": "allow", "approver": "owner"})

        def opened():
            with wire.lock:
                require(not wire.error, wire.error)
                return next(iter(wire.heads)) if wire.offers and len(wire.heads) == 1 else None

        epoch = wait(opened, "the standalone paging offer and accepted head")
        with closing(sqlite3.connect(f"{(state / 'metro.sqlite').as_uri()}?mode=ro", uri=True)) as db:
            require(db.execute(
                "SELECT epoch FROM runner_task_paging WHERE runner_key=? AND instance IS NOT NULL",
                (f"space:{sid}",)).fetchone() == (epoch,), "observed head was not stored by the server")

        def ask(tag):
            call(alice, "POST", f"{room}/messages", body={"text": f"@agent {tag}",
                                                       "invoke_agent": True})

        def reply(tag, after=0):
            return wait(lambda: next((e for e in read_events(call, alice, room, after)
                                     if e["kind"] == "agent" and e["text"] == tag), None), tag)

        def rows():
            return call(bob, "GET", f"{space}/tasks?limit=200&state=running&room_id=lobby", read_json=True)

        tasks = set()
        after = 0
        for i in range(count):
            tag = f"paged-{i}"
            command = fixture_command(control, tag, "ready" if i == 0 else None,
                                      tree=i == 0, lifetime=360 if wide else FIXTURE_LIFETIME)
            if i:
                # Printable quotes double in JSON; don't put 4 KiB in the
                # command or transcript. Keep all output local to the test.
                command = """head -c 4094 /dev/zero | tr '\\000' '"'; printf '\\n'; """ + command

            def started(result, tag=tag, first=i == 0):
                tid = start_id(result, "ready" if first else None)
                require(tid not in tasks, "duplicate paged Start task id")
                tasks.add(tid)
                return text_reply(f"accepted {tag}")

            model.steps.extend([
                model.first(tag, lambda tag=tag, command=command: model.call(
                    "workspace_task_start", label=tag, command=command)),
                model.result(started, "Started background task"),
            ])
            ask(tag)
            after = reply(f"accepted {tag}", after)["id"]
            if wide:
                wait(lambda: all(r["status"] != "running" for r in call(
                    alice, "GET", f"/v1/runs?space_id={sid}", read_json=True)["runs"]),
                     "the previous scripted run to end before sending the next prompt")
            if i == 0:
                target, = tasks
        page = rows()
        require(page["counts"] == {"running": count, "running_here": count}
                and {t["id"] for t in page["tasks"] if t["state"] == "running"} == tasks,
                "the authenticated list or counts omitted a task accepted by Start")

        def full_snapshot():
            with wire.lock:
                require(not wire.error, wire.error)
                for (ep, snapshot, number), (last, _) in wire.pages.items():
                    if ep != epoch or not last or (wide and not number):
                        continue
                    parts = [wire.pages.get((epoch, snapshot, n)) for n in range(number + 1)]
                    if all(parts) and set.union(*(part[1] for part in parts)) == tasks:
                        return number + 1
                return None

        pages = wait(full_snapshot, "an acknowledged snapshot containing every live task")
        model.steps.extend([
            model.first("read paged fixture", lambda: model.call("workspace_task_output",
                        task_id=target, offset=0, max_bytes=64)),
            model.result(lambda _: text_reply("paged read completed"), "ready"),
        ])
        ask("read paged fixture")
        after = reply("paged read completed", after)["id"]
        with wire.lock:
            require(any(tid == target for _, tid in wire.read_orders & wire.read_answers),
                    "read result did not traverse the negotiated wire")

        ids = wait(lambda: fixture_identities(control, "paged-0"), "the paged task process group")
        require(len(ids) == 2 and all(proc_identity(pid) == identity for pid, identity in ids),
                "paged Stop target was not alive")
        expiry = float((control / "paged-0.expires").read_text(encoding="ascii"))
        cutoff = min(deadline, time.monotonic() + 15, expiry - 1)
        require(cutoff > time.monotonic(), "paged Stop fixture is too old")
        model.steps.append(model.notice([target], lambda: text_reply("paged Stop woke the starter"),
                                        wake=True, tail="ready"))
        call(bob, "POST", f"{space}/tasks/{target}/stop", body={}, expect=(202,))

        def stopped():
            require(time.monotonic() < cutoff and not (control / "paged-0.watchdog").exists(),
                    "paged Stop did not terminate its process group before the watchdog")
            return all(proc_identity(pid) != identity for pid, identity in ids)

        wait_for(children, model, cutoff, stopped, "the paged Stop process group to die")
        reply("paged Stop woke the starter", after)
        ended, = [t for t in call(bob, "GET", f"{space}/tasks?state=ended",
                                  read_json=True)["tasks"] if t["id"] == target]
        require(ended["state"] == "stopped" and ended["stopped_by"]["id"] == "bob",
                "paged Stop did not preserve member attribution")
        with wire.lock:
            require(not wire.error and target in wire.stops, "no Stop order observed on the negotiated wire")
        call(alice, "DELETE", space, body={"confirm_name": name})
    print(f"PASS: negotiated standalone head, {pages} accepted page(s) with {count} live tasks, "
          "correlated read order/answer and member Stop. Terminal receipt replay not tested.")


def assert_one_terminal_wake(call, user, room, tid, reply):
    events = read_events(call, user, room)
    ends = [json.loads(e["text"]) for e in events if e["kind"] == "task_ended"
            and json.loads(e["text"])["task_id"] == tid]
    wakes = [e for e in events if tid in (e.get("activity") or {}).get("woken_by", [])]
    replies = [e for e in events if e["kind"] == "agent" and e["text"] == reply]
    require(len(ends) == len(wakes) == len(replies) == 1
            and wakes[0]["activity"]["id"] == replies[0]["activity"]["id"],
            "terminal task did not produce exactly one end, wake and reply")
    return ends[0]


def run_terminal_receipt_case(server, runner, deadline, *, lose_ack):
    users = {"alice": secrets.token_hex(24)}
    alice = users["alice"]
    with temp_state() as directory, ExitStack() as stack:
        state = Path(directory)
        control = state / "fixture-processes"
        control.mkdir(mode=0o700)
        stack.callback(fixture_cleanup, control)
        workspace = state / "workspace"
        workspace.mkdir()
        model = TaskModel()
        env = clean_env(directory)
        port, children = start_server(stack, server, state, env, users, model, deadline)
        call = partial(request, port, deadline)
        wait = partial(wait_for, children, model, deadline)
        wire = runner_wire(stack, port)
        wire.hold_after_first_terminal = True
        wire.drop_first_terminal = lose_ack
        sid = create_space(call, alice, "Terminal receipt")
        space = f"{SPACES}/{sid}"
        room = f"{space}/rooms/lobby"
        token = issue_token(call, alice, f"{space}/runner-token", "issue receipt runner token")
        children.append(start_child(stack, "receipt runner", runner, state, env | {
            "METRO_RUNNER_TOKEN": token,
            "METRO_SERVER_URL": f"http://{HOST}:{wire.server_port}",
            "METRO_WORKSPACE": str(workspace),
            "METRO_RUNNER_STATE_DIR": str(state / "runner-state"),
        }))
        call(alice, "PUT", f"{space}/shell-policy", body={"shell_mode": "allow", "approver": "owner"})

        def wire_probe(observe, what):
            def probe():
                with wire.lock:
                    require(not wire.error, wire.error)
                    return observe()
            return wait(probe, what)

        wire_probe(lambda: wire.heads, "a negotiated standalone head")
        ids = []

        def started(result):
            ids.append(start_id(result, "ready"))
            return text_reply("receipt task started")

        model.steps.extend([
            model.first("receipt start", lambda: model.call("workspace_task_start",
                command=fixture_command(control, "receipt", "ready", gated=True, exit_code=7,
                                        final_line="terminal-final"), label="receipt fixture")),
            model.result(started, "Started background task"),
        ])
        call(alice, "POST", f"{room}/messages", body={"text": "@agent receipt start", "invoke_agent": True})

        def wait_reply(text):
            return wait(lambda: any(e["kind"] == "agent" and e["text"] == text
                                     for e in read_events(call, alice, room)), text)

        wait_reply("receipt task started")
        tid, = ids
        wire_probe(lambda: any(tid in running for _, running in wire.pages.values()),
                   "the task's acknowledged running page")
        running, = call(alice, "GET", f"{space}/tasks?state=running", read_json=True)["tasks"]
        require(running["id"] == tid and "terminal-final" not in (running["tail"] or ""),
                "receipt fixture's terminal marker appeared while the task was running")
        reply = "terminal receipt wake"
        model.steps.append(model.notice(ids, lambda: text_reply(reply), wake=True, tail="terminal-final"))
        (control / "release-receipt").touch()

        receipt = wire_probe(lambda: wire.terminal_acks[0] if wire.terminal_acks else None,
                             "a committed terminal page acknowledgement")
        epoch, snapshot, page, digest, terminal_ids = receipt
        uri = f"{(state / 'metro.sqlite').as_uri()}?mode=ro"

        def verify_durable_receipt():
            with closing(sqlite3.connect(uri, uri=True)) as db:
                head = db.execute(
                    "SELECT epoch, receipt_snapshot, receipt_page, receipt_digest, receipt_terminal_ids "
                    "FROM runner_task_paging WHERE runner_key=?", (f"space:{sid}",)).fetchone()
                require(head and head[:4] == (epoch, snapshot, page, digest)
                        and json.loads(head[4] or "[]") == [tid] and terminal_ids == (tid,),
                        "terminal receipt was not durably tied to the exact acknowledged page")
                require(db.execute(
                    "SELECT final_tail, final_tail_confirmed, exit_code FROM runner_tasks WHERE id=?",
                    (tid,)).fetchone() == ("ready\nterminal-final\n", 1, 7),
                    "durable terminal receipt did not confirm the final task tail")

        verify_durable_receipt()
        # Let the original wake complete before replay so the two runs
        # cannot merely coalesce in an in-memory wake batch.
        wait_reply(reply)
        assert_one_terminal_wake(call, alice, room, tid, reply)
        if lose_ack:
            # The runner stays alive with its pending page. The relay
            # discarded its ACK and returns 503 until the restarted server
            # is ready, so no intervening retry can accidentally succeed.
            old, _ = children[0]
            old.kill()
            old.wait(timeout=min(5, remaining(deadline)))
            children[0] = launch_server(stack, server, state, env, users, model, port)
            wait_for_server(port, children, model, deadline)
            verify_durable_receipt()
        with wire.lock:
            wire.paused = False
        if lose_ack:
            replay = wire_probe(lambda: wire.terminal_acks[1] if len(wire.terminal_acks) > 1 else None,
                                "exact terminal page replay after server restart")
            require(replay == receipt, "replayed page or durable terminal acknowledgement changed")
        wire_probe(lambda: any(key[0] == epoch and key[1] > snapshot for key in wire.pages),
                   "the runner to consume the receipt and advance to another snapshot")
        end = assert_one_terminal_wake(call, alice, room, tid, reply)
        require(end["state"] == "exited" and end["exit_code"] == 7,
                "terminal event did not preserve the fixture's exit status")
        with closing(sqlite3.connect(uri, uri=True)) as db:
            require(not db.execute("SELECT 1 FROM pending_wakes WHERE task_id=?", (tid,)).fetchone(),
                    "a duplicate wake was still queued after terminal acknowledgement")
        check_processes(children, model)


def run_standalone_receipts(server, runner, timeout):
    deadline = time.monotonic() + timeout
    run_terminal_receipt_case(server, runner, deadline, lose_ack=False)
    print("PASS: standalone paged terminal receipt durably confirmed the final tail and one wake.")
    run_terminal_receipt_case(server, runner, deadline, lose_ack=True)
    print("PASS: lost terminal ACK replayed byte-identical page after real server restart; "
          "one end and wake, no duplicate pending wake.")


def run_builtin_paging(server, timeout):
    """Opt-in Linux gate: real desktop launcher/bridge, with a UI stand-in."""
    require(sys.platform == "linux", "the built-in paging gate uses the Linux launcher layout")
    binary = Path(os.environ["METRO_TEST_BUILTIN_DESKTOP_BIN"]).resolve()
    require(binary.is_file() and os.access(binary, os.X_OK), "missing metro-desktop launcher")
    alice = secrets.token_hex(24)
    deadline = time.monotonic() + timeout
    with temp_state() as directory, ExitStack() as stack:
        state = Path(directory)
        control = state / "fixture-processes"
        control.mkdir(mode=0o700)
        stack.callback(fixture_cleanup, control)
        model = TaskModel()
        env = clean_env(directory)
        port, children = start_server(stack, server, state, env, {"alice": alice}, model, deadline)
        call = partial(request, port, deadline)
        wait = partial(wait_for, children, model, deadline)
        sid = create_space(call, alice, "Built-in paging gate")
        space = f"{SPACES}/{sid}"
        room = f"{space}/rooms/lobby"

        # The launcher and the built-in runner are not simulated. The UI
        # child only deposits its bridge coordinates in a mode-600 file and
        # stays alive; all binding and setup use the real authenticated API.
        app = state / "app"
        ui = app / "ui" / "Metro"
        ui.parent.mkdir(parents=True)
        launcher = app / "Metro"
        shutil.copy2(binary, launcher)
        ui.write_text(
            '#!/bin/sh\nset -eu\numask 077\n'
            'printf "%s\\n%s\\n" "$METRO_DESKTOP_BRIDGE_URL" "$METRO_DESKTOP_BRIDGE_TOKEN" '
            '> "$METRO_TEST_BRIDGE_FILE.tmp"\n'
            'mv "$METRO_TEST_BRIDGE_FILE.tmp" "$METRO_TEST_BRIDGE_FILE"\n'
            'exec sleep 120\n', encoding="utf-8")
        ui.chmod(0o700)
        bridge_file = state / "bridge"
        children.append(start_child(stack, "desktop launcher", launcher, state, env | {
            "METRO_DESKTOP_HOME": str(state / "desktop"),
            "METRO_TEST_BRIDGE_FILE": str(bridge_file),
        }))
        wait(bridge_file.is_file, "launcher bridge")
        require(bridge_file.stat().st_mode & 0o077 == 0, "bridge file isn't private")
        url, token = bridge_file.read_text().splitlines()
        bridge_file.unlink()
        address = urlsplit(url)
        require(address.scheme == "http" and address.hostname == HOST and address.port,
                "launcher bridge is not on loopback")
        bridge = partial(request, address.port, deadline, token)
        bridge("POST", "/v1/session", body={"server_url": f"http://{HOST}:{port}",
                                          "session_token": alice})
        bridge("POST", "/v1/local-tools/runner/setup", body={})
        inventory = call(alice, "GET", "/v1/runners", read_json=True)["runners"]
        require(len(inventory) == 1 and inventory[0]["built_in"],
                "launcher did not register its built-in runner")
        rid = inventory[0]["id"]
        call(alice, "POST", f"{space}/runner/attach-if-empty", body={"runner_id": rid})
        policy = call(alice, "GET", f"{space}/runner", read_json=True)["shell"]
        call(alice, "PUT", f"{space}/shell-mode", body={
            "mode": "allow", "room_id": "lobby", "policy_revision": policy["policy_revision"],
        })

        def supported():
            host = call(alice, "GET", f"{space}/capabilities", read_json=True)["runner"]
            return host and host["online"] and host["tasks"] == "supported"

        wait(supported, "built-in runner task capability")
        tasks = []

        def read_output(result):
            tid = start_id(result, "ready")
            tasks.append(tid)
            return model.call("workspace_task_output", task_id=tid, offset=0)

        model.steps.extend([
            model.first("built-in paging probe", lambda: model.call("workspace_task_start",
                command=fixture_command(control, "built-in", "ready"),
                label="Built-in task fixture")),
            model.result(read_output, "Started background task"),
            model.result(lambda _: text_reply("built-in read succeeded"), "ready"),
        ])
        call(alice, "POST", f"{room}/messages", body={"text": "@agent built-in paging probe",
                                                   "invoke_agent": True})
        wait(lambda: any(e["kind"] == "agent" and e["text"] == "built-in read succeeded"
                         for e in read_events(call, alice, room)), "built-in workspace_task_output")
        tid, = tasks
        # Observe negotiation without inserting fixture rows or changing
        # server state. Merely executing on a built-in runner could fall
        # back to the legacy report and would not prove this contract.
        def received_page():
            with closing(sqlite3.connect(f"{(state / 'metro.sqlite').as_uri()}?mode=ro", uri=True)) as db:
                return db.execute(
                    "SELECT 1 FROM runner_tasks t JOIN runner_task_paging p "
                    "ON t.runner_key = p.runner_key AND t.paging_seen_epoch = p.epoch "
                    "WHERE t.id = ? AND p.runner_key = ? AND p.receipt_snapshot IS NOT NULL",
                    (tid, f"runner:{rid}")).fetchone()

        wait(received_page, "accepted paged report containing the built-in task")
        model.steps.append(model.notice([tid], lambda: text_reply("built-in Stop received"),
                                        wake=True, tail="ready"))
        call(alice, "POST", f"{space}/tasks/{tid}/stop", body={}, expect=(202,))
        wait(lambda: any(e["kind"] == "agent" and e["text"] == "built-in Stop received"
                         for e in read_events(call, alice, room)), "built-in Stop wake")
        task, = call(alice, "GET", f"{space}/tasks", read_json=True)["tasks"]
        require(task["id"] == tid and task["state"] == "stopped"
                and task["stopped_by"]["id"] == "alice", "built-in task didn't stop as requested")
        wait(lambda: all(r["status"] != "running" for r in call(
            alice, "GET", f"/v1/runs?space_id={sid}", read_json=True)["runs"]),
             "the first built-in wake run to finish")
        terminal_task = []

        def started_terminal(result):
            terminal_task.append(start_id(result, "ready"))
            return text_reply("built-in receipt fixture started")

        model.steps.extend([
            model.first("built-in terminal probe", lambda: model.call("workspace_task_start",
                command=fixture_command(control, "built-in-terminal", "ready", gated=True,
                                        exit_code=7, final_line="builtin-terminal-final"),
                label="Built-in terminal fixture")),
            model.result(started_terminal, "Started background task"),
        ])
        call(alice, "POST", f"{room}/messages", body={"text": "@agent built-in terminal probe",
                                                   "invoke_agent": True})
        wait(lambda: any(e["kind"] == "agent" and e["text"] == "built-in receipt fixture started"
                         for e in read_events(call, alice, room)), "built-in terminal fixture Start")
        tid, = terminal_task  # received_page checks this task's registration, not the old Stop.
        wait(received_page, "accepted running page for the built-in terminal fixture")
        live, = call(alice, "GET", f"{space}/tasks?state=running", read_json=True)["tasks"]
        require(live["id"] == tid and "builtin-terminal-final" not in (live["tail"] or ""),
                "built-in terminal fixture was not running without its final output")
        reply = "built-in terminal receipt wake"
        model.steps.append(model.notice([tid], lambda: text_reply(reply),
                                        wake=True, tail="builtin-terminal-final"))
        (control / "release-built-in-terminal").touch()

        # Observe the latest persisted receipt before the next page may
        # replace it. The launcher talks straight to the real server; this
        # probe neither intercepts its ACK nor faults/reboots the launcher.
        def builtin_receipt():
            with closing(sqlite3.connect(f"{(state / 'metro.sqlite').as_uri()}?mode=ro", uri=True)) as db:
                row = db.execute(
                    "SELECT p.receipt_snapshot, p.receipt_page, length(p.receipt_digest), "
                    "p.receipt_terminal_ids, t.final_tail, t.final_tail_confirmed, t.exit_code "
                    "FROM runner_tasks t JOIN runner_task_paging p ON t.runner_key=p.runner_key "
                    "WHERE t.id=? AND p.runner_key=?", (tid, f"runner:{rid}")).fetchone()
                if not row or tid not in json.loads(row[3] or "[]"):
                    return None
                require(row[0] and row[1] is not None and row[2] == 32 and
                        row[4:] == ("ready\nbuiltin-terminal-final\n", 1, 7),
                        "built-in terminal receipt did not durably confirm the final task tail")
                return row[0]

        wait(builtin_receipt, "a durable terminal receipt for the built-in runner")
        wait(lambda: any(e["kind"] == "agent" and e["text"] == reply
                         for e in read_events(call, alice, room)), reply)
        end = assert_one_terminal_wake(call, alice, room, tid, reply)
        require(end["state"] == "exited" and end["exit_code"] == 7,
                "built-in receipt fixture exited with the wrong status")
        check_processes(children, model)
    print("PASS: real Linux desktop launcher and built-in runner negotiated paging, "
          "read output and handled Stop; durable terminal receipt confirmed the final tail "
          "and exactly one wake. Built-in lost ACK/reboot not tested.")


if __name__ == "__main__":
    if sys.argv[1:2] == ["--fixture-process"]:
        raise SystemExit(fixture_process(*sys.argv[2:]))
    if sys.argv[1:2] == ["--fixture-cleanup"]:
        fixture_cleanup(sys.argv[2])
        raise SystemExit(0)
    signal.signal(signal.SIGTERM, terminate)
    if "METRO_TEST_BUILTIN_DESKTOP_BIN" in os.environ:
        raise SystemExit(main(run_builtin_paging, binaries=("metro-server",), description=__doc__))
    if "METRO_TEST_TASK_DOCKER_IMAGE" in os.environ:
        gate = run_docker_network
    elif "METRO_TEST_STANDALONE_RECEIPTS" in os.environ:
        gate = run_standalone_receipts
    elif "METRO_TEST_STANDALONE_PAGING" in os.environ:
        gate = run_standalone_paging
    else:
        gate = run_tasks
    raise SystemExit(main(gate, description=__doc__))
