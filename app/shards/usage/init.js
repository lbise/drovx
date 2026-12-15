// Account limits, not estimates from conversation tokens. The workspace footer reads the
// same snapshots; neither view starts its own polling timer.
const ui = require("@rune/ui");
const kit = require("@drovx/kit");
const app = require("@drovx/app");
const host = require("@drovx/host");

const names = { anthropic: "Anthropic", "openai-codex": "OpenAI Codex", "github-copilot": "GitHub Copilot" };
const flex = { grow: 1, minW: 0, truncate: true };
const note = (words, color) => kit.meta(words, { w: "full", wrap: true, noWrap: false, color: color || "muted" });

function amount(n, money) {
  const parts = (money ? n.toFixed(2) : String(Number(n.toFixed(6)))).split(".");
  parts[0] = parts[0].replace(/\B(?=(\d{3})+(?!\d))/g, ",");
  return parts.join(".");
}

function resetText(at) {
  const minutes = Math.ceil((at - Date.now()) / 60000);
  if (minutes <= 0) return "Awaiting reset update";
  const h = Math.floor(minutes / 60);
  if (h >= 24) return `Resets in ${Math.floor(h / 24)}d ${h % 24}h`;
  return `Resets in ${h ? h + "h " : ""}${minutes % 60}m`;
}

function counts(w) {
  if (w.used == null) return w.remaining == null ? null : `${amount(w.remaining)} remaining`;
  const format = n => w.currency === "USD" ? "$" + amount(n, true) : amount(n);
  const pair = format(w.used) + (w.limit == null ? "" : " / " + format(w.limit));
  return pair + (w.currency && w.currency !== "USD" ? " " + w.currency : "");
}

// Use the actual window duration for the elapsed-time tick. Copilot resets monthly in UTC.
function elapsed(w) {
  if (!w.reset) return null;
  let start;
  if (w.minutes) start = w.reset - w.minutes * 60000;
  else if (w.label === "Monthly" || w.label === "Local cap") {
    const d = new Date(w.reset);
    start = d.setUTCMonth(d.getUTCMonth() - 1);
  } else return null;
  const fraction = (Date.now() - start) / (w.reset - start);
  return fraction > 0 && fraction < 1 ? fraction : null;
}

function meter(w, stale) {
  const pct = w.percent;
  const tone = stale ? "muted" : pct >= 95 ? "danger" : pct >= 80 ? "warning" : "blue";
  const pace = elapsed(w);
  const figures = counts(w);
  return ui.col({ w: "full", key: w.label, gap: 5 }, [
    ui.row({ w: "full", gap: 8, align: "center" }, [
      kit.body(w.label, flex),
      figures && kit.meta(figures, { shrink: true, minW: 0, truncate: true, help: figures }),
      pct != null && kit.body(`${Number(pct.toFixed(2))}%`, { weight: "medium", tabular: true, color: pct >= 80 ? tone : "text" }),
    ]),
    pct != null && ui.box({ w: "full", h: 6, fill: "border", radius: 3 }, [
      pct > 0 && ui.box({ w: `${Math.min(100, pct)}%`, h: "full", radius: 3, fill: tone }, []),
      pace != null && ui.row({ pin: { left: 0, right: 0, top: -2 }, h: 10, help: `${Math.round(pace * 100)}% of the period elapsed` }, [
        ui.box({ w: `${pace * 100}%` }, []), ui.box({ w: 2, h: 10, fill: "text", radius: 1 }, []),
      ]),
    ]),
    w.reset && ui.row({ w: "full", gap: 8, wrap: true }, [
      kit.meta(resetText(w.reset), { help: new Date(w.reset).toString() }),
      ui.spacer(),
      w.remaining != null && w.used != null && kit.meta(`${amount(w.remaining)} remaining`),
    ]),
  ]);
}

function provider(p, index) {
  const name = names[p.id] || p.name;
  const stale = !!p.error && !!p.at;
  return ui.col({ key: p.id, w: "full", gap: 12 }, [
    index > 0 && kit.rule(),
    ui.row({ w: "full", gap: 6, align: "center" }, [
      kit.title(name, flex),
      p.plan && kit.meta(p.plan.replace(/_/g, " "), { truncate: true, maxW: 110, shrink: true, help: p.plan }),
      p.link && kit.iconButton("arrow-square-out", () => host.open(p.link), { key: "open", help: `Open ${name} usage` }),
      (p.loading || p.at || p.error) && kit.iconButton("arrow-clockwise", () => app.refreshUsage(p.id), { key: "refresh", busy: p.loading, help: `Refresh ${name}` }),
    ]),
    p.error && note((stale ? `Last known usage ${kit.ago(p.at)} · ` : "") + p.error, "warning"),
    p.loading && !p.at && kit.skeleton(2, 18),
    ...p.windows.map(w => meter(w, stale)),
    p.note && note(p.note),
    p.at && !stale && kit.meta(`Updated ${kit.ago(p.at)}`, { help: new Date(p.at).toString() }),
  ]);
}

module.exports = {
  render() {
    const data = app.usage();
    const rows = data ? data.providers : [];
    const loading = !data || rows.some(p => p.loading);
    const reload = () => app.refreshUsage();
    const actions = [kit.iconButton("arrow-clockwise", reload, { key: "reload", help: "Refresh usage", busy: loading })];
    let content;
    if (!data) content = kit.skeleton(3);
    else if (data.error) content = kit.failure("Could not load usage", data.error, reload);
    else if (!rows.length) content = kit.empty("No subscriptions found", "Sign in to a supported provider in Pi, then refresh.");
    else content = ui.col({ w: "full", maxW: 720, gap: 16 }, [
      ...rows.map(provider),
      rows.some(p => p.windows.some(w => elapsed(w) != null)) && note("The tick marks how much of the period has passed."),
    ]);
    return kit.panel({ title: "Usage", status: { text: "Local accounts" }, actions }, [content]);
  },
};
