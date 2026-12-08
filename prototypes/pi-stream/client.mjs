// Throwaway terminal client for reader.mjs: prints what Pi does in a Rex block and sends what you type.
//
//   node client.mjs <block-id>              Pi on this machine
//   node client.mjs --ssh <host> <block-id> Pi on <host>: one SSH connection, reader sent inline
//
// Type a line to send it as a prompt. /abort, /quit, or /json {…} for any inbox command.

import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { createInterface } from "node:readline";

const args = process.argv.slice(2);
const host = args[0] === "--ssh" ? args[1] : null;
const blockId = args.at(-1);
if (!blockId || (args[0] === "--ssh" && args.length !== 3)) {
  console.error("usage: node client.mjs [--ssh host] <block-id>");
  process.exit(2);
}

const readerPath = new URL("./reader.mjs", import.meta.url);
// Over SSH the reader travels as base64 in the command line: nothing to install, nothing to quote.
const b64 = readFileSync(readerPath).toString("base64");
const child = host
  ? spawn("ssh", ["-T", host, `node --input-type=module -e "$(echo ${b64} | base64 -d)" -- '${blockId}'`], { stdio: ["pipe", "pipe", "inherit"] })
  : spawn(process.execPath, [readerPath.pathname, blockId], { stdio: ["pipe", "pipe", "inherit"] });

const t0 = Date.now();
const log = (...parts) => console.log(`[${((Date.now() - t0) / 1000).toFixed(1).padStart(5)}s]`, ...parts);
const oneLine = (text, max = 100) => String(text ?? "").replace(/\s+/g, " ").trim().slice(0, max);

let last = {};
let streamed = 0;
function onState({ state, alive }) {
  if (alive !== last.alive) log(alive ? `Pi running (pid ${state.pid})` : "Pi is not running");
  if (state.status !== last.status) log(`status: ${state.status}`);
  if (state.model?.id !== last.model?.id) log(`model: ${state.model?.provider}/${state.model?.id}`);
  if (state.error && state.error !== last.error) log(`error: ${state.error}`);
  if (state.ask && state.ask.id !== last.ask?.id) log(`question: ${state.ask.questions.map((q) => q.question).join(" | ")}`);
  const text = state.stream?.text ?? "";
  if (text.length < streamed) streamed = 0;
  if (text.length > streamed) {
    process.stdout.write(text.slice(streamed));
    streamed = text.length;
  }
  if (!state.stream) streamed = 0;
  const step = state.turn?.steps?.at(-1);
  if (step && step.id !== last.step) log(`step: ${step.name} ${oneLine(step.label, 80)}`);
  last = { ...state, alive, step: step?.id };
}

function onEntry(entry) {
  if (entry.type !== "message") return log(`entry: ${entry.type}`);
  const m = entry.message;
  const text = Array.isArray(m.content) ? m.content.filter((c) => c.type === "text").map((c) => c.text).join(" ") : m.content;
  const tools = Array.isArray(m.content) ? m.content.filter((c) => c.type === "toolCall").map((c) => c.name) : [];
  log(`\n  entry ${m.role}: ${oneLine(text)}${tools.length ? ` [tools: ${tools.join(", ")}]` : ""}`);
}

createInterface({ input: child.stdout }).on("line", (line) => {
  const event = JSON.parse(line);
  if (event.t === "state") onState(event);
  else if (event.t === "session") log(`session: ${event.file}`);
  else if (event.t === "entries") event.entries.forEach(onEntry);
  else if (event.t === "error") log(`reader error: ${event.error}`);
});
child.on("exit", (code) => {
  log(`reader exited (${code})`);
  process.exit(code ?? 1);
});

const write = (command) => child.stdin.write(JSON.stringify(command) + "\n");
createInterface({ input: process.stdin })
  .on("line", (line) => {
    if (line === "/abort") write({ type: "abort" });
    else if (line === "/quit") write({ type: "quit" });
    else if (line.startsWith("/json ")) child.stdin.write(line.slice(6) + "\n");
    else if (line.trim()) write({ type: "prompt", text: line });
  })
  .on("close", () => child.stdin.end());
