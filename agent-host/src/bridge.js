// drovx's bridge into Pi, loaded with `pi --mode rpc -e <this file>` by drovx's agent host
// (pi.rs). It forwards delegate:tasks snapshots over RPC's setStatus, and implements a jump
// in the conversation's tree (the TUI's /tree) through ctx.navigateTree.
//
// `/drovx-tree {"entryId": ID, "summarize": BOOL, "instructions": TEXT}` (the host sends it as a
// `prompt`; it never reaches the model) moves the conversation to entry ID as Pi's /tree does: a
// user message goes back to just before it, and its text is what comes back to the composer.
// `summarize` has the model summarize the branch left, with `instructions` if any. The outcome
// goes to the host as the status `drovx-tree` (an `extension_ui_request` setStatus) before the
// prompt's response: `{"text": TEXT}` once there, `{"cancelled": true}` when an extension
// cancelled it, or `{"error": WHY}`.
//
// `/drovx-reload` (sent the same way) does what the TUI's /reload does: Pi reloads its settings,
// extensions, skills, prompt templates and context files, in the same conversation. The reload
// is the handler's last step (Pi's ctx is stale after it). The reloaded bridge says it is back
// with the status `drovx-reload` (`{"reloaded": true}`) as its session starts again; a reload
// that fails throws, which Pi reports as an `extension_error` of `command:drovx-reload`.

function textOf(content) {
  if (typeof content === "string") return content;
  if (!Array.isArray(content)) return "";
  return content.filter((b) => b && b.type === "text").map((b) => b.text).join("\n");
}

export default function (pi) {
  // The delegate extension's snapshots are independent of the parent turn.
  let parent;
  pi.on("session_start", async (event, ctx) => {
    parent = ctx;
    if (event.reason === "reload") ctx.ui.setStatus("drovx-reload", JSON.stringify({ reloaded: true }));
    // Consume the pin once. Pi's --model would reapply it on every new_session.
    const pin = process.env.DROVX_DEFAULT_MODEL;
    delete process.env.DROVX_DEFAULT_MODEL;
    if (!pin || (event.reason !== "startup" && event.reason !== "new")) return;
    // Neither provider nor ID is slash-free. Never fall back to a different pair with the same spelling.
    const model = ctx.modelRegistry.getAvailable().find((m) => JSON.stringify([m.provider, m.id]) === pin);
    if (!model || !(await pi.setModel(model))) console.error(`drovx: model ${pin} unavailable; keeping Pi's selection`);
  });
  pi.on("session_shutdown", (event, ctx) => {
    parent = undefined;
    // Pi recreates the extension for New conversation. Carry the active model, not the pin.
    if (event.reason === "new" && ctx.model) process.env.DROVX_DEFAULT_MODEL = JSON.stringify([ctx.model.provider, ctx.model.id]);
  });
  pi.events.on("delegate:tasks", (tasks) => {
    if (parent && Array.isArray(tasks)) {
      parent.ui.setStatus("drovx-tasks", JSON.stringify({ parent: parent.sessionManager.getSessionId(), tasks }));
    }
  });

  pi.registerCommand("drovx-tree", {
    description: "drovx: go to a point of the conversation's tree (drovx's chat runs it)",
    handler: async (args, ctx) => {
      let report;
      try {
        const o = JSON.parse(args);
        const entry = ctx.sessionManager.getEntry(o.entryId);
        if (!entry) throw new Error(`No entry ${o.entryId} in this conversation`);
        const options = { summarize: !!o.summarize };
        if (o.summarize && o.instructions) options.customInstructions = o.instructions;
        const r = await ctx.navigateTree(o.entryId, options);
        const user = entry.type === "message" && entry.message.role === "user";
        report = r.cancelled ? { cancelled: true } : { text: user ? textOf(entry.message.content) : "" };
      } catch (e) {
        report = { error: e && e.message ? e.message : String(e) };
      }
      ctx.ui.setStatus("drovx-tree", JSON.stringify(report));
    },
  });

  // Pi owns the credentials. Refresh its model snapshot without replacing an unsaved session.
  pi.registerCommand("drovx-login", {
    description: "drovx: refresh Pi after signing in",
    handler: async (args, ctx) => {
      let ready = false;
      try {
        const provider = JSON.parse(args) ?? ctx.model?.provider;
        await ctx.modelRegistry.refresh({ allowNetwork: false });
        const candidate = ctx.modelRegistry.getAvailable().find((m) => !provider || m.provider === provider);
        // Keep a virtual selection; the login belongs to its physical provider.
        if (candidate) ready = !!ctx.model || await pi.setModel(candidate);
      } finally {
        ctx.ui.setStatus("drovx-login", JSON.stringify({ ready }));
      }
    },
  });

  pi.registerCommand("drovx-reload", {
    description: "drovx: reload Pi's extensions, skills and prompt templates (drovx's chat runs it)",
    handler: async (_args, ctx) => {
      await ctx.reload();
    },
  });
}
