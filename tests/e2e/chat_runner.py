#!/usr/bin/env python3
"""Personal Chat's default and chosen folder, Files, commands and background tasks.

Runs the real server and personal standalone runner against a loopback
scripted model. Release files hold tasks open until their start turn replies.
"""

from contextlib import ExitStack
from functools import partial
import hashlib
import json
from pathlib import Path
import secrets
import signal
import time
from urllib.parse import urlencode

from smoke import (
    HOST, SPACES, check_processes, clean_env, create_space, main, proc_identity,
    request, require, start_child, start_server, temp_state, terminate, text_reply,
)
from tasks import (
    TASK_TOOLS, TaskModel, fixture_cleanup, fixture_command, fixture_identities,
    start_id, text, wait_for,
)


CHAT = "/v1/chat"
ASSIGNMENT = f"{CHAT}/runner"
FILES = f"{CHAT}/files"
CONTENT = f"{FILES}/content"


class ChatModel(TaskModel):
    def command(self, prompt, tool, arguments, *, offered):
        def respond(req):
            user = next(m for m in reversed(req["messages"]) if m["role"] == "user")
            actual = text(user)
            require(prompt in actual, f"model did not receive {prompt!r}")
            names = {t["function"]["name"] for t in req.get("tools", [])}
            if not offered:
                require(not any(n.startswith(("workspace_", "skill_")) for n in names),
                        "Chat without a folder was offered runner tools")
                return text_reply(f"no runner tools: {prompt}")
            require({"workspace_list", "workspace_read", "workspace_write", "workspace_shell"}
                    | TASK_TOOLS <= names, "Chat with a folder is missing workspace tools")
            _, instruction = actual.rsplit("do:", 1)
            name, _, payload = instruction.partition(":")
            args, _ = json.JSONDecoder().raw_decode(payload)
            require(name == tool and args == arguments, "unexpected scripted tool instruction")
            return self.call(name, **args)
        return respond


