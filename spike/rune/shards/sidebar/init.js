// The sidebar shard: plain JavaScript run by PsychoScript, hot reloaded when this folder changes.
// It can only build UI and see what the host hands it (setPi); it has no file, network or process access.
const ui = require("@rune/ui");

let presses = 0;
let pi = "unknown";

const COLORS = { idle: "#a6e3a1", working: "#f9e2af", asking: "#fab387", compacting: "#89b4fa" };

module.exports = {
    render(view) {
        return ui.col({ w: "full", h: "full", pad: 12, gap: 10, fill: "#181825" }, [
            ui.text("drovx", { size: 18, weight: 600, color: "#cdd6f4" }),
            ui.text("Sidebar shard (init.js)", { size: 12, color: "#9399b2" }),
            ui.row({ gap: 8, align: "center" }, [
                ui.box({ w: 10, h: 10, radius: 5, fill: COLORS[pi] ?? "#6c7086" }),
                ui.text(`Pi: ${pi}`, { color: "#cdd6f4" }),
            ]),
            ui.row(
                { key: "press", px: 10, py: 6, radius: 6, fill: "#313244", hover: "#45475a", onPress() { presses += 1; } },
                [ui.text(`Pressed ${presses} times`, { color: "#cdd6f4" })],
            ),
        ]);
    },
    setPi(status) {
        pi = status;
    },
    saveHotState() {
        return { presses, pi };
    },
    loadHotState(state) {
        presses = state?.presses ?? 0;
        pi = state?.pi ?? "unknown";
    },
};
