//! The settings sheet (the bar's settings button, or Ctrl+,), sliding in from the right. Its content
//! is the built-in `settings` shard (`shards/settings/init.js`), built from `@drovx/kit` like any
//! panel. If that shard fails, the sheet says so and where the settings file is, so a broken shard
//! never locks the user out of the settings.
//!
//! The look the sheet sets, which the kit follows: two type sizes (body, small) with rank carried
//! by weight, case and colour; depth by ground tone (canvas, card, surface, raised), never shadow;
//! hairline rules; the accent only on what is picked or can be acted on; a picked item carries an
//! accent band on its edge.

use rune::{Cx, El, TextStyle, col, text};

use crate::State;
use crate::theme::Settings;

const WIDTH: f32 = 400.;

pub fn sheet(s: &State, cx: &mut Cx<State>) -> El {
    let t = s.theme();
    let content = match &s.settings_shard {
        Some(sh) if sh.script.error().is_none() => col().w_full().h_full().child(sh.script.view(cx)),
        other => {
            let size = s.settings.font_size;
            let small = TextStyle::new((size * 0.8).round(), 400.);
            let error = other.as_ref().and_then(|sh| sh.script.error().map(|e| e.to_string())).unwrap_or_default();
            col()
                .w_full()
                .padding(16.)
                .gap(10.)
                .child(text("Settings could not load").font(TextStyle::new(size, 600.)).color(t.c("danger")))
                .child(text(error).font(small.mono()).color(t.c("muted")).w_full().wrap_anywhere())
                .child(
                    text(format!("Edit {} by hand; drovx applies it when saved. Esc closes.", Settings::path().display()))
                        .font(small)
                        .color(t.c("muted"))
                        .w_full()
                        .wrap_anywhere(),
                )
        }
    };
    let width = s.settings_shard.as_ref().and_then(|sh| sh.manifest.width).unwrap_or(WIDTH);
    col()
        .key("settings")
        .pin(None, Some(0.), Some(0.), Some(0.))
        .w(width)
        .fill(t.c("card"))
        .border_sides([0., 0., 0., 1.], t.c("border"))
        .transition(rune::Transition::offset(16., 0.).combined(rune::Transition::opacity()))
        .child(content)
}
