//! The settings sheet (the bar's Settings button, or Ctrl+,): mode, the dark and light themes,
//! text size, fonts. It writes `~/.config/drovx/settings.json`, which can also be edited by hand.
//!
//! It sets drovx's own look, which the kit follows: two type sizes (body, small) with rank carried
//! by weight, case and colour; depth by ground tone (canvas, card, surface, raised), never shadow;
//! hairline rules; the accent only on what is picked or can be acted on; a picked item carries an
//! accent band on its left edge.

use rune::{Color, El, Family, TextStyle, Tx, col, el, row, text};

use crate::State;
use crate::theme::Theme;

const WIDTH: f32 = 400.;
const PAD: f32 = 20.;

/// The sheet's type and row metrics, scaled from the text size.
#[derive(Clone, Copy)]
struct Scale {
    body: TextStyle,
    strong: TextStyle,
    small: TextStyle,
    caps: TextStyle,
    /// A row's height.
    row: f32,
    /// A control's height (segmented, stepper).
    control: f32,
}

impl Scale {
    fn new(size: f32) -> Scale {
        let small = (size * 0.8).round();
        Scale {
            body: TextStyle::new(size, 400.),
            strong: TextStyle::new(size, 600.),
            small: TextStyle::new(small, 400.),
            caps: TextStyle::new(small, 600.).tracking(0.6),
            row: (size * 2.4).round(),
            control: (size * 1.9).round(),
        }
    }
}

pub fn view(s: &State) -> El {
    let t = s.theme();
    let k = Scale::new(s.settings.font_size);

    let header = row()
        .w_full()
        .h(k.row + 12.)
        .px(PAD)
        .items_center()
        .border_sides([0., 0., 1., 0.], t.c("border"))
        .child(text("Settings").font(k.strong).color(t.c("text")).grow(1.))
        .child(keycap(s, "Esc", k));

    let appearance = section(s, "Appearance", k)
        .child(line(s, "Mode", k, mode_switch(s, k)))
        .child(line(s, "Text size", k, stepper(s, k)));

    let themes = |dark: bool| {
        let picked = if dark { &s.settings.theme_dark } else { &s.settings.theme_light };
        let mut list = section(s, if dark { "Dark theme" } else { "Light theme" }, k);
        for theme in s.themes.values().filter(|th| th.dark == dark) {
            list = list.child(theme_row(s, theme, theme.name == *picked, dark, k));
        }
        list
    };

    let mut missing = Vec::new();
    if !s.fonts_found.0 {
        missing.push(format!("{} is not installed: Inter stands in.", s.settings.ui_font));
    }
    if !s.fonts_found.1 {
        missing.push(format!("{} is not installed: the system monospace stands in.", s.settings.mono_font));
    }
    missing.push("Change fonts in settings.json; they apply on restart.".into());
    let fonts = section(s, "Fonts", k)
        .child(line(s, "Interface", k, font_name(s, &s.settings.ui_font, s.fonts_found.0, false, k)))
        .child(line(s, "Code", k, font_name(s, &s.settings.mono_font, s.fonts_found.1, true, k)))
        .child(
            text(missing.join("\n"))
                .font(k.small)
                .color(t.c("dim"))
                .w_full()
                .px(PAD)
                .pt(6.),
        );

    let body = col()
        .w_full()
        .pb(PAD)
        .child(appearance)
        .child(themes(true))
        .child(themes(false))
        .child(fonts);

    col()
        .key("settings")
        .pin(None, Some(0.), Some(0.), Some(0.))
        .w(WIDTH)
        .fill(t.c("card"))
        .border_sides([0., 0., 0., 1.], t.c("border"))
        .transition(rune::Transition::offset(16., 0.).combined(rune::Transition::opacity()))
        .child(header)
        .child(col().w_full().grow(1.).min_h(0.).scroll(rune::ScrollSpec::default()).child(body))
}

/// A titled block: small caps title, then its rows.
fn section(s: &State, title: &str, k: Scale) -> El {
    let t = s.theme();
    col()
        .w_full()
        .pt(PAD)
        .child(text(title.to_uppercase()).font(k.caps).color(t.c("dim")).px(PAD).pb(8.))
}

/// A setting: its name on the left, its control on the right.
fn line(s: &State, name: &str, k: Scale, control: El) -> El {
    let t = s.theme();
    row()
        .w_full()
        .h(k.row)
        .px(PAD)
        .gap(12.)
        .items_center()
        .child(text(name.to_owned()).font(k.body).color(t.c("muted")).grow(1.).min_w(0.))
        .child(control)
}

fn keycap(s: &State, words: &str, k: Scale) -> El {
    let t = s.theme();
    row()
        .px(6.)
        .py(1.)
        .radius(4.)
        .border(1., t.c("border"))
        .child(text(words.to_owned()).font(k.small.mono()).color(t.c("dim")))
}

