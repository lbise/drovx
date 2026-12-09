//! The settings sheet (the bar's Settings button, or Ctrl+,): mode, the dark and light themes,
//! text size, fonts. It writes `~/.config/drovx/settings.json`, which can also be edited by hand.

use rune::{Color, El, TextStyle, Tx, col, el, row, text};

use crate::State;
use crate::theme::Theme;

const WIDTH: f32 = 380.;

pub fn view(s: &State) -> El {
    let t = s.theme();
    let size = s.settings.font_size;
    let title = TextStyle::new((size * 1.15).round(), 600.);
    let body = TextStyle::new(size, 400.);
    let small = TextStyle::new((size * 0.85).round(), 400.);
    let label = |words: &str| text(words.to_owned()).font(TextStyle::new((size * 0.8).round(), 600.)).color(t.c("muted"));

    let modes = ["dark", "light", "system"].map(|mode| {
        let on = s.settings.mode == mode;
        let name = match mode {
            "dark" => "Dark",
            "light" => "Light",
            _ => "System",
        };
        row()
            .grow(1.)
            .h(30.)
            .center()
            .radius(6.)
            .fill(if on { t.c("raised") } else { clear() })
            .hover(t.c("hover"))
            .child(text(name).font(TextStyle::new(size, if on { 600. } else { 400. })).color(if on { t.c("text") } else { t.c("muted") }))
            .on_press_tx(move |s: &mut State, tx: &mut Tx| crate::change_settings(s, tx, |n| n.mode = mode.to_owned()))
    });
    let mut segmented = row().w_full().gap(2.).padding(3.).radius(8.).fill(t.c("surface"));
    for m in modes {
        segmented = segmented.child(m);
    }

    let list = |dark: bool| {
        let picked = if dark { &s.settings.theme_dark } else { &s.settings.theme_light };
        let mut rows = col().w_full().gap(4.);
        for theme in s.themes.values().filter(|th| th.dark == dark) {
            rows = rows.child(theme_row(s, theme, theme.name == *picked, dark, body, small));
        }
        rows
    };

    let step = |words: &'static str, delta: f32| {
        row()
            .size(30., 30.)
            .center()
            .radius(6.)
            .fill(t.c("surface"))
            .hover(t.c("raised"))
            .child(text(words).font(body).color(t.c("text")))
            .on_press_tx(move |s: &mut State, tx: &mut Tx| {
                crate::change_settings(s, tx, |n| n.font_size = (n.font_size + delta).clamp(10., 20.))
            })
    };
    let font_line = |role: &str, family: &str, found: bool, stand_in: &str| {
        row()
            .w_full()
            .gap(8.)
            .child(text(role.to_owned()).font(body).color(t.c("muted")).w(84.))
            .child(
                col()
                    .grow(1.)
                    .min_w(0.)
                    .gap(2.)
                    .child(text(family.to_owned()).font(body).color(t.c("text")))
                    .child(if found {
                        text("installed").font(small).color(t.c("success"))
                    } else {
                        text(format!("not installed, {stand_in} stands in")).font(small).color(t.c("warning"))
                    }),
            )
    };

    let content = col()
        .w_full()
        .padding(20.)
        .gap(18.)
        .child(
            row()
                .w_full()
                .items_center()
                .child(text("Settings").font(title).color(t.c("text")).grow(1.))
                .child(text("Esc").font(small).color(t.c("dim"))),
        )
        .child(col().w_full().gap(8.).child(label("APPEARANCE")).child(segmented))
        .child(col().w_full().gap(8.).child(label("DARK THEME")).child(list(true)))
        .child(col().w_full().gap(8.).child(label("LIGHT THEME")).child(list(false)))
        .child(
            col().w_full().gap(8.).child(label("TEXT SIZE")).child(
                row()
                    .items_center()
                    .gap(10.)
                    .child(step("−", -1.))
                    .child(text(format!("{size}")).font(TextStyle::new(size, 600.)).color(t.c("text")).w(28.))
                    .child(step("+", 1.)),
            ),
        )
        .child(
            col()
                .w_full()
                .gap(8.)
                .child(label("FONTS"))
                .child(font_line("Interface", &s.settings.ui_font, s.fonts_found.0, "Inter"))
                .child(font_line("Code", &s.settings.mono_font, s.fonts_found.1, "system monospace"))
                .child(
                    text("Set in settings.json; applies on restart.")
                        .font(small)
                        .color(t.c("dim"))
                        .w_full(),
                ),
        );

    col()
        .key("settings")
        .pin(None, Some(0.), Some(0.), Some(0.))
        .w(WIDTH)
        .fill(t.c("popover"))
        .border(1., t.c("border"))
        .box_shadow(rune::Shadow { x: 0., y: 8., blur: 32., spread: 0., color: Color { r: 0., g: 0., b: 0., a: 0.35 }, inset: false })
        .transition(rune::Transition::offset(24., 0.).combined(rune::Transition::opacity()))
        .scroll(rune::ScrollSpec::default())
        .child(content)
}

/// A theme to pick: a strip of its colours on its own ground, and its name.
fn theme_row(s: &State, theme: &Theme, picked: bool, dark: bool, body: TextStyle, small: TextStyle) -> El {
    let t = s.theme();
    let name = theme.name.clone();
    let mut swatches = row().gap(4.).items_center();
    for token in ["accent", "success", "warning", "danger", "info"] {
        swatches = swatches.child(el().size(10., 10.).radius(5.).fill(theme.c(token)));
    }
    let sample = row()
        .w(92.)
        .h(28.)
        .px(8.)
        .gap(6.)
        .items_center()
        .radius(6.)
        .fill(theme.c("canvas"))
        .border(1., theme.c("border"))
        .child(el().w(18.).h(12.).radius(3.).fill(theme.c("surface")))
        .child(swatches);
    row()
        .w_full()
        .gap(12.)
        .px(8.)
        .py(6.)
        .items_center()
        .radius(8.)
        .fill(if picked { t.c("selected") } else { clear() })
        .border(1., if picked { t.c("accent") } else { clear() })
        .hover(t.c("hover"))
        .child(sample)
        .child(text(name.clone()).font(if picked { TextStyle::new(body.size, 600.) } else { body }).color(t.c("text")).grow(1.).min_w(0.))
        .child(if picked { text("✓").font(small).color(t.c("accent")) } else { el() })
        .on_press_tx(move |s: &mut State, tx: &mut Tx| {
            let name = name.clone();
            crate::change_settings(s, tx, |n| if dark { n.theme_dark = name } else { n.theme_light = name })
        })
}

fn clear() -> Color {
    Color { r: 0., g: 0., b: 0., a: 0. }
}
