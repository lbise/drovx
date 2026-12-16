// Real Pi, deterministic model. No credentials, requests or model-chosen commands.
import { fauxProvider, fauxAssistantMessage as say, fauxToolCall as call, fauxText } from "@earendil-works/pi-ai";

export default function (pi) {
  const faux = fauxProvider({ provider: "faux", models: [{ id: "m" }] });
  const child = (prompt, background) => call("delegate", {
    title: "Inspect file", prompt, subagent_type: "general", run_in_background: background,
  });
  let first = true;
  async function answer(ctx) {
    const prompt = JSON.stringify(ctx.messages.find((m) => m.role === "user").content);
    if (prompt.includes("child-")) {
      if (!ctx.messages.some((m) => m.role === "toolResult")) {
        return say([fauxText("Looking now"), call("read", { path: "script.json" })], { stopReason: "toolUse" });
      }
      await new Promise((resolve) => setTimeout(resolve, prompt.includes("slow") ? 1800 : 150));
      return say("Read it");
    }
    if (!first) return say("Acknowledged");
    first = false;
    return say([child("child-slow", true), child("child-fast", true), child("child-foreground", false)], { stopReason: "toolUse" });
  }
  faux.setResponses(Array(32).fill(answer));
  pi.registerProvider(faux.provider);
}
