//! The window frame drovx draws itself where the window is borderless (WSLg, see `main`): a slim
//! title bar that moves the window (a double click maximizes), minimize / maximize / close
//! buttons, and resize edges.

use rune::{Color, Cx, El, ResizeEdge, Tx, col, el, row, text};
use rune_kit::Kit;

pub const TITLE_H: f32 = 32.;
const BUTTON_W: f32 = 46.;
const EDGE: f32 = 5.;

pub fn wrap<S: 'static>(body: El, kit: &Kit, cx: &mut Cx<S>) -> El {
    let maximized = cx.is_maximized();
    let mut window = col().w_full().h_full().child(title_bar::<S>(kit, maximized)).child(col().w_full().grow(1.).min_h(0.).child(body));
    if !maximized {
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

fn title_bar<S: 'static>(kit: &Kit, maximized: bool) -> El {
    let icon = kit.c.text_muted;
    let hover = kit.c.layer_02;
    let minimize = button::<S>(el().size(10., 1.).fill(icon), hover, |tx| tx.minimize());
    let maximize = button::<S>(
        if maximized {
            // Restore: two overlapping squares.
            el().size(10., 10.)
                .child(el().pin(Some(2.), Some(0.), None, None).size(8., 8.).border(1., icon))
                .child(el().pin(Some(0.), Some(2.), None, None).size(8., 8.).border(1., icon).fill(kit.c.bg_deep))
        } else {
            el().size(10., 10.).border(1., icon)
        },
        hover,
        |tx| tx.toggle_maximized(),
    );
    let cross = |turn: f32| el().pin(Some(-1.), Some(5.5), None, None).size(13., 1.).fill(icon).rotate(turn);
    let close = button::<S>(
        el().size(11., 11.).child(cross(std::f32::consts::FRAC_PI_4)).child(cross(-std::f32::consts::FRAC_PI_4)),
        Color { r: 0.77, g: 0.17, b: 0.11, a: 1. },
        |tx| tx.close_window(),
    );
    row()
        .w_full()
        .h(TITLE_H)
        .items_center()
        .fill(kit.c.bg_deep)
        .window_drag()
        .child(el().pl(12.).child(text("drovx").font(kit.ty.caption()).color(kit.c.text_muted)))
        .child(el().grow(1.))
        .child(minimize)
        .child(maximize)
        .child(close)
}

fn button<S: 'static>(icon: El, hover: Color, action: fn(&mut Tx)) -> El {
    row().w(BUTTON_W).h(TITLE_H).center().hover(hover).child(icon).on_press_tx(move |_: &mut S, tx: &mut Tx| action(tx))
}
