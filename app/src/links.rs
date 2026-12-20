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

pub fn boundary(c: char) -> bool {
    c.is_whitespace() || c.is_control()
        || matches!(c, '<' | '>' | '"' | '`' | '|' | '«' | '»' | '‹' | '›' | '“' | '”' | '‘' | '\u{2500}'..='\u{259f}')
}

/// Read the surrounding token backwards. Don't take the suffix of a path or a
/// different scheme, even after a separator like the '=' in magnet:?xs=https://…
fn standalone(before: impl Iterator<Item = char>) -> bool {
    let mut token = before.take_while(|c| !boundary(*c));
    match token.next() {
        None => true,
        Some('=' | ',' | '(' | '[' | '{' | '*' | ';' | '—' | '–' | '\'') => !token.any(|c| matches!(c, ':' | '/' | '\\')),
        _ => false,
    }
}

/// Validate the whole token, not an apparent hostname that could be part of
/// login details. Keep balanced brackets in paths, but not enclosing punctuation.
pub fn plain_links(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::new();
    let mut scanned = 0;
    for (colon, _) in text.match_indices("://") {
        if colon < scanned {
            continue;
        }
        let scheme_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.');
        let start = text[..colon].trim_end_matches(scheme_char).len();
        if start < scanned || !text[start..colon].starts_with(|c: char| c.is_ascii_alphabetic()) {
            continue;
        }
        if !standalone(text[scanned..start].chars().rev()) {
            continue;
        }
        let quoted = text[..start].ends_with(['\'', '‘']);
        let tail = &text[colon + 3..];
        let mut depth = [0; 3];
        let mut in_host = true;
        let mut ambiguous = false;
        let mut end = text.len();
        scanned = end;
        for (offset, c) in tail.char_indices() {
            let stop = match c {
                '(' => { depth[0] += 1; false }
                '[' => { depth[1] += 1; false }
                '{' => { depth[2] += 1; false }
                ')' | ']' | '}' => {
                    // An unmatched closer ends the URL even in the middle of a
                    // token, e.g. a literal [https://site/doc](file:///tmp/x).
                    let i = match c { ')' => 0, ']' => 1, _ => 2 };
                    depth[i] -= 1;
                    depth[i] < 0
                }
                '/' | '?' | '#' => { in_host = false; false }
                '\'' | '’' if quoted => tail[offset + c.len_utf8()..].starts_with([',', ';', '，', '；']),
                ',' | ';' | '—' | '–' | '，' | '；' | '、' | '：' | '！' | '？' | '&' if in_host => true,
                _ => boundary(c),
            };
            if stop {
                // No punctuation rule should turn part of a login into a host.
                ambiguous = in_host && tail[offset..].chars()
                    .take_while(|&ch| !boundary(ch) && !matches!(ch, '/' | '?' | '#'))
                    .any(|ch| ch == '@');
                end = colon + 3 + offset;
                scanned = end + c.len_utf8();
                break;
            }
        }
        if ambiguous {
            continue;
        }
        let mut stars = text[..start].chars().rev().take_while(|&c| c == '*').count();
        let url = text[start..end].trim_end_matches(|c| {
            if c == '*' && stars > 0 {
                stars -= 1;
                return true;
            }
            // IDNA treats 。 as a dot between domain labels.
            matches!(c, '.' | '。' | ',' | ';' | ':' | '!' | '?' | '\'' | '’')
        });
        if web_url(url) {
            ranges.push(start..start + url.len());
        }
    }
    ranges
}

#[test]
fn literal_links_stop_at_markup_but_keep_balanced_paths_and_apostrophes() {
    let text = "[https://public.example/doc](file:///home/leo/private.txt) \
        [https://a.example/x_(y)](https://b.example/) https://docs.example/O’Reilly ‘https://docs.example/O’Reilly’";
    let found: Vec<_> = plain_links(text).into_iter().map(|r| &text[r]).collect();
    assert_eq!(found, ["https://public.example/doc", "https://a.example/x_(y)", "https://b.example/",
        "https://docs.example/O’Reilly", "https://docs.example/O’Reilly"]);
}

#[test]
fn ideographic_dots_separate_host_labels_and_quoted_list_entries_stay_separate() {
    let text = "https://example.com。au/login https://example.com。 \
        ['https://a.test/one','file:///tmp/secret'] ['https://a.test/O'Reilly','https://b.test/two']";
    let found: Vec<_> = plain_links(text).into_iter().map(|r| &text[r]).collect();
    assert_eq!(found, ["https://example.com。au/login", "https://example.com",
        "https://a.test/one", "https://a.test/O'Reilly", "https://b.test/two"]);
    assert_eq!(Url::parse(found[0]).unwrap().host_str(), Some("example.com.au"));
}

#[test]
fn host_separators_never_turn_a_login_into_a_site() {
    for separator in [")", "]", "}", ",", ";", "—", "&&", "，"] {
        assert!(plain_links(&format!("https://alice{separator}work@real.example/doc")).is_empty());
    }
    let text = "curl https://docs.example&&echo done See https://example.org，相关文档。 https://a.example/x&&y?q=a&&b";
    let found: Vec<_> = plain_links(text).into_iter().map(|r| &text[r]).collect();
    assert_eq!(found, ["https://docs.example", "https://example.org", "https://a.example/x&&y?q=a&&b"]);
}

#[test]
fn plain_links_distinguish_prose_and_commands_from_paths() {
    let text = "https://docs.example;file:/tmp/report https://site.example,/tmp/data \
        https://docs.example,mailto:team@other.example curl https://server.example/install.sh|sh \
        “https://docs.example/getting-started” See https://docs.example—then read \
        https://host.example/a—b,c;d?q=x,y";
    let found: Vec<_> = plain_links(text).into_iter().map(|r| &text[r]).collect();
    assert_eq!(found, ["https://docs.example", "https://site.example", "https://server.example/install.sh",
        "https://docs.example/getting-started", "https://docs.example", "https://host.example/a—b,c;d?q=x,y"]);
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
    crate::nodes::dismiss_picker(s, tx);
    if let Some(pressed) = s.links.pressed.take() {
        if s.links.ctrl && pressed == url {
            s.links.open(pressed);
        }
    } else if !s.links.ctrl && let Some((_, pane)) = s.agents.iter().find(|(id, a)| {
        a.target == s.rex.target() && tx.is_hovered(&format!("agent:{id}"))
    }) {
        // Rune routes a link click here instead of to the pane's ordinary press handler.
        crate::rex::client::focus_agent(s, &pane.block, tx);
    }
}
