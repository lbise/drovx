#!/usr/bin/env python3
"""A scripted stand-in for `pi --mode rpc` (Pi's RPC records: rpc.md, json.md), for the agent
host's tests. Usage: fake_pi.py SCRIPT.json

SCRIPT: {"reply": ["chunk", ...], "delay": seconds between records, "error": "provider error",
         "messages": [MESSAGE, ...]}.

Each `prompt` plays `messages` (by default one message whose text is `reply`) as Pi does: each
MESSAGE is one assistant message, streamed block by block, then its tool calls run:

    {"thinking": ["chunk", ...], "text": ["chunk", ...],
     "tools": [{"id": "call-1", "name": "bash", "args": {...}, "updates": [PARTIAL, ...],
                "result": {"content": [...], "details": {...}, "structuredContent": {...}},
                "isError": false, "durationMs": 12, "hang": false}]}

`sessionId`: the conversation `get_state` reports; `history`: the messages `get_messages` returns
when started with `--session ID` (Pi's saved messages: user, assistant, toolResult); `commands`:
what `get_commands` lists (Pi's: name, description, source). At start the fake writes its command
line and whether it saw Rex's resume token to `agent.json` in its folder, and each command it
reads to `commands.jsonl` there.

A `prompt` with `streamingBehavior` while a run streams is queued as Pi queues it (`queue_update`):
a steering message is delivered after the current message and its tools (before the next model
call; the run goes on with one more message, "On it.", when the script has none left), a
follow-up once the run has nothing left to do (the script plays again for it); with
`"keepQueue": true` the run ends without its follow-ups, which stay queued (as when one comes in
as the run ends). `clear_queue` empties both queues.

A tool with `hang` runs until an `abort` (then ends as Pi's tools do: an error, "Command
aborted"). `{cwd}` anywhere in SCRIPT is the agent's folder. `error` fails the last message. An `abort` stops the stream and settles as aborted.
Other commands get a success response.
"""
import json
import os
import sys
import threading
import time

# `{cwd}` in the script: the folder the agent runs in.
script = json.loads(open(sys.argv[1]).read().replace("{cwd}", os.getcwd())) if len(sys.argv) > 1 else {}
args = sys.argv[2:]
session = args[args.index("--session") + 1] if "--session" in args else None
with open("agent.json", "w") as f:
    json.dump({"argv": sys.argv[1:], "token": os.environ.get("OSC7577_TOKEN")}, f)
lock = threading.Lock()
abort = threading.Event()
# Pi's queues (texts) and whether a run streams.
steering, follow_ups = [], []
running = threading.Event()


def out(record):
    with lock:
        sys.stdout.write(json.dumps(record) + "\n")
        sys.stdout.flush()


def pause():
    time.sleep(script.get("delay", 0.0))
    return abort.is_set()


def update(event):
    out({"type": "message_update", "assistantMessageEvent": event})


