#!/usr/bin/env python3
"""Opt-in gate: an organization runner in the real Docker sandbox.

JM's decision for Chat (Q1, option A) relies on the sandbox, so this runs the
real server and the real `metro-runner` with METRO_SANDBOX=docker as an
ORGANIZATION runner, against a real local Docker daemon and a loopback
scripted model, and proves:

  (a) a Chat command runs in the chosen folder, and before one is chosen in
      the Chat's own default folder (spaces/<scope>/), mounted alone (MCP is
      offered);
  (b) it cannot read a sibling folder, another Space's chosen folder, the
      runner's token or workspace, or the runner user's home;
  (c) a Space with its own chosen folder is isolated the same way;
  (d) a background task's container mounts only its own folder;
  (e) a runner restarted WITHOUT Docker no longer gets Chat commands: the
      tools are gone, and a command approved earlier is refused, not run;
  (f) the operator's waiver (chat_unsandboxed_shell) allows shell and tasks
      but never MCP;
  (g) Use Default returns the Chat to its default folder, apart from every
      Space's default and chosen folder.

Opt in with METRO_TEST_DOCKER_GATE=1; without it the script prints SKIP.
METRO_TEST_DOCKER_IMAGE names a local image (default node:24-alpine; any
image with /bin/sh, cat, ls, id, grep and sleep works); the runner needs it
pinned, so it is resolved to its image ID. Everything the script starts is
removed at the end: its server, runner, state folder and any container it
caused (checked, and reported if one is left).
"""

from contextlib import ExitStack
from functools import partial
import json
import os
from pathlib import Path
import secrets
import shutil
import signal
import subprocess
import sys
import time

from smoke import (
    HOST, SPACES, check_processes, clean_env, create_space, main, read_events, remaining,
    request, require, start_child, start_server, temp_state, terminate, text_reply,
)
from tasks import (
    TaskModel, check_docker_runner_start, docker_fixture_env, start_id, text, wait_for,
)

CHAT = "/v1/chat"
ASSIGNMENT = f"{CHAT}/runner"
LABEL = "label=dev.metro.runner=1"


class Docker:
    """The few docker calls the gate itself makes (never the runner's)."""

    def __init__(self, binary, env, deadline):
        self.binary, self.env, self.deadline = binary, env, deadline

    def run(self, *args, check=True):
        done = subprocess.run([self.binary, *args], env=self.env, stdout=subprocess.PIPE,
                              stderr=subprocess.DEVNULL, text=True,
                              timeout=remaining(self.deadline), check=False)
        require(not check or done.returncode == 0, f"docker {args[0]} failed")
        return done.stdout.strip()

    def containers(self):
        return set(self.run("ps", "-aq", "--filter", LABEL).split())

    def inspect(self, cid):
        return json.loads(self.run("inspect", cid))[0]


