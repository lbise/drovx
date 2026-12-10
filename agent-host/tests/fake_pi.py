#!/usr/bin/env python3
"""A scripted stand-in for `pi --mode rpc` (Pi's RPC records: rpc.md, json.md), for the agent
host's tests. Usage: fake_pi.py SCRIPT.json

SCRIPT: {"reply": ["chunk", ...], "delay": seconds between chunks, "error": "provider error"}.
Each `prompt` streams the chunks as one text block of one assistant message, then settles; an
`abort` stops the stream and settles as aborted. Other commands get a success response.
"""
import json
import sys
import threading
import time

script = json.load(open(sys.argv[1])) if len(sys.argv) > 1 else {}
lock = threading.Lock()
abort = threading.Event()


def out(record):
    with lock:
        sys.stdout.write(json.dumps(record) + "\n")
        sys.stdout.flush()


def run(text):
    abort.clear()
    user = {"role": "user", "content": text, "timestamp": 0}
    out({"type": "agent_start"})
    out({"type": "turn_start"})
    out({"type": "message_start", "message": user})
    out({"type": "message_end", "message": user})
    out({"type": "message_start", "message": {"role": "assistant", "content": [], "stopReason": "pending"}})
    out({"type": "message_update", "assistantMessageEvent": {"type": "text_start", "contentIndex": 0}})
    sent = ""
    for chunk in script.get("reply", ["Hello"]):
        if abort.is_set():
            break
        time.sleep(script.get("delay", 0.0))
        if abort.is_set():
            break
        sent += chunk
        out({"type": "message_update", "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": chunk}})
    aborted = abort.is_set()
    out({"type": "message_update", "assistantMessageEvent": {"type": "text_end", "contentIndex": 0, "content": sent}})
    final = {"role": "assistant", "content": [{"type": "text", "text": sent}], "stopReason": "stop"}
    if aborted:
        final["stopReason"] = "aborted"
    elif script.get("error"):
        final["stopReason"] = "error"
        final["errorMessage"] = script["error"]
    out({"type": "message_end", "message": final})
    out({"type": "turn_end", "message": final, "toolResults": []})
    out({"type": "agent_end", "messages": [final], "willRetry": False})
    out({"type": "agent_settled", "aborted": aborted})


for line in sys.stdin:
    command = json.loads(line)
    kind = command.get("type")
    reply = {"type": "response", "command": kind, "success": True}
    if "id" in command:
        reply["id"] = command["id"]
    if kind == "prompt":
        reply["data"] = {"disposition": "started"}
        out(reply)
        threading.Thread(target=run, args=(command.get("message", ""),), daemon=True).start()
    elif kind == "abort":
        abort.set()
        out(reply)
    else:
        out(reply)
