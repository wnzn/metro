#!/usr/bin/env python3
"""Per-assignment folders end to end: the real server and the real runner, a
scripted model. One registered runner serves two Spaces from two different
folders of the same computer; each agent sees only its own folder, an
overlapping choice is refused (without naming the other Space), the folder
browser lists directories, and clearing a choice goes back to the default."""

from contextlib import ExitStack
from functools import partial
import json
from pathlib import Path
import secrets
import signal
import time
from urllib.parse import quote

from smoke import (
    HOST, SPACES, OpenAIModel, check_processes, clean_env, content_parts, create_space, main,
    read_events, remaining, request, require, start_child, start_server, temp_state, terminate,
    text_reply, tool_reply,
)


class FolderModel(OpenAIModel):
    """The person's message names the one tool call; the next turn quotes its
    result."""

    def respond(self, request):
        last = request["messages"][-1]
        if last["role"] == "tool":
            return text_reply("tool said: " + " ".join(content_parts(last.get("content"))))
        prompt = " ".join(content_parts(last.get("content")))
        if "read the sibling" in prompt:
            call = {"name": "workspace_read", "arguments": json.dumps({"path": "../b/marker-b"})}
        else:
            call = {"name": "workspace_list", "arguments": json.dumps({})}
        return tool_reply(f"call_{self.stage}", call)


def run_folders(server, runner, timeout):
    alice = secrets.token_hex(24)
    with temp_state() as directory, ExitStack() as stack:
        state = Path(directory)
        base = state / "runner-base"
        base.mkdir()
        proj = state / "home" / "proj"
        for name in ("a", "b"):
            (proj / name).mkdir(parents=True)
            (proj / name / f"marker-{name}").write_text(f"folder {name}\n")
        (proj / "a" / "inner").mkdir()
        model = FolderModel()
        env = clean_env(directory)
        deadline = time.monotonic() + timeout
        port, children = start_server(stack, server, state, env, {"alice": alice}, model, deadline)
        call = partial(request, port, deadline)
        sid_a = create_space(call, alice, "Project A")
        sid_b = create_space(call, alice, "Project B")
        made = call(alice, "POST", "/v1/runners", body={"name": "Laptop", "visibility": "personal"},
                    expect=(201,), read_json=True)
        for sid in (sid_a, sid_b):
            call(alice, "POST", f"{SPACES}/{sid}/runner/attach-if-empty",
                 body={"runner_id": made["runner"]["id"]}, label="attach the runner")
        children.append(start_child(stack, "runner", runner, state, env | {
            "METRO_RUNNER_TOKEN": made["token"],
            "METRO_SERVER_URL": f"http://{HOST}:{port}",
            "METRO_WORKSPACE": str(base),
        }))

        def snapshot(sid):
            return call(alice, "GET", f"{SPACES}/{sid}/runner", read_json=True)

        # The runner says it can serve chosen folders with its first claim.
        while snapshot(sid_a).get("folder_support") != "supported":
            check_processes(children, model)
            time.sleep(min(0.05, remaining(deadline)))

        def choose(sid, folder, expect=(200,)):
            return call(alice, "POST", f"{SPACES}/{sid}/runner/folder", body={
                "folder": str(folder), "assignment_revision": snapshot(sid)["assignment_revision"],
            }, expect=expect, read_json=True, label=f"choose {folder.name} for {sid}")

        chosen = choose(sid_a, proj / "a")
        require(chosen["folder"] == str(proj / "a"), "the canonical folder wasn't stored")
        require(snapshot(sid_a)["folder"] == {"custom": True, "path": str(proj / "a")},
                "the owner doesn't see the folder")

        # Overlapping choices are refused, and the refusal names no one else.
        refused = choose(sid_b, proj / "a" / "inner", expect=(422,))
        require(refused["code"] == "folder_overlaps", f"unexpected refusal {refused}")
        require(sid_a not in refused["error"], "the refusal named another Space")
        require(snapshot(sid_b)["folder"] == {"custom": False}, "a refused choice was kept")
        for bad in (proj, state, Path("relative"), state / "missing"):
            refused = choose(sid_b, bad, expect=(422, 400))
            require("folder_" in refused.get("code", ""), f"{bad}: {refused}")
        choose(sid_b, proj / "b")

        listing = call(alice, "POST", f"{SPACES}/{sid_a}/runner/folders/browse",
                       body={"path": str(proj)}, read_json=True, label="browse")
        entries = {e["name"]: e["usable"] for e in listing["entries"]}
        require(entries == {"a": True, "b": False}, f"unexpected listing {entries}")
        require(listing["parent"] == str(proj.parent), "the listing has no parent")

        def ask(sid, text):
            room = f"{SPACES}/{quote(sid, safe='')}/rooms/lobby"
            before = [e["id"] for e in read_events(call, alice, room)]
            mark = max(before, default=0)
            call(alice, "POST", f"{room}/messages", body={"text": f"@agent {text}", "invoke_agent": True})
            while True:
                check_processes(children, model)
                events = read_events(call, alice, room, mark)
                hit = [e for e in events if e["kind"] == "agent"]
                if hit:
                    return hit[-1]["text"]
                time.sleep(min(0.05, remaining(deadline)))

        # Each agent sees only its own folder.
        a_list = ask(sid_a, "list the folder")
        require("marker-a" in a_list and "marker-b" not in a_list and "inner" in a_list,
                f"Space A saw {a_list!r}")
        b_list = ask(sid_b, "list the folder")
        require("marker-b" in b_list and "marker-a" not in b_list, f"Space B saw {b_list!r}")
        sibling = ask(sid_a, "read the sibling")
        require("folder b" not in sibling, f"Space A read B's file: {sibling!r}")
        # Clearing goes back to the default, empty, folder.
        call(alice, "POST", f"{SPACES}/{sid_a}/runner/folder/clear",
             body={"assignment_revision": snapshot(sid_a)["assignment_revision"]})
        require(snapshot(sid_a)["folder"] == {"custom": False}, "the folder wasn't cleared")
        again = ask(sid_a, "list the folder")
        require("marker-a" not in again, f"the default folder showed the chosen one: {again!r}")
    print("PASS: one runner served two Spaces from two folders; each agent saw only its own; "
          "overlapping, home, relative and missing choices were refused without naming another Space; "
          "browsing listed directories only; clearing went back to the default folder.")


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, terminate)
    raise SystemExit(main(run_folders, description=__doc__))
