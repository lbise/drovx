//! The conversation's tree as the chat's `/tree` shows it: Leo's messages on every branch, from
//! Pi's `get_tree` (every entry of the conversation file, each with its children, and the leaf).
//!
//! Each of Leo's messages is a row, in reading order: a message's replies (the next messages of
//! Leo's after it) follow it, indented only where the conversation branches (as Pi's /tree draws
//! it), the branch the conversation is on last, so the newest message on it ends the list. Rows
//! say whether they are on that branch, which one is the last there (`here`), and Pi's label.

use serde_json::{Value, json};

/// One of Leo's messages and the messages of his after it.
struct Node<'a> {
    entry: &'a Value,
    label: Option<&'a str>,
    children: Vec<Node<'a>>,
    /// The branch the conversation is on goes through it.
    on_path: bool,
}

fn is_user(entry: &Value) -> bool {
    entry["type"] == "message" && entry["message"]["role"] == "user"
}

/// The text of a Pi message's `content`: a string, or text blocks.
fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

/// Leo's messages under `nodes` (Pi's tree nodes), each with his messages under it; `path`: the
/// IDs from the root to the leaf.
fn users<'a>(nodes: &'a [Value], path: &[&str]) -> Vec<Node<'a>> {
    let mut out = Vec::new();
    for n in nodes {
        let children = users(n["children"].as_array().map(Vec::as_slice).unwrap_or_default(), path);
        if is_user(&n["entry"]) {
            let on_path = n["entry"]["id"].as_str().is_some_and(|id| path.contains(&id));
            out.push(Node { entry: &n["entry"], label: n["label"].as_str(), children, on_path });
        } else {
            out.extend(children);
        }
    }
    out
}

/// The entries from the root to `leaf`, by ID.
fn path_to<'a>(nodes: &'a [Value], leaf: &str, path: &mut Vec<&'a str>) -> bool {
    for n in nodes {
        let Some(id) = n["entry"]["id"].as_str() else { continue };
        path.push(id);
        if id == leaf || path_to(n["children"].as_array().map(Vec::as_slice).unwrap_or_default(), leaf, path) {
            return true;
        }
        path.pop();
    }
    false
}

fn flatten(nodes: &mut [Node], depth: usize, out: &mut Vec<Value>) {
    // The branch the conversation is on last; else in the order they were written.
    let at = |n: &Node| n.entry["timestamp"].as_str().unwrap_or("").to_owned();
    nodes.sort_by_key(|n| (n.on_path, at(n)));
    for n in nodes {
        let entry = n.entry;
        let at = entry["timestamp"].as_str().and_then(|t| t.parse::<jiff::Timestamp>().ok()).map(|t| t.as_millisecond());
        let here = n.on_path && !n.children.iter().any(|c| c.on_path);
        out.push(json!({
            "entryId": entry["id"], "text": text_of(&entry["message"]["content"]), "depth": depth,
            "onPath": n.on_path, "here": here, "label": n.label, "at": at,
        }));
        // Replies indent only where the conversation branches.
        let next = if n.children.len() > 1 { depth + 1 } else { depth };
        flatten(&mut n.children, next, out);
    }
}

/// `get_tree`'s `data` (`tree`, `leafId`) as the chat's rows: `{ entryId, text, depth, onPath,
/// here, label, at }`.
pub fn rows(data: &Value) -> Vec<Value> {
    let tree = data["tree"].as_array().map(Vec::as_slice).unwrap_or_default();
    let mut path = Vec::new();
    if let Some(leaf) = data["leafId"].as_str() {
        path_to(tree, leaf, &mut path);
    }
    let mut nodes = users(tree, &path);
    let mut out = Vec::new();
    flatten(&mut nodes, 0, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, parent: Option<&str>, role: &str, text: &str, minute: u32) -> Value {
        json!({ "type": "message", "id": id, "parentId": parent, "timestamp": format!("2026-12-12T10:{minute:02}:00Z"),
            "message": { "role": role, "content": [{ "type": "text", "text": text }] } })
    }

    fn node(entry: Value, children: Vec<Value>) -> Value {
        json!({ "entry": entry, "children": children })
    }

    fn said(rows: &[Value]) -> Vec<(String, u64, bool, bool)> {
        rows.iter().map(|r| (r["text"].as_str().unwrap().to_owned(), r["depth"].as_u64().unwrap(), r["onPath"] == true, r["here"] == true)).collect()
    }

    #[test]
    fn a_conversation_without_branches_is_one_column_of_leos_messages() {
        let tree = node(entry("u1", None, "user", "fix the build", 0), vec![
            node(entry("a1", Some("u1"), "assistant", "Done.", 1), vec![
                node(entry("u2", Some("a1"), "user", "and the tests?", 2), vec![node(entry("a2", Some("u2"), "assistant", "Green.", 3), vec![])]),
            ]),
        ]);
        let rows = rows(&json!({ "tree": [tree], "leafId": "a2" }));
        let s = |t: &str, d, p, h| (t.to_owned(), d, p, h);
        assert_eq!(said(&rows), [s("fix the build", 0, true, false), s("and the tests?", 0, true, true)]);
        assert_eq!(rows[1]["at"], 1_797_069_720_000i64);
        assert_eq!(rows[1]["entryId"], "u2");
    }

    #[test]
    fn branches_indent_and_the_one_the_conversation_is_on_comes_last() {
        // u1 → a1 → { u2 (newer, left) → a2, u3 (older, on it) → a3 → u4 }, with a label on u3.
        let mut on = node(entry("u3", Some("a1"), "user", "try tabs", 4), vec![
            node(entry("a3", Some("u3"), "assistant", "Tabs.", 5), vec![node(entry("u4", Some("a3"), "user", "good", 6), vec![])]),
        ]);
        on["label"] = json!("tabs");
        let left = node(entry("u2", Some("a1"), "user", "try spaces", 7), vec![node(entry("a2", Some("u2"), "assistant", "Spaces.", 8), vec![])]);
        let tree = node(entry("u1", None, "user", "indent it", 0), vec![node(entry("a1", Some("u1"), "assistant", "How?", 1), vec![left, on])]);
        let rows = rows(&json!({ "tree": [tree], "leafId": "u4" }));
        let s = |t: &str, d, p, h| (t.to_owned(), d, p, h);
        assert_eq!(said(&rows), [s("indent it", 0, true, false), s("try spaces", 1, false, false), s("try tabs", 1, true, false), s("good", 1, true, true)]);
        assert_eq!(rows[2]["label"], "tabs");
    }

    #[test]
    fn an_empty_conversation_has_no_rows() {
        assert!(rows(&json!({ "tree": [], "leafId": null })).is_empty());
    }
}