def message(spec, last):
    """Streams one assistant message; returns (final message, aborted)."""
    out({"type": "message_start", "message": {"role": "assistant", "content": [], "stopReason": "pending"}})
    content = []
    aborted = False
    blocks = []
    if "thinking" in spec:
        blocks.append(("thinking", spec["thinking"]))
    if "text" in spec:
        blocks.append(("text", spec["text"]))
    for kind, chunks in blocks:
        i = len(content)
        update({"type": f"{kind}_start", "contentIndex": i})
        sent = ""
        for chunk in chunks:
            if pause():
                aborted = True
                break
            sent += chunk
            update({"type": f"{kind}_delta", "contentIndex": i, "delta": chunk})
        update({"type": f"{kind}_end", "contentIndex": i, "content": sent})
        content.append({"type": kind, kind: sent} if kind == "thinking" else {"type": "text", "text": sent})
        if aborted:
            break
    for tool in spec.get("tools", []) if not aborted else []:
        i = len(content)
        update({"type": "toolcall_start", "contentIndex": i, "id": tool["id"], "toolName": tool["name"]})
        args = json.dumps(tool.get("args", {}))
        for half in (args[: len(args) // 2], args[len(args) // 2 :]):
            update({"type": "toolcall_delta", "contentIndex": i, "delta": half})
        call = {"type": "toolCall", "id": tool["id"], "name": tool["name"], "arguments": tool.get("args", {})}
        update({"type": "toolcall_end", "contentIndex": i, "toolCall": call})
        content.append(call)
    final = {"role": "assistant", "content": content, "stopReason": "toolUse" if spec.get("tools") else "stop"}
    if aborted or abort.is_set():
        final["stopReason"] = "aborted"
        aborted = True
    elif last and script.get("error"):
        final["stopReason"] = "error"
        final["errorMessage"] = script["error"]
    out({"type": "message_end", "message": final})
    return final, aborted


def run_tool(tool):
    """Runs one tool call as Pi's agent loop reports it; returns its result message."""
    name, call_id, args = tool["name"], tool["id"], tool.get("args", {})
    out({"type": "tool_execution_start", "toolCallId": call_id, "toolName": name, "args": args})
    for partial in tool.get("updates", []):
        pause()
        out({"type": "tool_execution_update", "toolCallId": call_id, "toolName": name, "args": args, "partialResult": partial})
    result, is_error = tool.get("result", {"content": [{"type": "text", "text": "ok"}]}), tool.get("isError", False)
    if tool.get("hang"):
        abort.wait(30)
        result, is_error = {"content": [{"type": "text", "text": "Command aborted"}], "details": {}}, True
    end = {"type": "tool_execution_end", "toolCallId": call_id, "toolName": name, "result": result, "isError": is_error}
    if "durationMs" in tool:
        end["durationMs"] = tool["durationMs"]
    out(end)
    message = {"role": "toolResult", "toolCallId": call_id, "toolName": name, "content": result.get("content", []), "isError": is_error, "timestamp": 0}
    out({"type": "message_start", "message": message})
    out({"type": "message_end", "message": message})
    return message


def queue_update():
    out({"type": "queue_update", "steering": list(steering), "followUp": list(follow_ups)})


def deliver(queue):
    """Takes the first message of `queue` as Pi does: the queue shrinks, then the message starts."""
    with lock:
        text = queue.pop(0)
    queue_update()
    user = {"role": "user", "content": [{"type": "text", "text": text}], "timestamp": 0}
    out({"type": "message_start", "message": user})
    out({"type": "message_end", "message": user})


def run(text):
    abort.clear()
    running.set()
    user = {"role": "user", "content": text, "timestamp": 0}
    out({"type": "agent_start"})
    out({"type": "turn_start"})
    out({"type": "message_start", "message": user})
    out({"type": "message_end", "message": user})
    script_messages = script.get("messages") or [{"text": script.get("reply", ["Hello"])}]
    messages = list(script_messages)
    aborted = False
    final = None
    n = 0
    while n < len(messages):
        spec = messages[n]
        if n > 0:
            out({"type": "turn_start"})
        final, aborted = message(spec, n == len(messages) - 1)
        results = [] if aborted else [run_tool(t) for t in spec.get("tools", [])]
        out({"type": "turn_end", "message": final, "toolResults": results})
        if aborted or abort.is_set() or final["stopReason"] == "error":
            aborted = aborted or abort.is_set()
            break
        n += 1
        if steering:
            deliver(steering)
            if n == len(messages):
                messages.append({"text": ["On it."]})
        elif n == len(messages) and follow_ups and not script.get("keepQueue"):
            deliver(follow_ups)
            messages.extend(script_messages)
    running.clear()
    out({"type": "agent_end", "messages": [final], "willRetry": False})
    out({"type": "agent_settled", "aborted": aborted})


DEFAULT_COMMANDS = [
    {"name": "skill:tdd", "description": "Test-driven development", "source": "skill"},
    {"name": "fix-tests", "description": "Fix failing tests", "source": "prompt"},
    {"name": "skill:research", "description": "Research a question", "source": "skill"},
]

for line in sys.stdin:
    command = json.loads(line)
    with open("commands.jsonl", "a") as f:
        f.write(json.dumps(command) + "\n")
    kind = command.get("type")
    reply = {"type": "response", "command": kind, "success": True}
    if "id" in command:
        reply["id"] = command["id"]
    if kind == "prompt" and running.is_set():
        behavior = command.get("streamingBehavior")
        if behavior not in ("steer", "followUp"):
            reply.update(success=False, error="Agent is already processing. Specify streamingBehavior ('steer' or 'followUp') to queue the message.")
            out(reply)
            continue
        with lock:
            (steering if behavior == "steer" else follow_ups).append(command.get("message", ""))
        queue_update()
        reply["data"] = {"disposition": "queued"}
        out(reply)
    elif kind == "prompt":
        reply["data"] = {"disposition": "started"}
        out(reply)
        running.set()
        threading.Thread(target=run, args=(command.get("message", ""),), daemon=True).start()
    elif kind == "clear_queue":
        with lock:
            reply["data"] = {"steering": list(steering), "followUp": list(follow_ups)}
            steering.clear()
            follow_ups.clear()
        queue_update()
        out(reply)
    elif kind == "get_commands":
        reply["data"] = {"commands": script.get("commands", DEFAULT_COMMANDS)}
        out(reply)
    elif kind == "abort":
        abort.set()
        out(reply)
    elif kind == "get_state":
        reply["data"] = {"sessionId": session or script.get("sessionId", "01a26000-0000-7000-8000-000000000000"), "isStreaming": False, "messageCount": 0}
        out(reply)
    elif kind == "get_messages":
        reply["data"] = {"messages": script.get("history", []) if session else []}
        out(reply)
    else:
        out(reply)
