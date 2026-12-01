#!/usr/bin/env python3
"""workspace.write and workspace.shell end to end: a scripted model, the real
server and the real runner. The shell command waits for the Space owner's
approval, runs in the runner's workspace, and a stopped run kills its command."""

from contextlib import ExitStack, closing
from functools import partial
import json
from pathlib import Path
import secrets
import signal
import sqlite3
import time
from urllib.parse import quote

from smoke import (
    HOST, SPACES, OpenAIModel, check_processes, clean_env, content_parts, create_space,
    issue_token, main, proc_identity, read_events, remaining, request, require, start_child, start_server,
    temp_state, terminate, text_reply, tool_reply,
)


class ShellModel(OpenAIModel):
    """Each person's message names the one tool call to make; the next turn
    quotes its result."""

    def respond(self, request):
        messages = request["messages"]
        last = messages[-1]
        if last["role"] == "tool":
            text = " ".join(content_parts(last.get("content")))
            return text_reply(f"tool said: {text}")
        names = {t["function"]["name"] for t in request.get("tools", [])}
        for name in ("workspace_write", "workspace_shell"):
            require(name in names, f"{name} was not offered to the upgraded agent")
        prompt = " ".join(content_parts(last.get("content")))
        if "write the note" in prompt:
            call = {"name": "workspace_write",
                    "arguments": json.dumps({"path": "notes/hello.txt", "content": "hello from metro\n"})}
        elif "sleep" in prompt:
            call = {"name": "workspace_shell",
                    "arguments": json.dumps({"command": 'echo "$$" > started; sleep 30; touch finished'})}
        elif "composer fixture" in prompt:
            call = {"name": "workspace_shell",
                    "arguments": json.dumps({"command": "touch composer-ran"})}
        else:
            call = {"name": "workspace_shell",
                    "arguments": json.dumps({"command": "cat notes/hello.txt; echo \"$TERM\"; pwd"})}
        return tool_reply(f"call_{self.stage}", call)


def wait_events(call, user, room, pred, children, model, deadline, after=0):
    while True:
        check_processes(children, model)
        events = read_events(call, user, room, after)
        hit = [e for e in events if pred(e)]
        if hit:
            return hit[-1], events
        time.sleep(min(0.05, remaining(deadline)))


def approval_of(event):
    return json.loads(event["text"])


