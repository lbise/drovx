#!/usr/bin/env python3
"""Records `work.jsonl`, the seam-2 recording of a turn with every kind of step, from the real
agent host playing the fake agent (agent-host/tests/fake_pi.py). Run from the repository root
after `cargo build -p drovx-agent-host`:

    python3 app/tests/fixtures/record_work.py > app/tests/fixtures/work.jsonl

Turn 1 thinks, writes, reads (a range), runs a failing command, searches, edits (a diff), reads a
picture and a missing file, runs the tests again and answers. Turn 2 is stopped while its command
runs. The host's durations are replaced by round ones so the work line reads the same each time.
"""
import base64
import json
import os
import socket
import struct
import subprocess
import sys
import tempfile
import time
import zlib

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))))


def png(w, h):
    """A small picture: a two-colour gradient with a frame."""
    rows = b""
    for y in range(h):
        rows += b"\0"
        for x in range(w):
            edge = x < 3 or y < 3 or x >= w - 3 or y >= h - 3
            r, g, b = (230, 230, 240) if edge else (40 + 180 * x // w, 90 + 100 * y // h, 200 - 120 * x // w)
            rows += bytes((r, g, b))
    chunk = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")


PATCH = "--- src/parse.c\n+++ src/parse.c\n@@ -40,7 +40,7 @@\n int parse_line(const char *s) {\n-    if (s[0] == '#')\n+    if (s == NULL || s[0] == '#')\n         return 0;\n     return 1;\n }\n"

SCRIPT = {
    "delay": 0.01,
    "messages": [
        {
            "thinking": ["The user says the build fails. ", "I should run the tests first,\nthen read the parser."],
            "text": ["Let me run the tests."],
            "tools": [
                {"id": "c1", "name": "read", "args": {"path": "{cwd}/src/parse.c", "offset": 40, "limit": 51},
                 "result": {"content": [{"type": "text", "text": "int parse_line(const char *s) {\n    if (s[0] == '#')\n        return 0;\n    return 1;\n}"}]}},
                {"id": "c2", "name": "bash", "args": {"command": "make test"}, "durationMs": 4200, "isError": True,
                 "updates": [{"content": [{"type": "text", "text": "cc -c src/parse.c\n"}]}],
                 "result": {"content": [{"type": "text", "text": "cc -c src/parse.c\ntest_parse: segfault in parse_line(NULL)\n1 of 12 tests failed\n\nCommand exited with code 2"}],
                            "structuredContent": {"exit_code": 2, "output": "1 of 12 tests failed"}}},
                {"id": "c3", "name": "grep", "args": {"pattern": "parse_line", "path": "src"},
                 "result": {"content": [{"type": "text", "text": "src/parse.c:40:int parse_line(const char *s) {\nsrc/main.c:12:    parse_line(argv[1]);"}]}},
            ],
        },
        {
            "thinking": ["parse_line does not check for NULL."],
            "tools": [
                {"id": "c4", "name": "edit", "args": {"path": "src/parse.c", "edits": [{"oldText": "if (s[0] == '#')", "newText": "if (s == NULL || s[0] == '#')"}]},
                 "result": {"content": [{"type": "text", "text": "Successfully replaced 1 block(s) in src/parse.c."}], "details": {"diff": "", "patch": PATCH}}},
                {"id": "c5", "name": "read", "args": {"path": "docs/screenshot.png"},
                 "result": {"content": [{"type": "text", "text": "Read image file [image/png]"}, {"type": "image", "data": base64.b64encode(png(160, 90)).decode(), "mimeType": "image/png"}]}},
                {"id": "c6", "name": "read", "args": {"path": "docs/old-notes.md"}, "isError": True,
                 "result": {"content": [{"type": "text", "text": "ENOENT: no such file or directory, open 'docs/old-notes.md'"}]}},
            ],
        },
        {
            "tools": [
                {"id": "c7", "name": "bash", "args": {"command": "make test"}, "durationMs": 3900,
                 "result": {"content": [{"type": "text", "text": "12 of 12 tests passed"}], "structuredContent": {"exit_code": 0, "output": "12 of 12 tests passed"}}},
            ],
        },
        {"text": ["Fixed: `parse_line` now returns 0 for a `NULL` line, ", "so the parser test passes.\n\n", "| tests | before | after |\n| --- | --- | --- |\n| parse | failed | passed |\n"]},
    ],
}

STOPPED = {"delay": 0.01, "messages": [{"text": ["Running the benchmarks."], "tools": [{"id": "s1", "name": "bash", "args": {"command": "make bench"}, "hang": True}]}]}


def main():
    host_bin = os.path.join(ROOT, "target/debug/drovx-agent-host")
    fake = os.path.join(ROOT, "agent-host/tests/fake_pi.py")
    lines = []
    with tempfile.TemporaryDirectory() as dir:
        for n, script in enumerate([SCRIPT, STOPPED]):
            path = os.path.join(dir, f"script{n}.json")
            json.dump(script, open(path, "w"))
        # One host per turn's script; the second turn's actions are renumbered after the first's.
        sock_path = os.path.join(dir, "agents", "x.sock")
        record(host_bin, fake, dir, sock_path, os.path.join(dir, "script0.json"), lines, "t1", "Fix the failing parser test", cancel=False)
        record(host_bin, fake, dir, sock_path, os.path.join(dir, "script1.json"), lines, "t2", "Now run the benchmarks", cancel=True)
        # The folder is a new one each run: the recording names a steady one.
        for line in lines:
            print(json.dumps(line, sort_keys=True).replace(dir, "/home/leo/src/demo"))


def record(host_bin, fake, dir, sock_path, script, lines, turn, text, cancel):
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
        send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"channel": "ahp-root://", "protocolVersions": ["1.1.0"], "clientId": "rec", "initialSubscriptions": []}})
        chat = read()["result"]["_meta"]["drovx/chat"]
        send({"jsonrpc": "2.0", "id": 2, "method": "subscribe", "params": {"channel": chat}})
        sub = read()
        offset = lines[-1]["params"]["serverSeq"] if lines else 0
        if not lines:
            sub["result"]["snapshot"]["resource"] = sub["result"]["snapshot"]["state"]["resource"] = "ahp-chat:/x"
            sub["result"]["snapshot"]["state"]["modifiedAt"] = "2026-12-10T10:00:00Z"
            lines.append(sub)
        started = "2026-12-10T10:00:00Z" if turn == "t1" else "2026-12-10T10:05:00Z"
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
                a["duration"] = 48000 if turn == "t1" else 9000
            if a["type"] == "chat/reasoning" and "duration" in a:
                a["duration"] = 2000
            if a["type"] == "chat/responsePart" and a["part"].get("startedAt"):
                a["part"]["startedAt"] = started
            if a["type"] == "drovx/agent":
                continue
            lines.append(msg)
            if cancel and a["type"] == "chat/toolCallReady":
                send({"jsonrpc": "2.0", "method": "dispatchAction", "params": {"channel": chat, "clientSeq": 2, "action": {"type": "chat/turnCancelled", "turnId": turn, "duration": 0}}})
            if a["type"] in ("chat/turnComplete", "chat/turnCancelled", "chat/error"):
                break
    finally:
        host.kill()
        host.wait()


main()