/// Dark, Light, System: one inset track, the picked one raised.
fn mode_switch(s: &State, k: Scale) -> El {
    let t = s.theme();
    let mut track = row().h(k.control).gap(2.).padding(2.).radius(6.).fill(t.c("canvas")).border(1., t.c("border"));
    for (mode, name) in [("dark", "Dark"), ("light", "Light"), ("system", "System")] {
        let on = s.settings.mode == mode;
        track = track.child(
            row()
                .h_full()
                .px(12.)
                .center()
                .radius(4.)
                .fill(if on { t.c("raised") } else { clear() })
                .hover(if on { t.c("raised") } else { t.c("surface") })
                .child(text(name).font(if on { k.strong } else { k.body }).color(if on { t.c("text") } else { t.c("muted") }))
                .on_press_tx(move |s: &mut State, tx: &mut Tx| crate::change_settings(s, tx, |n| n.mode = mode.to_owned())),
        );
    }
    track
}

/// − size +, one joined control.
fn stepper(s: &State, k: Scale) -> El {
    let t = s.theme();
    let size = s.settings.font_size;
    let button = |words: &'static str, delta: f32, enabled: bool| {
        let b = row()
            .h_full()
            .w(k.control)
            .center()
            .child(text(words).font(k.body).color(if enabled { t.c("text") } else { t.c("dim") }));
        if !enabled {
            return b;
        }
        b.hover(t.c("surface")).on_press_tx(move |s: &mut State, tx: &mut Tx| {
            crate::change_settings(s, tx, |n| n.font_size = (n.font_size + delta).clamp(10., 20.))
        })
    };
    row()
        .h(k.control)
        .items_center()
        .radius(6.)
        .clip_rounded(6.)
        .fill(t.c("canvas"))
        .border(1., t.c("border"))
        .child(button("−", -1., size > 10.))
        .child(el().w(1.).h_full().fill(t.c("border")))
        .child(row().w(k.control + 8.).center().child(text(format!("{size}")).font(k.strong.features("'tnum' 1")).color(t.c("text"))))
        .child(el().w(1.).h_full().fill(t.c("border")))
        .child(button("+", 1., size < 20.))
}

/// A font family set in its own face, with a mark for whether it is installed.
fn font_name(s: &State, family: &str, found: bool, mono: bool, k: Scale) -> El {
    let t = s.theme();
    let face = if mono { k.body.mono() } else { k.body.family(Family::Sans) };
    let (mark, words, colour) = if found {
        (t.c("success"), family.to_owned(), t.c("text"))
    } else {
        (t.c("warning"), family.to_owned(), t.c("warning"))
    };
    row()
        .gap(8.)
        .items_center()
        .min_w(0.)
        .child(el().size(6., 6.).radius(3.).fill(mark))
        .child(text(words).font(face).color(colour).truncate())
}

/// A theme to pick: a chip of its ground with its accent and state colours, and its name.
fn theme_row(s: &State, theme: &Theme, picked: bool, dark: bool, k: Scale) -> El {
    let t = s.theme();
    let name = theme.name.clone();
    let mut chip = row()
        .h((k.control * 0.75).round())
        .px(6.)
        .gap(4.)
        .items_center()
        .radius(4.)
        .fill(theme.c("canvas"))
        .border(1., theme.c("border"))
        .child(el().w(14.).h(4.).radius(2.).fill(theme.c("accent")));
    for token in ["success", "warning", "danger", "info"] {
        chip = chip.child(el().size(6., 6.).radius(3.).fill(theme.c(token)));
    }
    row()
        .w_full()
        .h(k.row)
        .items_center()
        .fill(if picked { t.c("surface") } else { clear() })
        .hover(if picked { t.c("surface") } else { t.c("hover") })
        .child(el().w(3.).h_full().fill(if picked { t.c("accent") } else { clear() }))
        .child(
            row()
                .grow(1.)
                .min_w(0.)
                .h_full()
                .pl(PAD - 3.)
                .pr(PAD)
                .gap(12.)
                .items_center()
                .child(chip)
                .child(
                    text(name.clone())
                        .font(if picked { k.strong } else { k.body })
                        .color(if picked { t.c("text") } else { t.c("muted") })
                        .truncate()
                        .grow(1.)
                        .min_w(0.),
                )
                .child(if picked { text("✓").font(k.body).color(t.c("accent")) } else { el() }),
        )
        .on_press_tx(move |s: &mut State, tx: &mut Tx| {
            let name = name.clone();
            crate::change_settings(s, tx, |n| if dark { n.theme_dark = name } else { n.theme_light = name })
        })
}

fn clear() -> Color {
    Color { r: 0., g: 0., b: 0., a: 0. }
}
