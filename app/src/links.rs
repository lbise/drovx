//! Ctrl+click on web links in the transcript and terminal grids.
use rune::{El, Mods, PointerButton, TextStyle, Tx, col, el, text};

use crate::State;
use url::{Position, Url};

#[derive(Default)]
pub struct Links {
    pub ctrl: bool,
    pub pointer: Option<(f32, f32)>,
    hovered: Option<String>,
    pressed: Option<String>,
    #[cfg(test)]
    pub opened: Vec<String>,
}

pub fn web_url(url: &str) -> bool {
    url.split_once("://").is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http")
    }) && !url.contains(char::is_control) && Url::parse(url).is_ok()
}

/// Characters immediately before a plain-text match, nearest first. Don't treat a
/// suffix of a path or another scheme (view-source:https, git+https) as a URL.
pub fn standalone(mut before: impl Iterator<Item = char>) -> bool {
    match before.next() {
        Some('/' | '\\' | ':' | '@') => false,
        Some('+' | '-' | '.') => !before.find(|c| !c.is_ascii_digit() && !matches!(c, '+' | '-' | '.'))
            .is_some_and(|c| c.is_ascii_alphabetic()),
        _ => true,
    }
}

pub fn plain_links(text: &str) -> Vec<std::ops::Range<usize>> {
    // linkify stops at a fragment directly after the authority. A slash has the
    // same byte width and lets its path scanner find the end, punctuation included.
    let scan = text.contains('#').then(|| text.replace('#', "/"));
    linkify::LinkFinder::new().kinds(&[linkify::LinkKind::Url]).links(scan.as_deref().unwrap_or(text))
        .map(|l| l.start()..l.end())
        .filter(|r| standalone(text[..r.start].chars().rev()) && web_url(&text[r.clone()]))
        .collect()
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
                let opener = if crate::wsl() { "explorer.exe" } else { "xdg-open" };
                crate::request(crate::Request::OpenFailed(format!("Could not start {opener}: {e}")));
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
    // Never let long login details push the real host out of the preview.
    let Ok(parsed) = Url::parse(url) else { return el() };
    let origin = format!("{}://{}", parsed.scheme(), &parsed[Position::BeforeHost..Position::BeforePath]);
    let path = &parsed[Position::BeforePath..];
    let t = s.theme();
    let font = TextStyle::new(s.settings.font_size, 400.);
    el().key("link-preview").pin(Some(8.), None, Some(8.), Some(8.)).inert().child(
        col().w_full().min_w(0.).max_w(540.).px(8.).py(4.).radius(4.).fill(t.c("raised")).border(1., t.c("input"))
            .child(text(origin).w_full().min_w(0.).font(font).color(t.c("text")).truncate_middle())
            .children((path != "/").then(|| text(path.to_owned()).w_full().min_w(0.).font(font).color(t.c("muted")).truncate_middle())),
    )
}

pub fn window(mut window: El, s: &State) -> El {
    if s.links.ctrl && let Some(url) = &s.links.hovered {
        window = window.child(preview(s, url));
    }
    // Rune matches the text node and span on release. Also remember its destination:
    // a streaming answer can replace the URL under the same label between frames.
    window.on_pointer_move_local(|s: &mut State, p, tx| {
        s.links.pointer = Some((p.window_x, p.window_y));
        if !s.links.ctrl {
            tx.live_only();
        }
    }).on_any_press(|s: &mut State, button, _, tx| {
        s.links.pressed = if button == PointerButton::Primary && s.links.ctrl {
            tx.hovered().filter(|url| web_url(url)).map(str::to_owned)
        } else {
            None
        };
    })
}

pub fn activate(s: &mut State, url: &str, tx: &mut Tx) {
    if tx.press_activation().is_none() || tx.button() != PointerButton::Primary {
        return;
    }
    if let Some(pressed) = s.links.pressed.take() {
        if s.links.ctrl && pressed == url {
            s.links.open(pressed);
        }
    } else if !s.links.ctrl && let Some(pane) = s.agents.values().find(|a| {
        a.target == s.rex.target() && tx.is_hovered(&format!("pane:{}", a.block))
    }) {
        // Rune routes a link click here instead of to the pane's ordinary press handler.
        crate::rex::client::focus_agent(s, &pane.block, tx);
    }
}
