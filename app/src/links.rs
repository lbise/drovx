//! Ctrl+click on web links in the transcript and terminal grids.
use rune::{El, Mods, PointerButton, TextStyle, Tx, el, text};

use crate::State;

#[derive(Default)]
pub struct Links {
    pub ctrl: bool,
    hovered: Option<String>,
    pressed: Option<String>,
    #[cfg(test)]
    pub opened: Vec<String>,
}

pub fn web_url(url: &str) -> bool {
    url.split_once("://").is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http")
    }) && !url.contains(char::is_control) && url::Url::parse(url).is_ok()
}

impl Links {
    pub fn open(&mut self, url: String) {
        if !web_url(&url) {
            return;
        }
        #[cfg(test)]
        self.opened.push(url);
        #[cfg(not(test))]
        rune_psychoscript::spawn_blocking(move || {
            if let Err(e) = crate::host::open_url(&url) {
                eprintln!("Cannot open link: {e}");
            }
        });
    }
}

// Follow Rune's event order. tx.mods() may already include a key change queued after the click.
pub fn modifiers(s: &mut State, mods: Mods, _: &mut Tx) {
    s.links.ctrl = mods.ctrl;
}

pub fn hover(s: &mut State, url: Option<&str>, _: Option<[f32; 4]>, _: &mut Tx) {
    s.links.hovered = url.map(str::to_owned);
}

pub fn preview(s: &State, url: &str) -> El {
    let t = s.theme();
    el().key("link-preview").pin(Some(8.), None, Some(8.), Some(8.)).inert().child(
        el().px(8.).py(4.).radius(4.).fill(t.c("raised")).border(1., t.c("input"))
            .child(text(url.to_owned()).font(TextStyle::new(s.settings.font_size, 400.)).color(t.c("text")).wrap_anywhere().max_lines(3)),
    )
}

pub fn window(mut window: El, s: &State) -> El {
    if s.links.ctrl && let Some(url) = &s.links.hovered {
        window = window.child(preview(s, url));
    }
    // Rune matches the text node and span on release. Also remember its destination:
    // a streaming answer can replace the URL under the same label between frames.
    window.on_any_press(|s: &mut State, button, _, tx| {
        s.links.pressed = if button == PointerButton::Primary && s.links.ctrl {
            tx.hovered().filter(|url| web_url(url)).map(str::to_owned)
        } else {
            None
        };
    })
}

pub fn activate(s: &mut State, url: &str, tx: &mut Tx) {
    if let Some(pressed) = s.links.pressed.take()
        && tx.press_activation().is_some() && tx.button() == PointerButton::Primary
        && s.links.ctrl && pressed == url
    {
        s.links.open(pressed);
    }
}