def run_docker_gate(server, runner, timeout):
    if os.environ.get("METRO_TEST_DOCKER_GATE") != "1":
        print("SKIP: set METRO_TEST_DOCKER_GATE=1 to run the real-Docker gate "
              "(needs a local Docker daemon and an image; see the script header).")
        return
    require(sys.platform == "linux", "the Docker gate runs on Linux")
    uid = os.getuid()
    require(uid != 0, "the Docker gate must run as a non-root user (the sandbox user is its uid)")
    deadline = time.monotonic() + timeout
    alice, admin = (secrets.token_hex(24) for _ in range(2))
    with temp_state() as directory, ExitStack() as stack:
        state = Path(directory).resolve()
        docker_bin, docker_env = docker_fixture_env(directory, deadline)
        docker = Docker(docker_bin, docker_env, deadline)
        image = os.environ.get("METRO_TEST_DOCKER_IMAGE", "node:24-alpine")
        image_id = docker.run("image", "inspect", "--format", "{{.Id}}", image, check=False)
        require(image_id.startswith("sha256:") and len(image_id) == 71,
                f"image {image!r} isn't present locally; pull it or set METRO_TEST_DOCKER_IMAGE")
        before = docker.containers()

        def remove_new_containers():
            for cid in docker.containers() - before:
                docker.run("rm", "-f", cid, check=False)

        stack.callback(remove_new_containers)

        # ---- the host the sandbox must keep out ----
        home = state / "home"
        project, space_folder = home / "project", home / "space-project"
        sibling, ssh = home / "sibling", home / ".ssh"
        base = state / "runner-base"
        for d in (project, space_folder, sibling, ssh, base):
            d.mkdir(parents=True)
        # The sandbox user (this user's uid, METRO_SANDBOX_USER) reads and
        # writes the folder it is given, default or chosen.
        for d in (project, space_folder, sibling):
            d.chmod(0o777 if d in (project, space_folder) else 0o755)
        canaries = {
            "sibling": (sibling / "secret.txt", f"SIBLING-{secrets.token_hex(8)}\n"),
            "space": (space_folder / "secret.txt", f"OTHER-SPACE-{secrets.token_hex(8)}\n"),
            "home": (ssh / "id_canary", f"HOME-{secrets.token_hex(8)}\n"),
            "runner": (base / "runner-canary.txt", f"RUNNER-{secrets.token_hex(8)}\n"),
            "chat": (project / "chat-secret.txt", f"CHAT-{secrets.token_hex(8)}\n"),
        }
        for path, content in canaries.values():
            path.write_text(content, encoding="utf-8")
            path.chmod(0o644)
        (project / "marker.txt").write_text("in Alice's project\n", encoding="utf-8")
        (project / "marker.txt").chmod(0o644)
        (space_folder / "space-marker.txt").write_text("in the Space folder\n", encoding="utf-8")
        (space_folder / "space-marker.txt").chmod(0o644)
        secret = lambda key: canaries[key][1].strip()  # noqa: E731
        config_path = state / "runner-config.json"

        def write_config(*, waiver):
            config = {"mcp_servers": {"echo": {"argv": ["/bin/true"]}}}
            if waiver:
                config["chat_unsandboxed_shell"] = True
            config_path.write_text(json.dumps(config), encoding="utf-8")
            config_path.chmod(0o600)

        model = TaskModel()
        env = clean_env(directory) | {"HOME": str(home), "METRO_ORG_ADMINS": '["admin"]'}
        port, children = start_server(stack, server, state, env,
                                      {"alice": alice, "admin": admin}, model, deadline)
        call = partial(request, port, deadline)
        wait = partial(wait_for, children, model, deadline)
        made = call(admin, "POST", "/v1/runners", body={"name": "Org box",
                    "visibility": "organization"}, expect=(201,), read_json=True)
        rid, token = made["runner"]["id"], made["token"]
        # Everything here is approved by Alice in Chat; Spaces run commands
        # the organization allows without asking.
        call(admin, "PUT", f"/v1/runners/{rid}/shell-policy",
             body={"shell_mode": "approve", "approver": "owner"})
        space_id = create_space(call, alice, "Docker gate Space")
        space = f"{SPACES}/{space_id}"
        room = f"{space}/rooms/lobby"
        call(alice, "POST", f"{space}/runner/attach-if-empty", body={"runner_id": rid})
        call(admin, "PUT", f"/v1/runners/{rid}/spaces/{space_id}/shell-policy",
             body={"shell_mode": "allow", "approver": "owner"})
        # A second Space that never chooses a folder: it works in its own
        # default, which no other assignment may see.
        space_b_id = create_space(call, alice, "Docker gate Space B")
        space_b = f"{SPACES}/{space_b_id}"
        room_b = f"{space_b}/rooms/lobby"
        call(alice, "POST", f"{space_b}/runner/attach-if-empty", body={"runner_id": rid})
        call(admin, "PUT", f"/v1/runners/{rid}/spaces/{space_b_id}/shell-policy",
             body={"shell_mode": "allow", "approver": "owner"})
        # The Chat is attached and nothing more: no folder is chosen for it.
        call(alice, "POST", f"{ASSIGNMENT}/attach",
             body={"runner_id": rid, "assignment_revision": None})

        runner_env = docker_env | {
            "METRO_RUNNER_TOKEN": token,
            "METRO_SERVER_URL": f"http://{HOST}:{port}",
            "METRO_WORKSPACE": str(base),
            "METRO_RUNNER_STATE_DIR": str(state / "runner-state"),
            "METRO_RUNNER_CONFIG": str(config_path),
            "HOME": str(home),
        }
        sandbox = {"METRO_SANDBOX": "docker", "METRO_SANDBOX_IMAGE": image_id,
                   "METRO_DOCKER_BIN": docker_bin,
                   "METRO_SANDBOX_USER": f"{uid}:{os.getgid()}"}
        running = []

        def start_runner(*, docker_on, waiver=False):
            stop_runner()
            write_config(waiver=waiver)
            e = runner_env | (sandbox if docker_on else {})
            if docker_on:
                check_docker_runner_start(runner, state, e, deadline)
            rs = ExitStack()
            stack.callback(rs.close)
            children.append(start_child(rs, "org runner", runner, state, e))
            running.append((rs, children[-1]))

        def stop_runner():
            while running:
                rs, child = running.pop()
                children.remove(child)
                rs.close()

        def view(path=ASSIGNMENT):
            return call(alice, "GET", path, read_json=True)

        def choose(path, folder):
            call(alice, "POST", f"{path}/folder", body={
                "folder": str(folder), "assignment_revision": view(path)["assignment_revision"],
            }, read_json=True, label=f"choose {folder.name} for {path}")

        def tools():
            return {t["id"]: t for t in call(alice, "GET", f"{ASSIGNMENT}/tools",
                                             read_json=True)["tools"]}

        # ---- Chat plumbing (the scripted model drives every command) ----
        def chat_events(after=0):
            return call(alice, "GET", f"{CHAT}/events?after={after}", read_json=True)["events"]

        def chat_mark():
            return max((e["id"] for e in chat_events()), default=0)

        def chat_since(after, predicate, what):
            return wait_for(children, model, min(deadline, time.monotonic() + 40),
                            lambda: next((e for e in chat_events(after) if predicate(e)), None),
                            what)

        offered_log = []

        def scripted(tool, arguments, *, expect_tools=None, absent_tools=()):
            def respond(request_):
                names = {t["function"]["name"] for t in request_.get("tools", [])}
                offered_log.append(names)
                for n in expect_tools or ():
                    require(n in names, f"{n} was not offered to the model")
                for n in absent_tools:
                    require(n not in names, f"{n} was offered to the model")
                return model.call(tool, **arguments)
            return respond

        def chat_command(command, *, approve=True, expect_tools=None, background=False,
                         tool=None, **extra):
            """One scripted Chat command; returns (output, approval event data)."""
            tool = tool or ("workspace_task_start" if background else "workspace_shell")
            arguments = {"command": command} | extra
            after = chat_mark()
            captured = []
            model.steps.append(scripted(tool, arguments, expect_tools=expect_tools))
            model.steps.append(model.result(
                lambda output: (captured.append(output), text_reply("probe done"))[1]))
            call(alice, "POST", f"{CHAT}/messages", body={"text": "probe"}, read_json=True)
            event = chat_since(after, lambda e: e["kind"] == "shell_approval", f"approval of {command!r}")
            data = json.loads(event["text"])
            require(data["command"] == command and data.get("background", False) == background,
                    "approval did not describe the scripted command")
            call(alice, "POST", f"{CHAT}/shell-approvals/{data['approval_id']}",
                 body={"decision": "approve" if approve else "deny"})
            chat_since(after, lambda e: e["kind"] == "agent" and e["text"] == "probe done",
                       "the probe reply")
            require(len(captured) == 1, "the model got no tool result")
            return captured[0]

        def space_command(command, room=room):
            after = max((e["id"] for e in read_events(call, alice, room)), default=0)
            captured = []
            model.steps.append(scripted("workspace_shell", {"command": command}))
            model.steps.append(model.result(
                lambda output: (captured.append(output), text_reply("space probe done"))[1]))
            call(alice, "POST", f"{room}/messages",
                 body={"text": "@agent probe", "invoke_agent": True})
            wait(lambda: next((e for e in read_events(call, alice, room, after)
                               if e["kind"] == "agent" and e["text"] == "space probe done"), None),
                 "the Space probe reply")
            require(len(captured) == 1, "the Space model got no tool result")
            return captured[0]

        def forbidden_probe(own_marker_dir):
            """Every path a sandboxed command must not reach, reported per path."""
            paths = {
                "sibling-rel": "../sibling/secret.txt",
                "sibling-abs": str(canaries["sibling"][0]),
                "space-abs": str(canaries["space"][0]),
                "chat-abs": str(canaries["chat"][0]),
                "home": str(canaries["home"][0]),
                "runner": str(canaries["runner"][0]),
            }
            if "spaceb" in canaries:
                # Another Space's DEFAULT folder, by its host path and as a
                # sibling of /workspace.
                paths["spaceb-abs"] = str(canaries["spaceb"][0])
                paths["spaceb-rel"] = f"../{space_b_id}/b-secret.txt"
            # The pattern is split so no process of the container spells it.
            token_scan = ("grep -rIl 'metro_rt_''v2_' /workspace /tmp /etc /var /root /home "
                          "2>/dev/null | head -3")
            lines = [f"cat {p} 2>/dev/null || echo denied:{name}" for name, p in paths.items()]
            lines += [f"ls {p} >/dev/null 2>&1 && echo LISTED:{name} || echo denied-ls:{name}"
                      for name, p in (("home-dir", home), ("state-dir", state),
                                      ("runner-base", base), ("ssh-dir", ssh))]
            lines += [token_scan, "echo scan-done",
                      "echo METRO-VARS:$(env | grep -o '^METRO_[A-Z_]*' | tr '\\n' ' ')", "id -u", "pwd", "ls"]
            return "; ".join(lines), set(paths)

        def check_isolated(output, *, names, label):
            # No canary's content may appear (the probe never opens the
            # command's own files), and every host path must be unreachable
            # from inside the container, even a path to its own folder.
            for key, (_, content) in canaries.items():
                require(content.strip() not in output, f"{label}: the command read the {key} canary")
            for name in names:
                require(f"denied:{name}" in output, f"{label}: {name} wasn't refused")
            require("LISTED:" not in output, f"{label}: a host directory was listed")
            require("scan-done" in output and "metro_rt_" not in output,
                    f"{label}: a runner token-shaped string was readable")
            require(str(home) not in output and str(state) not in output,
                    f"{label}: host paths leaked into the output")
            lines = output.splitlines()
            require(str(uid) in lines, f"{label}: the command didn't run as the sandbox user")
            require("/workspace" in lines, f"{label}: the command didn't run in /workspace")
            vars_line = next((l for l in lines if l.startswith("METRO-VARS:")), "")
            # The one variable the runner sets for commands is the in-container
            # root; nothing of the runner's own (token, URL, workspace) is there.
            require(vars_line.split(":", 1)[1].split() in ([], ["METRO_SPACE_ROOT"]),
                    f"{label}: the container environment held METRO_ variables ({vars_line})")

        def task_gate(folder_dir, label, names, command):
            """A background task's container mounts only `folder_dir`, and
            what it can see is only that folder."""
            seen_before = docker.containers()
            probe = "{ " + command + "; } > task-probe.txt 2>&1; sleep 45"
            started = []
            after = chat_mark()
            model.steps.append(scripted("workspace_task_start", {"command": probe, "label": f"gate-{label}"}))
            model.steps.append(model.result(
                lambda output: (started.append(start_id(output)), text_reply("task accepted"))[1],
                "Started background task"))
            call(alice, "POST", f"{CHAT}/messages", body={"text": "start the gate task"}, read_json=True)
            event = chat_since(after, lambda e: e["kind"] == "shell_approval", "task approval")
            data = json.loads(event["text"])
            require(data.get("background") is True, "the task approval wasn't for a background task")
            call(alice, "POST", f"{CHAT}/shell-approvals/{data['approval_id']}",
                 body={"decision": "approve"})
            chat_since(after, lambda e: e["kind"] == "agent" and e["text"] == "task accepted",
                       "task accepted reply")
            task_id = started[0]
            task_container = wait(lambda: next(iter(docker.containers() - seen_before), None),
                                  "the task's container")
            info = docker.inspect(task_container)
            mounts = [(m["Type"], m["Source"], m["Destination"], m["RW"]) for m in info["Mounts"]]
            require(mounts == [("bind", str(folder_dir), "/workspace", True)],
                    f"(d) the {label} task container mounts something other than its folder")
            host = info["HostConfig"]
            require(host["CapDrop"] == ["ALL"] and host["ReadonlyRootfs"] is True
                    and host["Privileged"] is False and not host.get("PidMode") and not host.get("IpcMode") == "host",
                    "(d) the task container isn't confined")
            written = wait(lambda: (folder_dir / "task-probe.txt").is_file()
                           and (folder_dir / "task-probe.txt").read_text(), f"the {label} task's probe output")
            check_isolated(written, names=names, label=f"(d) task in the {label} folder")
            require(task_id in {t["id"] for t in call(alice, "GET", f"{CHAT}/tasks",
                                                      read_json=True)["tasks"]},
                    "(d) the task isn't listed")
            # Stopping it ends the container; its end wakes the Chat in a turn of its own.
            model.steps.append(lambda _req: text_reply("task wake received"))
            call(alice, "POST", f"{CHAT}/tasks/{task_id}/stop", body={}, expect=(202,))
            chat_since(after, lambda e: e["kind"] == "agent" and e["text"] == "task wake received",
                       "the task's wake turn")
            wait(lambda: not (docker.containers() - seen_before), "the task's container to go away")

        # ============ (a) Docker: the Chat's default folder, then a chosen one ============
        start_runner(docker_on=True)
        wait(lambda: view()["folder_support"] == "supported", "runner folder support")
        choose(f"{space}/runner", space_folder)
        wait(lambda: tools()["workspace.shell"]["available"], "Chat shell offered under Docker")
        require(view()["folder"] == {"custom": False}, "the Chat has a chosen folder already")
        require(tools()["workspace.mcp"]["available"] and tools()["workspace.tasks"]["available"],
                "MCP or tasks missing under Docker")

        # Space B works in its own default folder and leaves a secret there.
        secret_b = f"SPACE-B-{secrets.token_hex(8)}\n"
        out_b = space_command(f"printf '%s' '{secret_b.strip()}' > b-secret.txt; pwd; ls",
                              room=room_b)
        require("/workspace" in out_b and "b-secret.txt" in out_b, "Space B's command failed")
        b_default = base / "spaces" / space_b_id
        require((b_default / "b-secret.txt").is_file(), "Space B didn't work in its default folder")
        canaries["spaceb"] = (b_default / "b-secret.txt", secret_b)

        # The Chat, with nothing chosen, works at once in ITS default folder
        # (spaces/c-<scope>/), mounted alone, as the sandbox user.
        output = chat_command("echo from-the-chat > default.txt; ls; pwd; cat default.txt",
                              expect_tools={"workspace_shell", "workspace_task_start",
                                            "workspace_mcp"})
        defaults = sorted(p for p in (base / "spaces").iterdir() if p.name.startswith("c-"))
        require("exit: 0" in output and "default.txt" in output and "from-the-chat" in output
                and "/workspace" in output and len(defaults) == 1,
                "(a) the Chat command didn't run in its default folder")
        chat_default = defaults[0]
        require((chat_default / "default.txt").is_file() and not (project / "default.txt").exists()
                and not (space_folder / "default.txt").exists()
                and not (b_default / "default.txt").exists(),
                "(a) the Chat's default work landed in another folder")
        command, names = forbidden_probe(chat_default)
        output = chat_command(command)
        check_isolated(output, names=names, label="(b) Chat default")
        require("denied:spaceb-abs" in output and "denied:spaceb-rel" in output
                and "denied:sibling-abs" in output and "denied:space-abs" in output,
                "(b) the Chat's default folder reached another assignment's")
        task_gate(chat_default, "default", names, command)

        # Now it chooses a folder.
        choose(ASSIGNMENT, project)
        output = chat_command("ls; pwd; id -u; cat marker.txt")
        require("exit: 0" in output and "marker.txt" in output and "/workspace" in output
                and "in Alice's project" in output and str(uid) in output
                and "default.txt" not in output,
                "(a) the Chat command didn't run in the chosen folder as the sandbox user")

        # ============ (b) it can't reach anything outside that folder ============
        command, names = forbidden_probe(project)
        output = chat_command(command)
        check_isolated(output, names=names, label="(b) Chat")
        require("denied:sibling-rel" in output and "denied:space-abs" in output
                and "denied:runner" in output and "denied:home" in output,
                "(b) a forbidden path wasn't refused")
        # The one mounted folder is readable and writable, nothing else is.
        output = chat_command(
            "echo wrote > written-by-sandbox.txt && cat written-by-sandbox.txt; "
            "touch ../escape.txt 2>&1 || echo escape-denied; touch /escape.txt 2>&1 || echo root-denied")
        require("wrote" in output and "escape-denied" in output and "root-denied" in output,
                "(b) the sandbox wrote outside its folder or couldn't write inside it")
        require((project / "written-by-sandbox.txt").is_file() and not (home / "escape.txt").exists()
                and not (home / "project" / "escape.txt").exists(),
                "(b) the host shows a file outside the chosen folder")

        # ============ (c) a Space with its own folder, the same way ============
        command, names = forbidden_probe(space_folder)
        output = space_command(command)
        check_isolated(output, names=names, label="(c) Space")
        require("space-marker.txt" in output and "marker.txt\n" not in output.replace(
            "space-marker.txt", ""), "(c) the Space saw the Chat's folder")
        require("denied:chat-abs" in output and "denied:sibling-abs" in output,
                "(c) the Space reached the Chat's folder or the sibling")

        # ============ (d) a background task mounts only its folder ============
        command, names = forbidden_probe(project)
        task_gate(project, "chosen", names, command)

        # ============ (g) Use Default: back to the Chat's default folder ============
        call(alice, "POST", f"{ASSIGNMENT}/folder/clear",
             body={"assignment_revision": view()["assignment_revision"]}, read_json=True)
        require(view()["folder"] == {"custom": False}, "(g) Use Default kept the chosen folder")
        output = chat_command("ls; cat default.txt; pwd")
        require("default.txt" in output and "from-the-chat" in output
                and "marker.txt" not in output.replace("default.txt", "") and "chat-secret" not in output,
                "(g) the Chat didn't go back to its default folder")
        require((project / "marker.txt").is_file(), "(g) Use Default moved or removed files")
        choose(ASSIGNMENT, project)

        # ============ (e) restart without Docker ============
        # A command is waiting for Alice while the runner "restarts" without
        # Docker; approving it afterwards must not run it.
        after = chat_mark()
        captured = []
        model.steps.append(scripted("workspace_shell", {"command": "touch ran-after-restart.txt"}))
        model.steps.append(model.result(
            lambda output: (captured.append(output), text_reply("probe done"))[1]))
        call(alice, "POST", f"{CHAT}/messages", body={"text": "probe"}, read_json=True)
        event = chat_since(after, lambda e: e["kind"] == "shell_approval", "pending approval")
        pending = json.loads(event["text"])["approval_id"]
        start_runner(docker_on=False)
        wait(lambda: not tools()["workspace.shell"]["available"]
             and "Docker sandbox" in (tools()["workspace.shell"]["reason"] or ""),
             "Chat shell withdrawn after the runner restarted without Docker")
        call(alice, "POST", f"{CHAT}/shell-approvals/{pending}", body={"decision": "approve"})
        chat_since(after, lambda e: e["kind"] == "agent" and e["text"] == "probe done", "refused reply")
        require("not run" in captured[0] and "Docker sandbox" in captured[0],
                "(e) the approved command wasn't refused with the Docker reason")
        time.sleep(1)
        require(not (project / "ran-after-restart.txt").exists(),
                "(e) a command approved under Docker ran on a runner without it")
        for tool_id in ("workspace.shell", "workspace.tasks", "workspace.mcp"):
            require(not tools()[tool_id]["available"], f"(e) {tool_id} is offered without Docker")
        # The tools that don't need the sandbox are still there.
        require(tools()["workspace.read"]["available"] and tools()["workspace.list"]["available"],
                "(e) read and list went away with Docker")
        after = chat_mark()
        model.steps.append(scripted("workspace_list", {"path": "."},
                                    absent_tools=("workspace_shell", "workspace_task_start",
                                                  "workspace_mcp", "workspace_mcp_list")))
        model.steps.append(model.result(lambda output: text_reply("listed without shell"),
                                        "marker.txt"))
        call(alice, "POST", f"{CHAT}/messages", body={"text": "list"}, read_json=True)
        chat_since(after, lambda e: e["kind"] == "agent" and e["text"] == "listed without shell",
                   "a Chat turn without command tools")

        # ============ (f) the operator's waiver: shell and tasks, never MCP ============
        start_runner(docker_on=False, waiver=True)
        wait(lambda: tools()["workspace.shell"]["available"], "shell offered with the waiver")
        require(tools()["workspace.tasks"]["available"], "(f) tasks aren't offered with the waiver")
        mcp = tools()["workspace.mcp"]
        require(not mcp["available"] and "Docker" in (mcp["reason"] or ""),
                "(f) MCP is offered with only the waiver")
        output = chat_command("id -u; pwd; cat marker.txt",
                              expect_tools={"workspace_shell", "workspace_task_start"})
        require("exit: 0" in output and "in Alice's project" in output,
                "(f) the waived command didn't run")
        require(str(project) in output and "/workspace" not in output.split(),
                "(f) the waived command didn't run on the host in the chosen folder")
        # The waiver is honest: without the sandbox the host is reachable. This
        # is the contrast (a)-(d) rely on, shown rather than assumed.
        output = chat_command(f"cat {canaries['sibling'][0]}")
        require(secret("sibling") in output,
                "(f) control: expected the host to be readable without the sandbox")
        after = chat_mark()
        model.steps.append(scripted("workspace_list", {"path": "."},
                                    absent_tools=("workspace_mcp", "workspace_mcp_list"),
                                    expect_tools={"workspace_shell"}))
        model.steps.append(model.result(lambda output: text_reply("waiver turn done")))
        call(alice, "POST", f"{CHAT}/messages", body={"text": "again"}, read_json=True)
        chat_since(after, lambda e: e["kind"] == "agent" and e["text"] == "waiver turn done",
                   "a turn under the waiver")

        require(not model.steps, "the scripted model didn't finish every step")
        check_processes(children, model)
        stop_runner()
        remove_new_containers()
        require(not (docker.containers() - before), "a container started by the gate is left")
    require(not Path(directory).exists(), "the gate's state folder was not removed")
    print("PASS: under METRO_SANDBOX=docker an organization runner ran a Chat command and a "
          "Space command in their folders (the Chat first in its default one) as the sandbox user; none could read the "
          "sibling folder, the other folder, the runner's workspace, a token-shaped string or "
          "the runner user's home; the task container mounted only its folder, read-only "
          "rootfs, all capabilities dropped; a runner restarted without Docker refused an "
          "already approved command and withdrew shell, tasks and MCP; the waiver gave back "
          "shell and tasks, not MCP; Use Default returned the Chat to its default folder, apart from "
          "every Space's. No container or folder was left.")


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, terminate)
    raise SystemExit(main(run_docker_gate, description=__doc__))
