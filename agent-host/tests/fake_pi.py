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
what `get_commands` lists (Pi's: name, description, source). `models`: what
`get_available_models` lists (Pi's model objects, each with the `levels` its thinking supports),
`model` ("provider/id") and `thinkingLevel` the agent starts on; `noKey`: providers `set_model`
fails for (no API key). `set_model` clamps the thinking level to the new model's levels as Pi
does, and a level that changes is reported (`thinking_level_changed`). At start the fake writes its command
line and whether it saw Rex's resume token to `agent.json` in its folder, and each command it
reads to `commands.jsonl` there.

A `prompt` with `streamingBehavior` while a run streams is queued as Pi queues it (`queue_update`):
a steering message is delivered after the current message and its tools (before the next model
call; the run goes on with one more message, "On it.", when the script has none left), a
follow-up once the run has nothing left to do (the script plays again for it); with
`"keepQueue": true` the run ends without its follow-ups, which stay queued (as when one comes in
as the run ends). `clear_queue` empties both queues.

`crashOn`: the agent dies (exit 134, a last word on stderr) at that prompt of its first run (a
`crashed` file in its folder says it did; a later run does not).

A tool with `hang` runs until an `abort` (then ends as Pi's tools do: an error, "Command
aborted"). `{cwd}` anywhere in SCRIPT is the agent's folder. `error` fails the last message. An `abort` stops the stream and settles as aborted.
Other commands get a success response.

Conversations: the fake keeps the current conversation's messages (each with an entry ID; `history`
when started with `--session`, then each run's user message and last answer). `sessionDir`: the
folder its conversation files are in (`get_state`'s `sessionFile`; none without it).
`new_session` starts an empty one; `switch_session` loads a Pi session file (its message
entries); `get_fork_messages` lists the user messages; `fork` starts a new conversation with the
messages before the one forked from and answers its text. `compact` reports `compaction_start`,
waits `compactDelay` seconds, then `compaction_end` and its answer: `compact` (the result: summary,
tokensBefore, estimatedTokensAfter; the summary names the instructions) or, with `compactError`,
a failure. `cancelSwitch`: an extension cancels new_session, switch_session and fork.

The tree: each entry has a parent (the entry before it when it was written) and the conversation
is on a leaf; `get_messages`, `get_fork_messages` and `fork` read the branch from the root to the
leaf, `get_tree` every entry (Pi's nodes; each entry's timestamp says in which order it was
written). drovx's bridge extension is loaded (`get_commands` lists `drovx-tree`; `noBridge`: it is
not): `/drovx-tree {"entryId", "summarize", "instructions"}` as a `prompt` moves the leaf as Pi's
navigateTree does (a user message: to its parent; with `summarize`, a `branchSummary` entry there
whose summary names the instructions), reports as the bridge does (a `setStatus` of `drovx-tree`:
the message's text, or `treeError`'s error, or cancelled with `cancelTree`) after `treeDelay`
seconds, then answers `handled`. `/drovx-reload` (also listed) reloads after `reloadDelay`
seconds: `get_commands` then lists `reloadCommands` (when given) in place of `commands`, and the
reloaded bridge reports a `setStatus` of `drovx-reload`; with `reloadError`, Pi's
`extension_error` for the command instead (`reloadSilent`: neither). Then it answers `handled`.

Dialogs (Pi's RPC extension UI, rpc-extension-ui.md): a tool with `"dialogs": [DIALOG, ...]` asks
each in turn (`extension_ui_request`, DIALOG its fields: `method`, `title`, `options`, `message`,
`placeholder`, `prefill`, `timeout`) and waits for its `extension_ui_response` (Pi's default on
`timeout` or an abort); its result's text is the answers as JSON: the value, `confirmed`, or null
when cancelled. A tool named `ask_user` asks its `args` questions as herdr-chat's ask_user does
in RPC mode (ask.ts `askInTui`: each question a `select` of its option rows, a row to write your
own words (an `input`) and, for several choices or with words, a Done row); its result's text is
the answer as JSON (one `{selected, text}` per question, or null when dismissed), also its
`details.answers`.
"""
import itertools
import json
import os
import sys
import threading
import time

# `{cwd}` in the script: the folder the agent runs in.
script = json.loads(open(sys.argv[1]).read().replace("{cwd}", os.getcwd())) if len(sys.argv) > 1 else {}
args = sys.argv[2:]
if args[:2] == ["auth", "login"]:
    with open("login.json", "w") as f:
        json.dump(args, f)
    print("fake-terminal-only")
    sys.exit(1 if os.path.exists("cancel-login") else 0)
session = args[args.index("--session") + 1] if "--session" in args else None
if script.get("exitWithoutLogin") and not os.path.exists("login.json"):
    prefix = "Could not restore model anthropic/sonnet. " if session else ""
    sys.exit(prefix + "No models available. Use /login to log into a provider via OAuth or API key. See:\n  docs/providers.md\n  docs/models.md")
# agent_seen treats the file's existence as readiness. Publish only after close.
with open("agent.json.tmp", "w") as f:
    json.dump({"argv": sys.argv[1:], "token": os.environ.get("OSC7577_TOKEN"), "pin": os.environ.get("DROVX_DEFAULT_MODEL")}, f)
os.replace("agent.json.tmp", "agent.json")
lock = threading.Lock()
abort = threading.Event()
# Dialogs waiting for the client's answer: request ID -> [answered, the response].
dialogs = {}
dialog_ids = itertools.count(1)
# Pi's queues (texts) and whether a run streams.
steering, follow_ups = [], []
running = threading.Event()
# The current conversation: its ID, and its messages as [entry ID, message].
ids = itertools.count(1)
conversation = {"id": session or script.get("sessionId", "01a26000-0000-7000-8000-000000000000"), "entries": [], "parents": {}, "leaf": None}


def reset(entries):
    """The conversation becomes `entries` ([entry ID, message]), each after the one before."""
    conversation["entries"] = list(entries)
    conversation["parents"] = {}
    parent = None
    for i, _ in entries:
        conversation["parents"][i] = parent
        parent = i
    conversation["leaf"] = parent


reset([[f"h{n}", m] for n, m in enumerate(script.get("history", []))] if session else [])


def remember(message):
    with lock:
        i = f"e{next(ids)}"
        conversation["entries"].append([i, message])
        conversation["parents"][i] = conversation["leaf"]
        conversation["leaf"] = i


def path():
    """The entries from the root to the leaf: the branch the conversation is on."""
    by_id = dict((i, m) for i, m in conversation["entries"])
    out, at = [], conversation["leaf"]
    while at is not None:
        out.append([at, by_id[at]])
        at = conversation["parents"][at]
    return out[::-1]


def tree():
    """Pi's get_tree: every entry as a node with its children, in the order they were written."""
    order = {i: n for n, (i, _) in enumerate(conversation["entries"])}

    def node(i, m):
        n = order[i]
        entry = {"type": "message", "id": i, "parentId": conversation["parents"][i], "timestamp": f"2026-12-12T10:{n // 60:02}:{n % 60:02}.000Z", "message": m}
        return {"entry": entry, "children": [node(c, cm) for c, cm in conversation["entries"] if conversation["parents"][c] == i]}

    return [node(i, m) for i, m in conversation["entries"] if conversation["parents"][i] is None]


def jump(args):
    """The bridge's /drovx-tree: what it reports."""
    time.sleep(script.get("treeDelay", 0.0))
    if script.get("treeError"):
        return {"error": script["treeError"]}
    if script.get("cancelTree"):
        return {"cancelled": True}
    target = next((m for i, m in conversation["entries"] if i == args.get("entryId")), None)
    if target is None:
        return {"error": f"No entry {args.get('entryId')} in this conversation"}
    user = target.get("role") == "user"
    leaf = conversation["parents"][args["entryId"]] if user else args["entryId"]
    with lock:
        conversation["leaf"] = leaf
    if args.get("summarize"):
        remember({"role": "branchSummary", "summary": f"Branch summary. Instructions: {args.get('instructions', 'none')}", "fromId": "x", "timestamp": 0})
    return {"text": text_of(target) if user else ""}


def text_of(message):
    content = message.get("content", "")
    return content if isinstance(content, str) else "\n".join(b.get("text", "") for b in content if b.get("type") == "text")


def session_file():
    folder = script.get("sessionDir")
    return f"{folder}/2026-12-12T10-00-00-000Z_{conversation['id']}.jsonl" if folder else None


def compact(command):
    """Pi's manual compaction: its events, then its answer."""
    reply = {"type": "response", "command": "compact", "success": True, "id": command.get("id")}
    out({"type": "compaction_start", "reason": "manual"})
    time.sleep(script.get("compactDelay", 0.0))
    if script.get("compactError"):
        out({"type": "compaction_end", "reason": "manual", "aborted": False, "willRetry": False, "errorMessage": script["compactError"]})
        reply.update(success=False, error=script["compactError"])
    else:
        result = dict(script.get("compact", {"tokensBefore": 150000, "estimatedTokensAfter": 32000}))
        result.setdefault("summary", f"Summary. Instructions: {command.get('customInstructions', 'none')}")
        result.setdefault("firstKeptEntryId", "e1")
        out({"type": "compaction_end", "reason": "manual", "result": result, "aborted": False, "willRetry": False})
        reply["data"] = result
    out(reply)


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
    if "usage" in spec:
        # What the message used, as Pi reports it (with its cost), and who answered.
        final["usage"] = spec["usage"]
        final["provider"], final["model"] = script.get("model", "anthropic/claude-sonnet-4").split("/", 1)
    if "physicalProvider" in script:
        final["provider"] = script["physicalProvider"]
    out({"type": "message_end", "message": final})
    return final, aborted


def dialog(method, **fields):
    """One extension dialog as Pi's RPC mode asks it: the client's response, or None when it
    cancelled, the timeout passed or the run was aborted (Pi then resolves on its own, silently)."""
    id = f"ui-{next(dialog_ids)}"
    waiting = dialogs[id] = [threading.Event(), None]
    out({"type": "extension_ui_request", "id": id, "method": method, **{k: v for k, v in fields.items() if v is not None}})
    end = time.time() + fields["timeout"] / 1000 if fields.get("timeout") else None
    while not waiting[0].wait(0.02):
        if abort.is_set() or (end and time.time() > end):
            dialogs.pop(id, None)
            return None
    response = dialogs.pop(id)[1]
    return None if response.get("cancelled") else response


def answer_of(method, response):
    """What the extension gets from a dialog: the value, confirmed, or None."""
    if response is None:
        return False if method == "confirm" else None
    return response.get("confirmed", False) if method == "confirm" else response.get("value")


WRITE = "✎ Write your own answer, or a comment on your choice"


def option_row(option, mark):
    tag = " (recommended)" if option.get("recommended") else ""
    return f"{mark}{option['label']}{tag}" + (f" — {option['description']}" if option.get("description") else "")


def ask_one(title, q):
    """One question, as herdr-chat's ask.ts `askOne` asks it with Pi's select and input."""
    chosen, text, multi = set(), "", q.get("multi", False)
    while not abort.is_set():
        rows = [option_row(o, (("[x] " if o["label"] in chosen else "[ ] ") if multi else "")) for o in q["options"]]
        write = f"✎ Your words: {text}" if text else WRITE
        done = f"Done ({len(chosen)} selected{' + your words' if text else ''})" if multi else "Send your words as the answer"
        listed = rows + [write] + ([done] if multi or text else [])
        picked = answer_of("select", dialog("select", title=title, options=listed))
        if picked is None:
            return None
        if picked == done and done in listed:
            return {"selected": [o["label"] for o in q["options"] if o["label"] in chosen], "text": text}
        if picked == write:
            typed = answer_of("input", dialog("input", title=title, placeholder=text or "Your answer, or a comment to send with your choice"))
            if typed is not None:
                text = typed.strip()
            continue
        if picked not in rows:
            return None
        label = q["options"][rows.index(picked)]["label"]
        if not multi:
            return {"selected": [label], "text": text}
        chosen ^= {label}
    return None


def ask_user(args):
    """ask.ts `askInTui`: the questions one after the other; None when one is dismissed."""
    questions = args.get("questions", [])
    replies = []
    for i, q in enumerate(questions):
        count = f"({i + 1}/{len(questions)}) " if len(questions) > 1 else ""
        reply = ask_one(f"{count}{q['question']}" + (f"\n\n{q['context']}" if q.get("context") else ""), q)
        if reply is None:
            return None
        replies.append(reply)
    return replies


def run_tool(tool):
    """Runs one tool call as Pi's agent loop reports it; returns its result message."""
    name, call_id, args = tool["name"], tool["id"], tool.get("args", {})
    out({"type": "tool_execution_start", "toolCallId": call_id, "toolName": name, "args": args})
    for partial in tool.get("updates", []):
        pause()
        out({"type": "tool_execution_update", "toolCallId": call_id, "toolName": name, "args": args, "partialResult": partial})
    result, is_error = tool.get("result", {"content": [{"type": "text", "text": "ok"}]}), tool.get("isError", False)
    if "dialogs" in tool:
        answers = []
        for d in tool["dialogs"]:
            fields = {k: v for k, v in d.items() if k != "method"}
            answers.append(answer_of(d["method"], dialog(d["method"], **fields)))
        result = {"content": [{"type": "text", "text": json.dumps(answers)}]}
    if name == "ask_user":
        answer = ask_user(args)
        result = {"content": [{"type": "text", "text": json.dumps(answer)}], "details": {"answers": answer}}
    if tool.get("hang"):
        abort.wait(30)
        result, is_error = {"content": [{"type": "text", "text": "Command aborted"}], "details": {}}, True
    end = {"type": "tool_execution_end", "toolCallId": call_id, "toolName": name, "result": result, "isError": is_error}
    if "durationMs" in tool:
        end["durationMs"] = tool["durationMs"]
    out(end)
    message = {"role": "toolResult", "toolCallId": call_id, "toolName": name, "content": result.get("content", []), "details": result.get("details"), "isError": is_error, "timestamp": 0}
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
    remember(user)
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
    if final:
        remember(final)
    running.clear()
    out({"type": "agent_end", "messages": [final], "willRetry": False})
    if error := script.get("autoCompactError"):
        out({"type": "compaction_start", "reason": "threshold"})
        out({"type": "compaction_end", "reason": "threshold", "aborted": False, "willRetry": False, "errorMessage": error})
    out({"type": "agent_settled", "aborted": aborted})
    for tasks in script.get("tasks", []):
        out({"type": "extension_ui_request", "method": "setStatus", "statusKey": "drovx-tasks",
             "statusText": json.dumps({"parent": conversation["id"], "tasks": tasks})})
    if completion := script.get("completion"):
        out({"type": "agent_start"})
        out({"type": "turn_start"})
        out({"type": "message_start", "message": completion})
        out({"type": "message_end", "message": completion})
        final, _ = message({"text": ["Here is the overview."]}, True)
        out({"type": "turn_end", "message": final, "toolResults": []})
        out({"type": "agent_end", "messages": [final], "willRetry": False})
        out({"type": "agent_settled", "aborted": False})


ALL_LEVELS = ["off", "minimal", "low", "medium", "high", "xhigh", "max"]
DEFAULT_MODELS = [
    {"provider": "anthropic", "id": "claude-sonnet-4", "name": "Claude Sonnet 4", "reasoning": True, "input": ["text", "image"],
     "contextWindow": 200000, "maxTokens": 64000, "levels": ["off", "minimal", "low", "medium", "high"]},
]
models = script.get("models", DEFAULT_MODELS)
current = {"model": script.get("model", f"{models[0]['provider']}/{models[0]['id']}"), "level": script.get("thinkingLevel", "medium")}


def find_model(key):
    return next((m for m in models if f"{m['provider']}/{m['id']}" == key), None)


def set_level(level):
    """Pi's setThinkingLevel: clamped to the model's levels (the nearest above, else below)."""
    levels = find_model(current["model"])["levels"]
    if level not in levels:
        at = ALL_LEVELS.index(level) if level in ALL_LEVELS else 0
        above = [l for l in ALL_LEVELS[at:] if l in levels]
        below = [l for l in reversed(ALL_LEVELS[:at]) if l in levels]
        level = (above or below or ["off"])[0]
    if level != current["level"]:
        current["level"] = level
        out({"type": "thinking_level_changed", "level": level})


DEFAULT_COMMANDS = [
    {"name": "skill:tdd", "description": "Test-driven development", "source": "skill"},
    {"name": "fix-tests", "description": "Fix failing tests", "source": "prompt"},
    {"name": "skill:research", "description": "Research a question", "source": "skill"},
]

prompts = 0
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
    elif kind == "prompt" and command.get("message", "").startswith("/drovx-tree ") and not script.get("noBridge"):
        said = jump(json.loads(command["message"].split(" ", 1)[1]))
        out({"type": "extension_ui_request", "id": f"ui-{next(dialog_ids)}", "method": "setStatus", "statusKey": "drovx-tree", "statusText": json.dumps(said)})
        reply["data"] = {"disposition": "handled"}
        out(reply)
    elif kind == "prompt" and command.get("message", "").startswith("/drovx-login") and not script.get("noBridge"):
        ready = os.path.exists("login.json") and not os.path.exists("cancel-login")
        if "physicalProvider" in script:
            provider = script.get("loginProvider", script["physicalProvider"])
            ready = ready and command["message"] == "/drovx-login " + json.dumps(provider)
        if ready:
            script.pop("error", None)
            script.pop("promptError", None)
            script.pop("loggedOut", None)
        out({"type": "extension_ui_request", "method": "setStatus", "statusKey": "drovx-login", "statusText": json.dumps({"ready": ready})})
        reply["data"] = {"disposition": "handled"}
        out(reply)
    elif kind == "prompt" and command.get("message", "") == "/drovx-reload" and not script.get("noBridge"):
        time.sleep(script.get("reloadDelay", 0.0))
        if script.get("reloadError"):
            out({"type": "extension_error", "extensionPath": "command:drovx-reload", "event": "command", "error": script["reloadError"]})
        elif not script.get("reloadSilent"):
            if "reloadCommands" in script:
                script["commands"] = script["reloadCommands"]
            out({"type": "extension_ui_request", "id": f"ui-{next(dialog_ids)}", "method": "setStatus", "statusKey": "drovx-reload", "statusText": json.dumps({"reloaded": True})})
        reply["data"] = {"disposition": "handled"}
        out(reply)
    elif kind == "prompt" and script.get("promptError"):
        reply.update(success=False, error=script["promptError"])
        out(reply)
    elif kind == "prompt":
        prompts += 1
        if prompts == script.get("crashOn") and not os.path.exists("crashed"):
            open("crashed", "w").close()
            sys.stderr.write("FATAL ERROR: JavaScript heap out of memory\n")
            sys.stderr.flush()
            os._exit(134)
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
        bridge = [] if script.get("noBridge") else [{"name": "drovx-login", "source": "extension"}, {"name": "drovx-tree", "description": "drovx: go to a point of the conversation's tree", "source": "extension"},
                                                   {"name": "drovx-reload", "description": "drovx: reload Pi's resources", "source": "extension"}]
        reply["data"] = {"commands": script.get("commands", DEFAULT_COMMANDS) + bridge}
        out(reply)
    elif kind == "abort":
        abort.set()
        out(reply)
    elif kind == "get_state":
        reply["data"] = {"sessionId": conversation["id"], "isStreaming": False, "messageCount": len(path()),
                         "model": None if script.get("loggedOut") else find_model(current["model"]), "thinkingLevel": current["level"]}
        if session_file():
            reply["data"]["sessionFile"] = session_file()
        out(reply)
    elif kind == "get_session_stats":
        model = find_model(current["model"])
        reply["data"] = {"tokens": {"total": 999999}, "contextUsage": {
            "tokens": script.get("contextTokens"), "contextWindow": model.get("contextWindow") if model else None}}
        out(reply)
    elif kind == "get_available_models":
        reply["data"] = {"models": [] if script.get("loggedOut") else models}
        out(reply)
    elif kind == "get_available_thinking_levels":
        reply["data"] = {"levels": find_model(current["model"])["levels"]}
        out(reply)
    elif kind == "set_model":
        key = f"{command.get('provider')}/{command.get('modelId')}"
        model = find_model(key)
        if model is None:
            reply.update(success=False, error=f"Model not found: {key}")
        elif model["provider"] in script.get("noKey", []):
            reply.update(success=False, error=f"No API key for {key}")
        else:
            current["model"] = key
            set_level(current["level"])
            reply["data"] = model
        out(reply)
    elif kind == "set_thinking_level":
        set_level(command.get("level", "off"))
        out(reply)
    elif kind == "get_tree":
        reply["data"] = {"tree": tree(), "leafId": conversation["leaf"]}
        out(reply)
    elif kind == "get_messages":
        reply["data"] = {"messages": [m for _, m in path()]}
        out(reply)
    elif kind in ("new_session", "switch_session", "fork") and script.get("cancelSwitch"):
        reply["data"] = {"cancelled": True}
        out(reply)
    elif kind == "new_session":
        conversation.update(id=f"01a26000-0000-7000-8000-{next(ids):012d}")
        reset([])
        reply["data"] = {"cancelled": False}
        out(reply)
    elif kind == "switch_session":
        try:
            lines = [json.loads(l) for l in open(command["sessionPath"]) if l.strip()]
            conversation.update(id=lines[0]["id"])
            reset([[e["id"], e["message"]] for e in lines[1:] if e.get("type") == "message"])
            reply["data"] = {"cancelled": False}
        except OSError as e:
            reply.update(success=False, error=f"Cannot open session: {e}")
        out(reply)
    elif kind == "get_fork_messages":
        reply["data"] = {"messages": [{"entryId": i, "text": text_of(m)} for i, m in path() if m.get("role") == "user"]}
        out(reply)
    elif kind == "fork":
        branch = path()
        at = next((n for n, (i, _) in enumerate(branch) if i == command.get("entryId")), None)
        if at is None:
            reply.update(success=False, error="Invalid entry ID for forking")
        else:
            reply["data"] = {"text": text_of(branch[at][1]), "cancelled": False}
            conversation.update(id=f"01a26000-0000-7000-8000-{next(ids):012d}")
            reset(branch[:at])
        out(reply)
    elif kind == "compact":
        threading.Thread(target=compact, args=(command,), daemon=True).start()
    elif kind == "extension_ui_response":
        # No response: the dialog waiting on it (if any: Pi ignores one it no longer waits for) goes on.
        waiting = dialogs.get(command.get("id"))
        if waiting:
            waiting[1] = command
            waiting[0].set()
    else:
        out(reply)