def run_shell(server, runner, timeout):
    alice, bob = (secrets.token_hex(24) for _ in range(2))
    with temp_state() as directory, ExitStack() as stack:
        state = Path(directory)
        workspace = state / "workspace"
        workspace.mkdir()
        fixture = (Path(__file__).resolve().parents[2] / "crates" / "server" / "tests"
                   / "fixtures" / "agent_tools_v062.sql")
        with closing(sqlite3.connect(state / "metro.sqlite")) as db:
            db.executescript(fixture.read_text(encoding="utf-8"))
        model = ShellModel()
        env = clean_env(directory)
        deadline = time.monotonic() + timeout
        port, children = start_server(stack, server, state, env, {"alice": alice, "bob": bob},
                                      model, deadline)
        call = partial(request, port, deadline)
        sid = create_space(call, alice, "Shell")
        agents = call(alice, "GET", f"{SPACES}/{quote(sid, safe='')}/agents", read_json=True)
        for tool in ("workspace.write", "workspace.shell"):
            require(tool in agents["default_tools"] and tool in agents["agents"][0]["tools"],
                    f"{tool} is not on by default")

        # Exercise the existing agent, not the freshly created one.
        space = f"{SPACES}/s-0000000000000001"
        room = f"{space}/rooms/lobby"
        upgraded = call(alice, "GET", f"{space}/agents", read_json=True)
        by_handle = {a["handle"]: a["tools"] for a in upgraded["agents"]}
        require(by_handle.get("agent") == agents["default_tools"],
                f"the upgraded default agent has {by_handle.get('agent')}")
        require(not {"workspace.write", "workspace.shell"} & set(by_handle["narrowed"]),
                "the narrowed agent gained tools")
        call(alice, "POST", f"{space}/members", body={"user_id": "bob"})
        token = issue_token(call, alice, f"{space}/runner-token", "issue the runner token")
        children.append(start_child(stack, "runner", runner, state, env | {
            "METRO_RUNNER_TOKEN": token,
            "METRO_SERVER_URL": f"http://{HOST}:{port}",
            "METRO_WORKSPACE": str(workspace),
        }))

        def ask(text):
            call(bob, "POST", f"{room}/messages", body={"text": f"@agent {text}", "invoke_agent": True})

        def reply_after(after):
            event, _ = wait_events(call, alice, room, lambda e: e["kind"] == "agent",
                                   children, model, deadline, after)
            return event

        def idle():
            while True:
                runs = call(alice, "GET", "/v1/runs", read_json=True)["runs"]
                if all(r["status"] != "running" for r in runs):
                    return
                time.sleep(min(0.05, remaining(deadline)))

        # Write needs no approval.
        ask("write the note")
        reply = reply_after(0)
        require("wrote 17 bytes to notes/hello.txt" in reply["text"], "write did not report")
        require((workspace / "notes" / "hello.txt").read_text() == "hello from metro\n",
                "the runner did not write the file")
        idle()

        # Shell waits for the owner; Bob (a member) can't approve.
        mark = reply["id"]
        ask("show the note")
        event, _ = wait_events(call, alice, room, lambda e: e["kind"] == "shell_approval",
                               children, model, deadline, mark)
        approval = approval_of(event)
        decide = f"{space}/shell-approvals/{approval['approval_id']}"
        call(bob, "POST", decide, body={"decision": "approve"}, expect=(403,),
             label="a member who isn't the approver")
        call(alice, "POST", decide, body={"decision": "approve"}, label="the owner approves")
        call(alice, "POST", decide, body={"decision": "deny"}, expect=(409,),
             label="a second decision")
        reply = reply_after(event["id"])
        for needle in ("exit: 0", "hello from metro", "dumb", str(workspace.resolve())):
            require(needle in reply["text"], f"shell output is missing {needle!r}")
        idle()

        # The composer uses a different endpoint from Settings. A second
        # client viewing the same room sees the committed change and event.
        mode_path = f"{space}/shell-mode"
        def shell(user):
            return call(user, "GET", f"{space}/runner", read_json=True)["shell"]

        def change(user, mode, revision, **kwargs):
            return call(user, "PUT", mode_path, body={
                "mode": mode, "room_id": "lobby", "policy_revision": revision,
            }, **kwargs)

        before = shell(alice)
        require(before["can_change"] and not shell(bob)["can_change"],
                "composer permission view is wrong for owner or member")
        revision = before["policy_revision"]
        mark = reply["id"]
        change(bob, "off", revision, expect=(403,))
        denied = change(alice, "off", revision, read_json=True)["shell"]
        require(denied["shell_mode"] == "off" and denied["policy_revision"] != revision,
                "Deny all didn't update the policy revision")
        stale = change(alice, "allow", revision, expect=(409,), read_json=True)
        require(stale["code"] == "stale_shell_policy"
                and stale["shell"]["policy_revision"] == denied["policy_revision"],
                "stale composer save didn't return the current view")
        require(shell(bob)["shell_mode"] == "off", "the second client didn't see the change")
        markers = [e for e in read_events(call, bob, room, mark)
                   if e["kind"] == "shell_mode_changed"]
        require(len(markers) == 1, "expected one marker, only for the committed change")
        payload = json.loads(markers[0]["text"])
        require(payload["from"] == "approve" and payload["to"] == "off"
                and payload["effective"] == "off" and payload["by"]["id"] == "alice",
                "shell mode marker has incorrect attribution or modes")
        require(not any(e["kind"] == "shell_mode_changed"
                        for e in read_events(call, alice, f"{SPACES}/{sid}/rooms/lobby")),
                "shell mode marker leaked to a different Space")
        ask("composer fixture while off")
        reply = reply_after(markers[0]["id"])
        require("turned off" in reply["text"] and not (workspace / "composer-ran").exists(),
                "Deny all didn't refuse the shell call")
        idle()

        # Switching to Allow all doesn't decide an approval already waiting.
        asking = change(alice, "approve", denied["policy_revision"], read_json=True)["shell"]
        ask("composer fixture awaiting approval")
        event, _ = wait_events(call, bob, room, lambda e: e["kind"] == "shell_approval",
                               children, model, deadline, reply["id"])
        approval = approval_of(event)
        change(alice, "allow", asking["policy_revision"])
        require(shell(bob)["shell_mode"] == "allow", "second client didn't see Allow all")
        require(not (workspace / "composer-ran").exists()
                and not any(e["kind"] == "shell_approval_resolved"
                            for e in read_events(call, bob, room, event["id"])),
                "changing the mode resolved a pending approval")
        call(alice, "POST", f"{space}/shell-approvals/{approval['approval_id']}",
             body={"decision": "approve"})
        reply = reply_after(event["id"])
        require("exit: 0" in reply["text"] and (workspace / "composer-ran").is_file(),
                "a pending approval could not be approved after the mode change")
        idle()

        # A stopped run kills its running command through the heartbeat.
        ask("sleep for a while")
        pid = None
        while pid is None:
            check_processes(children, model)
            ready = workspace / "started"
            if ready.exists() and (value := ready.read_text().strip()):
                pid = int(value)
            else:
                time.sleep(min(0.05, remaining(deadline)))
        identity = proc_identity(pid)
        require(identity, "expected a live foreground shell PID in Linux procfs")
        runs = call(alice, "GET", "/v1/runs", read_json=True)["runs"]
        running = [r["id"] for r in runs if r["status"] == "running"]
        require(len(running) == 1, "expected one running run")
        call(alice, "POST", f"/v1/runs/{running[0]}/stop", body={})
        while proc_identity(pid) == identity:
            check_processes(children, model)
            time.sleep(min(0.05, remaining(deadline)))
        require(not (workspace / "finished").exists(), "the stopped command ran to completion")
    print("PASS: upgraded agent received write and shell; write needed no approval; "
          "shell waited for the owner and ran in the workspace "
          "with TERM=dumb; composer changes were revision-checked, visible to a member, "
          "and preserved pending approval; stopping the run killed the command.")


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, terminate)
    raise SystemExit(main(run_shell, description=__doc__))
