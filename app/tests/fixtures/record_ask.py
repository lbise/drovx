#!/usr/bin/env python3
"""Records `ask.jsonl`, the seam-2 recording of the agent's questions, from the real agent host
playing the fake agent (agent-host/tests/fake_pi.py). Run from the repository root after
`cargo build -p drovx-agent-host`:

    python3 app/tests/fixtures/record_ask.py > app/tests/fixtures/ask.jsonl

Turn 1 asks two questions with ask_user (one choice, with context, descriptions and a recommended
option; several choices); Leo picks Postgres with a comment, and Lint and Tests. Turn 2 asks a
yes/no question (an extension's confirm dialog), which Leo dismisses. Turn 3 asks again and waits:
the recording ends with the question open.
"""
import json
import os
import socket
import subprocess
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))))

DATABASE = {"questions": [
    {"question": "Which database should the cache use?",
     "context": "The cache needs **transactions**; both run here already:\n\n- `postgres` on :5432\n- a `cache.db` file",
     "options": [{"label": "Postgres", "description": "The server we already run; shared by every worker", "recommended": True},
                 {"label": "SQLite", "description": "A file next to the cache; nothing to run"}]},
    {"question": "Which checks should run before each commit?", "multi": True,
     "options": [{"label": "Lint", "description": "cargo clippy"}, {"label": "Tests", "description": "cargo test"}, {"label": "Types"}]},
]}

SHIP = {"questions": [
    {"question": "Where should I ship it?",
     "context": "The build passed. Staging is **free**; production has a freeze until Friday.",
     "options": [{"label": "Staging", "description": "Deploy now, try it there", "recommended": True},
                 {"label": "Production", "description": "Needs the freeze lifted"},
                 {"label": "Nowhere yet", "description": "Keep the build and wait"}]},
    {"question": "Who should hear about it?", "multi": True,
     "options": [{"label": "The team channel"}, {"label": "QA", "description": "They test staging builds"}]},
]}

TURNS = [
    ("t1", "Set up the cache's database", {"delay": 0.01, "messages": [
        {"text": ["Two questions first."], "tools": [{"id": "a1", "name": "ask_user", "args": DATABASE}]},
        {"text": ["Postgres it is, with lint and tests before each commit."]},
    ]}),
    ("t2", "Clean the build folder", {"delay": 0.01, "messages": [
        {"tools": [{"id": "g1", "name": "guard", "dialogs": [{"method": "confirm", "title": "Delete build/?", "message": "It holds 2.1 GB of artifacts."}]}]},
        {"text": ["Left it alone."]},
    ]}),
    ("t3", "Ship it", {"delay": 0.01, "messages": [
        {"text": ["Before I deploy:"], "tools": [{"id": "a2", "name": "ask_user", "args": SHIP}]},
        {"text": ["Done."]},
    ]}),
]


def answer(request, turn):
    """Leo's answer to `request` in `turn`: (response, answers)."""
    if turn == "t1":
        q0, q1 = request["questions"]
        return "accept", {
            q0["id"]: {"state": "submitted", "value": {"kind": "selected", "value": q0["options"][0]["id"], "freeformValues": ["and keep it on this machine"]}},
            q1["id"]: {"state": "submitted", "value": {"kind": "selected-many", "value": [q1["options"][0]["id"], q1["options"][1]["id"]]}},
        }
    return "decline", None


def main():
    host_bin = os.path.join(ROOT, "target/debug/drovx-agent-host")
    fake = os.path.join(ROOT, "agent-host/tests/fake_pi.py")
    lines = []
    with tempfile.TemporaryDirectory() as dir:
        sock_path = os.path.join(dir, "agents", "x.sock")
        for n, (turn, text, script) in enumerate(TURNS):
            path = os.path.join(dir, f"script{n}.json")
            json.dump(script, open(path, "w"))
            record(host_bin, fake, dir, sock_path, path, lines, turn, text, n)
        for line in lines:
            print(json.dumps(line, sort_keys=True).replace(dir, "/home/leo/src/demo"))


def record(host_bin, fake, dir, sock_path, script, lines, turn, text, n):
    host = subprocess.Popen([host_bin, "--socket", sock_path, "--cwd", dir, "--title", "drovx", "--", "python3", fake, script], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(200):
            try:
                s = socket.socket(socket.AF_UNIX)
                s.connect(sock_path)
                break
            except OSError:
                time.sleep(0.02)
        f = s.makefile("rwb")
        send = lambda m: (f.write((json.dumps(m) + "\n").encode()), f.flush())
        read = lambda: json.loads(f.readline())
        send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"channel": "ahp-root://", "protocolVersions": ["1.1.0"], "clientId": "rec", "initialSubscriptions": [], "_meta": {"drovx/asks": True}}})
        chat = read()["result"]["_meta"]["drovx/chat"]
        send({"jsonrpc": "2.0", "id": 2, "method": "subscribe", "params": {"channel": chat}})
        sub = read()
        offset = lines[-1]["params"]["serverSeq"] if lines else 0
        if not lines:
            sub["result"]["snapshot"]["resource"] = sub["result"]["snapshot"]["state"]["resource"] = "ahp-chat:/x"
            sub["result"]["snapshot"]["state"]["modifiedAt"] = "2026-12-10T10:00:00Z"
            lines.append(sub)
        started = f"2026-12-10T10:0{n * 5}:00Z"
        send({"jsonrpc": "2.0", "method": "dispatchAction", "params": {"channel": chat, "clientSeq": 1, "action": {"type": "chat/turnStarted", "turnId": turn, "startedAt": started, "message": {"text": text, "origin": {"kind": "user"}}}}})
        while True:
            msg = read()
            if msg.get("method") != "action":
                continue
            env = msg["params"]
            env["channel"] = "ahp-chat:/x"
            env["serverSeq"] += offset
            a = env["action"]
            if a["type"] in ("chat/turnComplete", "chat/turnCancelled"):
                a["duration"] = 12000
            if a["type"] == "drovx/agent":
                continue
            lines.append(msg)
            if a["type"] == "chat/inputRequested":
                if turn == "t3":
                    break
                response, answers = answer(a["request"], turn)
                done = {"type": "chat/inputCompleted", "requestId": a["request"]["id"], "response": response}
                if answers:
                    done["answers"] = answers
                send({"jsonrpc": "2.0", "method": "dispatchAction", "params": {"channel": chat, "clientSeq": 2, "action": done}})
            if a["type"] in ("chat/turnComplete", "chat/turnCancelled", "chat/error"):
                break
    finally:
        host.kill()
        host.wait()


main()
