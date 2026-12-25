//! Rune leaves images inside headings, links, emphasis and table cells as
//! plain alt text. Lift them into paragraphs in the display copy only.
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};
use std::ops::Range;

const OPTIONS: Options = Options::ENABLE_TABLES.union(Options::ENABLE_STRIKETHROUGH).union(Options::ENABLE_TASKLISTS);
type Edit = (Range<usize>, String);

pub(super) fn prepare(text: &str, mut register: impl FnMut(&str) -> String) -> String {
    if !text.contains("![") {
        return text.to_owned();
    }
    let source = parser_input(text);
    let mut events = Parser::new_ext(&source, OPTIONS).into_offset_iter();
    let mut edits: Vec<Edit> = Vec::new();
    let mut wrapper = 0;
    let mut cells = Vec::new();
    let (mut columns, mut first) = (0, 0);
    while let Some((event, span)) = events.next() {
        if span.start >= text.len() { continue; }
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
            Event::Start(Tag::Image { link_type: LinkType::Inline, dest_url, .. }) => {
                // The children cover exactly the label, excluding the destination
                // and title. This is the same for partial and complete images.
                let start = span.start + 2;
                let mut close = start;
                for (child, range) in events.by_ref() {
                    if range == span && matches!(child, Event::End(TagEnd::Image)) { break; }
                    close = range.end;
                }
                let alt = &source[start..close];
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

// Only the prose and inline code of an answer. Never reinterpret a link label,
// a destination, an alt text or a shell transcript as a filename.
pub(super) fn mentions(text: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut skip = 0;
    let mut add = |name: &str| {
        let Some((_, ext)) = name.rsplit_once('.') else { return };
        if !super::images::EXTENSIONS.iter().chain(["svg", "bmp", "avif", "tiff"].iter()).any(|e| ext.eq_ignore_ascii_case(e)) {
            return;
        }
        if super::path(name).is_some() && seen.insert(name.to_owned()) {
            paths.push(name.to_owned());
        }
    };
    // A bracket can split a path (or an IPv6 URL) into several text events.
    let events = Parser::new_ext(text, OPTIONS).into_offset_iter();
    for (event, span) in pulldown_cmark::TextMergeWithOffset::new(events) {
        if span.start < skip { continue; }
        match event {
            Event::Start(Tag::Link { .. } | Tag::Image { .. } | Tag::CodeBlock(_)) => skip = span.end,
            Event::Code(code) => add(code.trim()),
            Event::Text(run) => {
                for word in run.split_whitespace() {
                    // Only remove paired wrappers. A leading bracket can belong
                    // to the first directory, as in [v2]/tree.png.
                    let mut name = word.trim_end_matches(['.', ',', ':', ';', '!', '?']);
                    let pairs = [('(', ')'), ('[', ']'), ('{', '}'), ('"', '"'), ('\'', '\''), ('“', '”'), ('‘', '’')];
                    while let Some(inner) = pairs.iter().find_map(|&(l, r)| name.strip_prefix(l)?.strip_suffix(r)) {
                        name = inner;
                    }
                    add(name);
                }
            }
            _ => {}
        }
    }
    paths
}

// Complete only the parser's input. Try the other delimiters only if
// Markdown still sees an unmatched image opener. Prefer the outermost
// interrupted image: its title can itself contain links or image syntax.
fn parser_input(text: &str) -> String {
    let mut source = String::with_capacity(text.len() + 3);
    source.push_str(text);
    let mut best = (text.len(), "");
    for ending in [")", ">)", " \")", " ')", " ))"] {
        source.truncate(text.len());
        source.push_str(ending);
        let mut unmatched = false;
        for (event, span) in Parser::new_ext(&source, OPTIONS).into_offset_iter() {
            match event {
                Event::Text(s) if s.as_ref() == "![" => unmatched = true,
                Event::Start(Tag::Image { .. }) if span.end > text.len() && span.start < best.0 => {
                    best = (span.start, ending);
                }
                _ => {}
            }
        }
        if !unmatched { return source; }
    }
    source.truncate(text.len());
    source.push_str(best.1);
    source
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
    fn mentions_are_files_not_link_labels_or_code_blocks() {
        let text = "See (renders/front.png), `/tmp/a b.JPEG` and /abs/x.gif. renders/front.png\n\n\
            [a.png](https://site/b.png) https://site/c.webp ![d.png](preview:1)\n\n```\ne.png\n```";
        assert_eq!(mentions(text), ["renders/front.png", "/tmp/a b.JPEG", "/abs/x.gif"]);
        assert_eq!(mentions("renders[2]/front.png https://[::1]/foo.png"), ["renders[2]/front.png"]);
        assert_eq!(mentions("[v2]/tree.png [tree.png], (v3)/a.webp “{v4}/b.gif”."), ["[v2]/tree.png", "tree.png", "(v3)/a.webp", "{v4}/b.gif"]);
    }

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
        for (label, src, title) in [
            ("chart", url.to_owned(), r#""See [details](doc)""#),
            ("chart", url.to_owned(), r#""See ![details](doc)""#),
            (r"nested [link](x) \] label", url.to_owned(), r#""one ) \"two\"""#),
            ("chart", format!("<{url}>"), "'pic'"),
            ("chart", url.to_owned(), "(pic)"),
        ] {
            let prefix = format!("![{label}](");
            let text = format!("{prefix}{src} {title})");
            for n in prefix.len()..text.len() {
                let shown = prepare(&text[..n], |s| {
                    assert_eq!(s, "");
                    "fallback".into()
                });
                assert_eq!(shown, format!("{prefix}fallback)"), "{}", &text[..n]);
            }
            assert_eq!(prepare(&text, |s| { assert_eq!(s, url); "loaded".into() }), format!("{prefix}loaded)"));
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