def run_chat_runner(server, runner, timeout):
    alice, bob, admin = (secrets.token_hex(24) for _ in range(3))
    with temp_state() as directory, ExitStack() as stack:
        state = Path(directory).resolve()
        home, base = state / "home", state / "runner-base"
        project, space_folder = home / "project", home / "space-project"
        control = project / "task-fixtures"
        control.mkdir(parents=True)
        (space_folder / "inner").mkdir(parents=True)
        base.mkdir()
        marker = project / "marker.txt"
        original = "in Alice's project\n"
        marker.write_text(original, encoding="utf-8")
        (project / "project-only.txt").write_text("only in the chosen folder\n", encoding="utf-8")
        # If a failure interrupts the test, even orphan tasks see cleanup.
        stack.callback(fixture_cleanup, control)
        model = ChatModel()
        env = clean_env(directory) | {"HOME": str(home), "METRO_ORG_ADMINS": '["admin"]'}
        deadline = time.monotonic() + timeout
        port, children = start_server(stack, server, state, env,
                                      {"alice": alice, "bob": bob, "admin": admin}, model, deadline)
        call = partial(request, port, deadline)
        wait = partial(wait_for, children, model, deadline)
        # Verify that the third user actually has admin authority.
        call(admin, "GET", "/v1/admin/settings")
        made = call(alice, "POST", "/v1/runners", body={"name": "Alice's laptop",
                    "visibility": "personal"}, expect=(201,), read_json=True)
        rid = made["runner"]["id"]
        space = f"{SPACES}/{create_space(call, alice, 'Overlap fixture')}/runner"
        call(alice, "POST", f"{space}/attach-if-empty", body={"runner_id": rid})
        call(alice, "POST", f"{ASSIGNMENT}/attach",
             body={"runner_id": rid, "assignment_revision": None})
        children.append(start_child(stack, "personal runner", runner, state, env | {
            "METRO_RUNNER_TOKEN": made["token"],
            "METRO_SERVER_URL": f"http://{HOST}:{port}",
            "METRO_WORKSPACE": str(base),
            "METRO_RUNNER_STATE_DIR": str(state / "runner-state"),
        }))

        def snapshot(path=ASSIGNMENT):
            return call(alice, "GET", path, read_json=True)

        def choose(path, folder, status=200):
            return call(alice, "POST", f"{path}/folder", body={
                "folder": str(folder), "assignment_revision": snapshot(path)["assignment_revision"],
            }, expect=(status,), read_json=True, label=f"choose {folder.name} for {path}")

        def chat_path(endpoint, thread=None, **params):
            if thread:
                params["thread"] = thread
            return f"{CHAT}/{endpoint}" + (f"?{urlencode(params)}" if params else "")

        def events(after=0, *, thread=None, who=alice):
            return call(who, "GET", chat_path("events", thread, after=after),
                        read_json=True)["events"]

        def mark(thread=None):
            return max((e["id"] for e in events(thread=thread)), default=0)

        def since(after, predicate, what, thread=None):
            def probe():
                recent = events(after, thread=thread)
                hit = next((e for e in recent if predicate(e)), None)
                if not hit:
                    failed = next((e for e in recent if e["kind"] == "error"), None)
                    require(not failed, f"waiting for {what}: {failed['text'] if failed else ''}")
                return hit
            return wait_for(children, model, min(deadline, time.monotonic() + 25), probe, what)

        def ask(prompt, tool, arguments, *, thread=None, offered=True, result=None):
            after = mark(thread)
            model.steps.append(model.command(prompt, tool, arguments, offered=offered))
            if result:
                model.steps.append(result)
            msg = call(alice, "POST", chat_path("messages", thread), read_json=True, body={
                "text": f"{prompt}\ndo:{tool}:{json.dumps(arguments)}",
            })
            return after, msg["turn_id"]

        def reply(after, expected, thread=None):
            return since(after, lambda e: e["kind"] == "agent" and expected in e["text"],
                         f"agent reply containing {expected!r}", thread)

        def approval(after, command, *, thread=None, background=False):
            event = since(after, lambda e: e["kind"] == "shell_approval",
                          f"approval for {command!r}", thread)
            data = json.loads(event["text"])
            require(data["command"] == command and data.get("background", False) == background,
                    "approval event did not describe the requested command")
            return f"{CHAT}/shell-approvals/{data['approval_id']}"

        def unavailable(prompt, code):
            after, _ = ask(prompt, "workspace_shell", {"command": "touch refused-probe"},
                           offered=False)
            reply(after, f"no runner tools: {prompt}")
            require(not any(e["kind"] in {"shell_approval", "tool_call"} for e in events(after)),
                    "Chat tried a runner tool without a chosen folder")
            refused = call(alice, "GET", FILES, expect=(409,), read_json=True)
            require(refused["code"] == code, f"expected {code}, got {refused}")
            require(not list(base.rglob("refused-probe")) and not (project / "refused-probe").exists(),
                    "refusal wrote into a runner folder")

        wait(lambda: snapshot()["folder_support"] == "supported", "runner folder support")
        choose(space, space_folder)
        before = snapshot()
        require(before["folder"] == {"custom": False}, "Chat picked a folder by default")
        for folder, code in ((space_folder / "inner", "folder_overlaps"), (home, "folder_is_home")):
            refused = choose(ASSIGNMENT, folder, 422)
            require(refused["code"] == code, f"expected {code}, got {refused}")
            now = snapshot()
            require((now["folder"], now["assignment_revision"])
                    == (before["folder"], before["assignment_revision"]),
                    "refusal changed the Chat folder or assignment")
        # Nothing chosen: the Chat works at once in its own default folder
        # (spaces/<its scope id>/ under the runner's base), a refused choice
        # changed nothing about that, and the Space's chosen folder left no
        # default of its own behind.
        def default_dirs():
            return sorted(p for p in (base / "spaces").glob("*")) if (base / "spaces").exists() else []

        probe = "touch default-marker.txt && ls"
        after, _ = ask("work in my default folder", "workspace_shell", {"command": probe},
                       result=model.result(lambda output: text_reply(f"tool said: {output}"),
                                           "exit: 0", "default-marker.txt"))
        call(alice, "POST", approval(after, probe), body={"decision": "approve"})
        reply(after, "default-marker.txt")
        dirs = default_dirs()
        require(len(dirs) == 1 and dirs[0].name.startswith("c-")
                and (dirs[0] / "default-marker.txt").is_file(),
                "the Chat did not work in its own default folder")
        chat_default = dirs[0]
        require(not (project / "default-marker.txt").exists(), "default work landed in a chosen folder")

        def only_chat_default(what):
            require(default_dirs() == [chat_default]
                    and sorted(p.name for p in chat_default.iterdir()) == ["default-marker.txt"],
                    f"{what}: something ran in, or was created beside, the Chat's default folder")

        chosen = choose(ASSIGNMENT, project)
        require(chosen["folder"] == str(project)
                and snapshot()["folder"] == {"custom": True, "path": str(project)},
                "Chat did not keep the chosen folder")
        refused = choose(ASSIGNMENT, space_folder, 422)
        retained = snapshot()
        require(refused["code"] == "folder_overlaps"
                and retained["folder"] == {"custom": True, "path": str(project)}
                and retained["assignment_revision"] == chosen["assignment_revision"],
                "overlapping replacement lost the chosen folder or changed its revision")
        command = "ls"
        after, _ = ask("run `ls` in my project", "workspace_shell", {"command": command},
                       result=model.result(lambda output: text_reply(f"tool said: {output}"),
                                           "exit: 0", "project-only.txt"))
        decide = approval(after, command)
        for who in (bob, admin):
            call(who, "POST", decide, body={"decision": "approve"}, expect=(404,))
        require(not any(e["kind"] == "tool_result" for e in events(after)),
                "shell returned before Alice approved it")
        call(alice, "POST", decide, body={"decision": "approve"})
        listed = reply(after, "project-only.txt")
        require("default-marker.txt" not in listed["text"], "the chosen folder's listing showed the default's file")
        only_chat_default("approved Chat shell in the chosen folder")
        # Use Default goes back (same guard, same fence): the chosen folder's
        # files are gone from view, the default's are back, nothing moved.
        view = call(alice, "POST", f"{ASSIGNMENT}/folder/clear",
                    body={"assignment_revision": snapshot()["assignment_revision"]}, read_json=True)
        require(snapshot()["folder"] == {"custom": False}
                and view["assignment_revision"] == snapshot()["assignment_revision"],
                "Use Default didn't return the Chat to its default folder")
        names = {e["name"] for e in call(alice, "GET", FILES, read_json=True)["entries"]}
        require("default-marker.txt" in names and "project-only.txt" not in names,
                "Files didn't list the default folder after Use Default")
        require((project / "marker.txt").is_file(), "Use Default moved or removed files")
        choose(ASSIGNMENT, project)

        listing = call(alice, "GET", FILES, read_json=True)
        require("marker.txt" in {e["name"] for e in listing["entries"]}, "Files listed the wrong folder")
        opened = call(alice, "GET", f"{CONTENT}?path=marker.txt", read_json=True)
        require(opened["text"] == original and opened["editable"]
                and opened["sha256"] == hashlib.sha256(original.encode()).hexdigest(),
                "Files returned the wrong text or hash")
        save = {"path": "marker.txt", "content": "saved through Chat\n",
                "expected_sha256": opened["sha256"]}
        call(alice, "PUT", CONTENT, body=save)
        require(marker.read_text(encoding="utf-8") == save["content"],
                "checked save did not write the chosen folder")
        stale = call(alice, "PUT", CONTENT, body=save | {"content": "stale overwrite\n"},
                     expect=(409,), read_json=True)
        require(stale["code"] == "file_changed" and marker.read_text(encoding="utf-8") == save["content"],
                "stale save wasn't refused without writing")
        for method, path, body in (("GET", FILES, None), ("GET", f"{CONTENT}?path=marker.txt", None),
                                   ("PUT", CONTENT, save)):
            denied = call(bob, method, path, body=body, expect=(409,), read_json=True)
            require(denied["code"] == "runner_not_configured", "Bob could address Alice's Chat Files")

        def tasks(who=alice):
            return call(who, "GET", f"{CHAT}/tasks", read_json=True)["tasks"]

        def begin(label, *, thread=None, code=0):
            tail = f"{label}-tail"
            command = "test -f marker.txt && " + fixture_command(
                control, label, tail, gated=True, exit_code=code)
            result_ids = []

            def accepted(result):
                result_ids.append(start_id(result))
                return text_reply(f"accepted {label}")

            after, turn = ask(f"start {label}", "workspace_task_start",
                              {"label": label, "command": command}, thread=thread,
                              result=model.result(accepted, "Started background task"))
            decide = approval(after, command, thread=thread, background=True)
            require(not fixture_identities(control, label), f"{label} ran before approval")
            call(alice, "POST", decide, body={"decision": "approve"})
            reply(after, f"accepted {label}", thread)
            task = wait(lambda: next((t for t in tasks() if t["id"] == result_ids[0]
                                      and t["state"] == "running"), None), f"{label} running")
            require(task["room_id"] == (thread or "main") and task["thread"] == bool(thread)
                    and task["run_id"] == turn and task["started_by"]["id"] == "alice",
                    f"{label}: wrong starting turn or conversation")
            ids = wait(lambda: fixture_identities(control, label), f"{label} process id")
            require(all(proc_identity(pid) == identity for pid, identity in ids),
                    f"{label} was not live")
            return after, task, ids

        def end(after, task, *, thread=None):
            hit = since(after, lambda e: e["kind"] == "task_ended"
                        and json.loads(e["text"])["task_id"] == task["id"],
                        f"{task['label']} task_ended event", thread)
            return hit, json.loads(hit["text"])

        def expect_wake(task, *, tools_off=False):
            def respond(req):
                messages = req["messages"]
                system = "\n".join(text(m) for m in messages if m["role"] == "system")
                user = text(next(m for m in reversed(messages) if m["role"] == "user"))
                names = {t["function"]["name"] for t in req.get("tools", [])}
                require("started this turn because a background task ended" in system,
                        "task end did not start its own model turn")
                require("task_ended" in user and task["id"] in user,
                        "wake model input did not include its task end")
                if tools_off:
                    require(not any(n.startswith(("workspace_", "skill_")) for n in names),
                            "detached Chat offered runner tools to its wake")
                return text_reply(f"wake received for {task['label']}")
            model.steps.append(respond)

        def woke(hit, task, thread=None):
            response = reply(hit["id"], f"wake received for {task['label']}", thread)
            wake_id = (response.get("activity") or {}).get("id")
            started = [(e.get("activity") or {}) for e in events(hit["id"], thread=thread)
                       if (e.get("activity") or {}).get("phase") == "started"]
            require(wake_id and wake_id != task["run_id"] and any(a["id"] == wake_id for a in started),
                    "task end did not produce a distinct started turn in its conversation")

        def died(label, ids):
            wait_for(children, model, min(deadline, time.monotonic() + 15),
                     lambda: all(proc_identity(pid) != identity for pid, identity in ids),
                     f"{label} process to stop")
            require(not (control / f"{label}.watchdog").exists(), f"{label} hit its watchdog")

        def no_main_end(after):
            require(not any(e["kind"] == "task_ended" for e in events(after)),
                    "thread task end leaked into main Chat")

        after, failure, _ = begin("failure", code=3)
        require(not tasks(bob), "Bob saw Alice's task")
        expect_wake(failure)
        (control / "release-failure").touch()
        hit, payload = end(after, failure)
        require(payload["state"] == "exited" and payload["exit_code"] == 3
                and payload["wake"] == "run" and "failure-tail" in (payload["tail"] or ""),
                "main Chat task end lost its status, output or wake")
        woke(hit, failure)
        require(not events(who=bob), "Alice's task activity leaked into Bob's Chat")

        thread = call(alice, "POST", f"{CHAT}/threads", body={"title": "Task thread"},
                      expect=(201,), read_json=True)["id"]
        main_before = mark()
        after, stoppable, ids = begin("thread-stop", thread=thread)
        stop = f"{CHAT}/tasks/{stoppable['id']}/stop"
        call(bob, "POST", stop, body={}, expect=(404,))
        require(all(proc_identity(pid) == identity for pid, identity in ids),
                "Bob's rejected Stop killed Alice's task")
        expect_wake(stoppable)
        call(alice, "POST", stop, body={}, expect=(202,))
        hit, payload = end(after, stoppable, thread=thread)
        require(payload["state"] == "stopped" and payload["stop_reason"] == "person"
                and payload["stopped_by"]["id"] == "alice", "Stop was not attributed to Alice")
        woke(hit, stoppable, thread)
        died("thread-stop", ids)
        no_main_end(main_before)

        _, removed, ids = begin("thread-delete", thread=thread)
        call(alice, "DELETE", f"{CHAT}/threads/{thread}")
        died("thread-delete", ids)
        call(alice, "GET", chat_path("events", thread), expect=(404,))
        require(all(t["id"] != removed["id"] for t in tasks()), "deletion kept the thread task")
        no_main_end(main_before)

        after, detached, ids = begin("detach")
        expect_wake(detached, tools_off=True)
        view = call(alice, "POST", f"{ASSIGNMENT}/detach",
                    body={"assignment_revision": snapshot()["assignment_revision"]}, read_json=True)
        require(view["runner"] is None and view["folder"] == {"custom": False},
                "detaching did not clear the Chat assignment and folder")
        hit, payload = end(after, detached)
        require(payload["state"] == "stopped" and payload["stop_reason"] == "runner_changed",
                "detach did not end the live task as runner_changed")
        woke(hit, detached)
        died("detach", ids)
        unavailable("after detach", "runner_not_configured")
        ended_ids = [json.loads(e["text"])["task_id"] for e in events() if e["kind"] == "task_ended"]
        require(ended_ids == [failure["id"], detached["id"]],
                "main Chat has missing, duplicate or misrouted task ends")
        only_chat_default("tasks and detach")
        require(not model.steps, "scripted model did not finish all expected calls")
        check_processes(children, model)
    print("PASS: Chat worked at once in its own default folder, then in its chosen folder and back "
          "with Use Default, for approved shell, checked Files and tasks; "
          "folder refusals and owner-only access held; task wakes stayed in their Chat or thread; "
          "Stop, thread deletion and detach stopped live tasks without fallback.")


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, terminate)
    raise SystemExit(main(run_chat_runner, description=__doc__, default_timeout=90))
