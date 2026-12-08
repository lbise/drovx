// Runs on the agent's machine, next to Pi. Streams one Rex block's herdr-chat state to stdout and
// writes the commands read from stdin into its inbox. Protocol: docs/herdr-chat.md in leo_dotfiles.
//
//   node reader.mjs <block-id>
//
// stdout, one JSON object per line:
//   { "t": "state", "state": {...}, "alive": true }   state.json changed, or Pi's process started or ended
//   { "t": "session", "file": "/…/x.jsonl" }          the session file changed (new, resume); entries restart
//   { "t": "entries", "entries": [ {...} ] }           entries appended to the session file
//   { "t": "error", "error": "…" }
// stdin, one inbox command per line (for example {"type":"prompt","text":"hi"}). EOF ends the reader.
//
// No dependencies: it is sent over SSH as the argument of `node -e`, see client.mjs.

import { closeSync, fstatSync, mkdirSync, openSync, readFileSync, readSync, renameSync, watch, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";

const blockId = process.argv.at(-1) ?? "";
const name = blockId.replace(":", "-");
const out = (event) => process.stdout.write(JSON.stringify(event) + "\n");
process.stdout.on("error", () => process.exit(0)); // the client went away (SSH dropped)
if (!/^block-[\w-]+$/.test(name)) {
  out({ t: "error", error: `not a Rex block id: ${blockId}` });
  process.exit(2);
}
const dir = join(process.env.XDG_STATE_HOME || join(homedir(), ".local", "state"), "herdr-chat", name);

let lastText = "";
let lastAlive;
let file = null;
let offset = 0;
let partial = Buffer.alloc(0);

const alive = (pid) => {
  try {
    process.kill(pid, 0);
    return true;
  } catch (err) {
    return err.code === "EPERM";
  }
};

function readState() {
  let text;
  try {
    text = readFileSync(join(dir, "state.json"), "utf8");
  } catch {
    return; // Pi has not started in this block yet
  }
  let state;
  try {
    state = JSON.parse(text);
  } catch {
    return;
  }
  const isAlive = alive(state.pid);
  if (text !== lastText || isAlive !== lastAlive) out({ t: "state", state, alive: isAlive });
  lastText = text;
  lastAlive = isAlive;
  if (state.sessionFile !== file) {
    file = state.sessionFile;
    offset = 0;
    partial = Buffer.alloc(0);
    out({ t: "session", file });
  }
  readEntries();
}

/** Sends what Pi appended since the last read. Pi writes whole lines, but a read can land mid-line. */
function readEntries() {
  if (!file) return;
  let fd;
  try {
    fd = openSync(file, "r");
  } catch {
    return; // Pi creates the file with the first message
  }
  try {
    const size = fstatSync(fd).size;
    if (size < offset) {
      offset = 0;
      partial = Buffer.alloc(0);
    }
    if (size === offset) return;
    const chunk = Buffer.alloc(size - offset);
    readSync(fd, chunk, 0, chunk.length, offset);
    offset = size;
    const bytes = Buffer.concat([partial, chunk]);
    const end = bytes.lastIndexOf(0x0a) + 1;
    partial = bytes.subarray(end);
    const entries = [];
    for (const line of bytes.subarray(0, end).toString("utf8").split("\n")) {
      if (!line) continue;
      try {
        entries.push(JSON.parse(line));
      } catch {
        out({ t: "error", error: "unreadable session line" });
      }
    }
    if (entries.length) out({ t: "entries", entries });
  } finally {
    closeSync(fd);
  }
}

let seq = 0;
function send(line) {
  if (!line.trim()) return;
  try {
    JSON.parse(line);
  } catch {
    out({ t: "error", error: `not JSON: ${line.slice(0, 80)}` });
    return;
  }
  const inbox = join(dir, "inbox");
  mkdirSync(inbox, { recursive: true, mode: 0o700 });
  const tmp = join(inbox, `.reader-${process.pid}`); // not *.json: the extension skips it
  writeFileSync(tmp, line);
  renameSync(tmp, join(inbox, `${Date.now()}-r${process.pid}-${seq++}.json`));
}

// The watch reacts at once; the tick covers a block whose folder does not exist yet, a failed watch,
// and Pi's process ending (nothing is written then).
let watcher;
function ensureWatch() {
  if (watcher) return;
  try {
    watcher = watch(dir, () => readState());
    watcher.on("error", () => (watcher = undefined));
  } catch {
    // the folder is not there yet
  }
}
setInterval(() => {
  ensureWatch();
  readState();
}, 1000);
ensureWatch();
readState();

createInterface({ input: process.stdin }).on("line", send).on("close", () => process.exit(0));
