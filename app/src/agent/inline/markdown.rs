//! Rune leaves images inside headings, links, emphasis and table cells as
//! plain alt text. Lift them into paragraphs in the display copy only.
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::ops::Range;

const OPTIONS: Options = Options::ENABLE_TABLES.union(Options::ENABLE_STRIKETHROUGH).union(Options::ENABLE_TASKLISTS);
type Edit = (Range<usize>, String);

pub(super) fn prepare(text: &str, mut register: impl FnMut(&str) -> String) -> String {
    if !text.contains("![") {
        return text.to_owned();
    }
    // Only complete the parser's input. A span consuming our suffix is an
    // interrupted destination; never read its prefix or print its payload.
    let tail = text.rsplit_once("](").map_or("", |(_, s)| s.trim_start());
    let title = tail.split_once(char::is_whitespace).map_or("", |(_, s)| s.trim());
    let unfinished = |open: char, close: char| title.strip_prefix(open).is_some_and(|rest| {
        rest.strip_suffix(close).is_none_or(|before| before.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1)
    });
    // A space keeps a trailing backslash from escaping the synthetic delimiter.
    let suffix = if tail.starts_with('<') && !tail.contains('>') { ">)" }
        else if unfinished('"', '"') { " \")" }
        else if unfinished('\'', '\'') { " ')" }
        else if unfinished('(', ')') { " ))" }
        else { ")" };
    let source = format!("{text}{suffix}");
    let mut edits: Vec<Edit> = Vec::new();
    let mut wrapper = 0;
    let mut image_end = 0;
    let mut cells = Vec::new();
    let (mut columns, mut first) = (0, 0);
    for (event, span) in Parser::new_ext(&source, OPTIONS).into_offset_iter() {
        if (span.start < image_end || span.start >= text.len()) && !matches!(event, Event::End(TagEnd::Table)) {
            continue;
        }
        let end = span.end.min(text.len());
        match event {
            Event::Start(Tag::Table(align)) => {
                columns = align.len();
                first = edits.len();
                cells.clear();
            }
            Event::Start(Tag::TableCell) => cells.push(span.start..end),
            Event::End(TagEnd::Table) if first < edits.len() && columns > 0 => {
                // Stack image cells with their column labels, in row order.
                // Ordinary tables keep Rune's layout.
                let mut replacements = &mut edits[first..];
                let mut values = Vec::new();
                for cell in &cells {
                    let n = replacements.partition_point(|(r, _)| r.start < cell.end || r.start == cell.end && r.is_empty());
                    let (local, rest) = replacements.split_at_mut(n);
                    replacements = rest;
                    values.push(apply(text, cell.clone(), local).trim().to_owned());
                }
                let mut stacked = String::new();
                for (i, value) in values.iter().skip(columns).enumerate() {
                    stacked.push_str(&format!("{}\n\n{value}\n\n", values[i % columns]));
                }
                if stacked.is_empty() { stacked = values.join("\n\n"); }
                edits.truncate(first);
                edits.push((span.start..end, stacked));
            }
            Event::Start(Tag::Heading { .. } | Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. }) => {
                wrapper = wrapper.max(end);
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                image_end = span.end;
                let raw = &source[span.clone()];
                let Some(close) = raw.rfind("](") else { continue };
                let alt = &raw[2..close];
                let id = register(if span.end > text.len() { "" } else { &dest_url });
                let preview = format!("![{alt}]({id})");
                if wrapper >= end {
                    // Preserve the surrounding link or heading, including its label.
                    let label = if alt.is_empty() { "Image" } else { alt };
                    edits.push((span.start..end, label.to_owned()));
                    edits.push((wrapper..wrapper, format!("\n\n{preview}\n\n")));
                } else {
                    edits.push((span.start..end, preview));
                }
            }
            _ => {}
        }
    }
    apply(text, 0..text.len(), &mut edits)
}

fn apply(text: &str, span: Range<usize>, edits: &mut [Edit]) -> String {
    edits.sort_by_key(|(range, _)| range.start);
    let mut out = String::new();
    let mut at = span.start;
    for (range, replacement) in edits {
        if range.start < at || range.end > span.end { continue; }
        out.push_str(&text[at..range.start]);
        out.push_str(replacement);
        at = range.end;
    }
    out.push_str(&text[at..span.end]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_destinations_are_local_and_code_stays_literal() {
        for partial in ["data:image/png;base64,AAAA", "<data:image/png;base64,AAAA"] {
            let text = format!("![one](data:image/png;base64,AAAA) `![literal](file)`\n\n![two]({partial}");
            let mut paths = vec![];
            let shown = prepare(&text, |src| { paths.push(src.to_owned()); format!("id{}", paths.len()) });
            assert_eq!(paths, ["data:image/png;base64,AAAA", ""]);
            assert_eq!(shown, "![one](id1) `![literal](file)`\n\n![two](id2)");
        }
    }

    #[test]
    fn stopping_anywhere_in_a_title_never_exposes_the_image_data() {
        let url = "data:image/png;base64,AAAA";
        for (src, title) in [(url.to_owned(), r#""one ) \"two\"""#), (format!("<{url}>"), "'pic'"), (url.to_owned(), "(pic)")] {
            let text = format!("![chart]({src} {title})");
            for n in "![chart](".len()..text.len() {
                let shown = prepare(&text[..n], |s| {
                    assert_eq!(s, "");
                    "fallback".into()
                });
                assert_eq!(shown, "![chart](fallback)", "{}", &text[..n]);
            }
            assert_eq!(prepare(&text, |s| { assert_eq!(s, url); "loaded".into() }), "![chart](loaded)");
        }
    }

    #[test]
    fn picture_cells_stay_with_their_headers_and_links_still_have_targets() {
        let text = "[![link](file)](https://example.org)\n\n| A | B |\n|---|---|\n| ![a](one) | ![](two) |";
        let shown = prepare(text, |s| format!("preview:{s}"));
        assert!(shown.contains("[link](https://example.org)"), "{shown}");
        assert!(shown.contains("A\n\n![a](preview:one)\n\nB\n\n![](preview:two)"), "{shown}");
    }
}
