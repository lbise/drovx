//! The bar on top of the window: drovx's name, the workspace's tabs (the `tabs` shard) and the
//! settings button; where the window is
//! borderless (WSLg, see `main`), also the window's frame: it moves the window (a double click
//! maximizes), minimize / maximize / close buttons, and resize edges.

use rune::{Color, Cx, El, ResizeEdge, Tx, col, el, row, text};

use crate::State;

pub const TITLE_H: f32 = 34.;
const BUTTON_W: f32 = 46.;
const EDGE: f32 = 5.;

pub fn wrap(body: El, s: &State, own_frame: bool, cx: &mut Cx<State>) -> El {
    let maximized = cx.is_maximized();
    let mut window = col()
        .w_full()
        .h_full()
        .fill(s.theme().c("canvas"))
        .child(bar(s, own_frame, maximized, cx))
        .child(col().w_full().grow(1.).min_h(0.).child(body));
    if let Some((message, _)) = &s.copy_toast {
        let t = s.theme();
        window = window.child(
            el().key("copy-toast").pin(Some(12.), None, Some(12.), Some(16.)).center().inert().child(
                el().max_w(420.).px(12.).py(8.).radius(6.).fill(t.c("raised")).border(1., t.c("input"))
                    .child(text(message.clone()).font(rune::TextStyle::new(s.settings.font_size, 500.)).color(t.c("text")).wrap_anywhere()),
            ),
        );
    }
    if own_frame && !maximized {
        for (edge, l, t, r, b, w, h) in edges() {
            let band = el().pin(l, t, r, b).window_resize(edge);
            window = window.child(match (w, h) {
                (Some(w), Some(h)) => band.size(w, h),
                (Some(w), None) => band.w(w),
                (None, Some(h)) => band.h(h),
                (None, None) => band,
            });
        }
    }
    window
}

/// Each resize band: edge, pins (left, top, right, bottom), and fixed width / height.
#[allow(clippy::type_complexity)]
fn edges() -> [(ResizeEdge, Option<f32>, Option<f32>, Option<f32>, Option<f32>, Option<f32>, Option<f32>); 8] {
    let (z, c) = (Some(0.), Some(EDGE * 2.));
    [
        (ResizeEdge::North, c, z, c, None, None, Some(EDGE)),
        (ResizeEdge::South, c, None, c, z, None, Some(EDGE)),
        (ResizeEdge::West, z, c, None, c, Some(EDGE), None),
        (ResizeEdge::East, None, c, z, c, Some(EDGE), None),
        (ResizeEdge::NorthWest, z, z, None, None, c, c),
        (ResizeEdge::NorthEast, None, z, z, None, c, c),
        (ResizeEdge::SouthWest, z, None, None, z, c, c),
        (ResizeEdge::SouthEast, None, None, z, z, c, c),
    ]
}

fn bar(s: &State, own_frame: bool, maximized: bool, cx: &mut Cx<State>) -> El {
    let t = s.theme();
    let (icon, hover) = (t.c("muted"), t.c("hover"));
    let gear_icon = crate::icons::get("gear-six", "regular").expect("bundled icon");
    let help = s.keymap.label(crate::keymap::Action::Settings).map_or_else(|| "Settings".into(), |keys| format!("Settings ({keys})"));
    let gear = row()
        .h(TITLE_H)
        .w(BUTTON_W)
        .center()
        .hover(hover)
        .help(help)
        .child(rune::icon(gear_icon, 16.).color(if s.rex.settings_active() { t.c("text") } else { icon }))
        .on_press_tx(|s: &mut State, _: &mut Tx| s.rex.toggle_settings());
    let mut bar = row()
        .w_full()
        .h(TITLE_H)
        .items_center()
        .fill(t.c("chrome"))
        .border_sides([0., 0., 1., 0.], t.c("border"))
        .child(
            row()
                .pl(14.)
                .pr(10.)
                .gap(6.)
                .items_center()
                .child(text("drovx").font(rune::TextStyle::new((s.settings.font_size * 0.8).round(), 600.)).color(icon))
                // The build's `git describe` (set by `scripts/install.sh`), else the crate version.
                .child(
                    text(option_env!("DROVX_BUILD").map(str::to_owned).unwrap_or_else(|| format!("v{} dev", env!("CARGO_PKG_VERSION"))))
                        .font(rune::TextStyle::new((s.settings.font_size * 0.7).round(), 400.))
                        .color(t.c("dim")),
                ),
        )
        .child(crate::rex::client::tabs(s, cx))
        .child(gear);
    if own_frame {
        let minimize = button(el().size(10., 1.).fill(icon), hover, |tx| tx.minimize());
        let maximize = button(
            if maximized {
                // Restore: two overlapping squares.
                el().size(10., 10.)
                    .child(el().pin(Some(2.), Some(0.), None, None).size(8., 8.).border(1., icon))
                    .child(el().pin(Some(0.), Some(2.), None, None).size(8., 8.).border(1., icon).fill(t.c("chrome")))
            } else {
                el().size(10., 10.).border(1., icon)
            },
            hover,
            |tx| tx.toggle_maximized(),
        );
        // An icon, not two turned bars: a turned element makes Rune redraw the whole window
        // every frame instead of only what changed.
        let close = button(
            rune::icon(crate::icons::get("x", "light").expect("bundled icon"), 15.).color(icon),
            Color { r: 0.56, g: 0.03, b: 0.01, a: 1. },
            |tx| tx.close_window(),
        );
        bar = bar.window_drag().child(el().w(8.)).child(minimize).child(maximize).child(close);
    }
    bar
}

fn button(icon: El, hover: Color, action: fn(&mut Tx)) -> El {
    row().w(BUTTON_W).h(TITLE_H).center().hover(hover).child(icon).on_press_tx(move |_: &mut State, tx: &mut Tx| action(tx))
}
