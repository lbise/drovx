//! The agent's questions as the chat reads them: AHP input requests (agent-host's `dialogs.rs`
//! makes them from Pi's dialogs and `ask_user`), and Leo's answers back as AHP answers.
//!
//! The chat sees each request as `{ id, questions, state, answers }`: each question `{ id, kind,
//! title, message, options, freeform, defaultValue }`, `kind` `single` (one option), `multi`
//! (several) or `text` (words only); a yes/no question is a single choice of Yes and No. `state`
//! is `open`, `answered`, `dismissed` (Leo declined) or `withdrawn` (the agent stopped waiting, or
//! the turn ended); `answers` has one `{ selected: [label], text }` per question.
//!
//! The chat answers with one `{ selected: [option ID], text }` per question, in order
//! ([`answers`]).

use ahp_types::state::{ChatInputRequest, ChatInputResponseKind, InputRequestResponsePart};
use serde_json::{Value, json};

/// The options of a yes/no question.
const YES: &str = "yes";
const NO: &str = "no";

/// A question as wire JSON (its fields whatever its kind).
fn questions(request: &ChatInputRequest) -> Vec<Value> {
    request.questions.iter().flatten().filter_map(|q| serde_json::to_value(q).ok()).collect()
}

/// A question as the chat reads it.
fn question(q: &Value) -> Value {
    let wire = q["kind"].as_str().unwrap_or("");
    let (kind, options, freeform) = match wire {
        "single-select" | "multi-select" => {
            let options: Vec<Value> = q["options"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|o| json!({ "id": o["id"], "label": o["label"], "description": o["description"], "recommended": o["recommended"] == true }))
                .collect();
            (if wire == "multi-select" { "multi" } else { "single" }, options, q["allowFreeformInput"] == true)
        }
        "boolean" => ("single", vec![json!({ "id": YES, "label": "Yes" }), json!({ "id": NO, "label": "No" })], false),
        _ => ("text", vec![], true),
    };
    json!({
        "id": q["id"], "kind": kind, "title": q["title"].as_str().filter(|t| !t.is_empty()).or(q["message"].as_str()).unwrap_or(""),
        "message": if q["title"].as_str().is_some_and(|t| !t.is_empty()) { q["message"].clone() } else { Value::Null },
        "options": options, "freeform": freeform, "defaultValue": q["defaultValue"].as_str(),
    })
}

/// What Leo answered to question `q` (wire JSON): the labels chosen and his words.
fn answered(q: &Value, answer: Option<&Value>) -> Value {
    let v = answer.map(|a| &a["value"]).unwrap_or(&Value::Null);
    let label = |id: &str| q["options"].as_array().into_iter().flatten().find(|o| o["id"] == id).and_then(|o| o["label"].as_str()).unwrap_or(id).to_owned();
    let words = v["freeformValues"].as_array().map(|w| w.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n")).unwrap_or_default();
    let (selected, text) = match v["kind"].as_str().unwrap_or("") {
        "selected" => (v["value"].as_str().filter(|s| !s.is_empty()).map(|id| vec![label(id)]).unwrap_or_default(), words),
        "selected-many" => (v["value"].as_array().into_iter().flatten().filter_map(Value::as_str).map(label).collect(), words),
        "boolean" => (vec![if v["value"] == true { "Yes" } else { "No" }.to_owned()], words),
        "text" => (vec![], v["value"].as_str().unwrap_or("").to_owned()),
        _ => (vec![], String::new()),
    };
    json!({ "selected": selected, "text": text })
}

/// An input request as the chat reads it.
pub fn describe(part: &InputRequestResponsePart) -> Value {
    let wire = questions(&part.request);
    let answers = serde_json::to_value(&part.request.answers).unwrap_or(Value::Null);
    let state = match part.response {
        None => "open",
        Some(ChatInputResponseKind::Accept) => "answered",
        Some(ChatInputResponseKind::Decline) => "dismissed",
        Some(ChatInputResponseKind::Cancel) => "withdrawn",
    };
    let replies: Vec<Value> = wire.iter().map(|q| answered(q, q["id"].as_str().and_then(|id| answers.get(id)))).collect();
    json!({ "id": part.request.id, "questions": wire.iter().map(question).collect::<Vec<_>>(), "state": state, "answers": replies })
}

/// Leo's `replies` (one `{ selected: [option ID], text }` per question, in order) as the AHP
/// answers to `request`, by question ID; Err says what is missing.
pub fn answers(request: &ChatInputRequest, replies: &Value) -> Result<Value, String> {
    let mut out = serde_json::Map::new();
    for (i, q) in questions(request).iter().enumerate() {
        let r = &replies[i];
        let chosen: Vec<String> = r["selected"].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_owned)).collect();
        let text = r["text"].as_str().unwrap_or("").trim_end().to_owned();
        let title = q["title"].as_str().filter(|t| !t.is_empty()).or(q["message"].as_str()).unwrap_or("the question");
        let freeform = |mut v: Value| {
            if !text.trim().is_empty() {
                v["freeformValues"] = json!([text.trim()]);
            }
            v
        };
        let value = match q["kind"].as_str().unwrap_or("") {
            "single-select" => {
                if chosen.is_empty() && text.trim().is_empty() {
                    return Err(format!("Answer \"{title}\" first"));
                }
                freeform(json!({ "kind": "selected", "value": chosen.first().cloned().unwrap_or_default() }))
            }
            "multi-select" => freeform(json!({ "kind": "selected-many", "value": chosen })),
            "boolean" => match chosen.first().map(String::as_str) {
                Some(YES) => json!({ "kind": "boolean", "value": true }),
                Some(NO) => json!({ "kind": "boolean", "value": false }),
                _ => return Err(format!("Answer \"{title}\" first: yes or no")),
            },
            _ => json!({ "kind": "text", "value": text }),
        };
        let Some(id) = q["id"].as_str() else { continue };
        out.insert(id.to_owned(), json!({ "state": "submitted", "value": value }));
    }
    Ok(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(request: Value, response: Option<&str>) -> InputRequestResponsePart {
        let mut p = json!({ "request": request });
        if let Some(r) = response {
            p["response"] = r.into();
        }
        serde_json::from_value(p).unwrap()
    }

    fn ask() -> Value {
        json!({ "id": "ask-a1", "questions": [
            { "kind": "single-select", "id": "q0", "title": "Which database?", "message": "We need **transactions**.", "allowFreeformInput": true, "required": true,
              "options": [{ "id": "0", "label": "Postgres", "description": "The one we run", "recommended": true }, { "id": "1", "label": "SQLite" }] },
            { "kind": "multi-select", "id": "q1", "title": "Which checks?", "message": "", "allowFreeformInput": true,
              "options": [{ "id": "0", "label": "Lint" }, { "id": "1", "label": "Tests" }] },
        ] })
    }

    #[test]
    fn an_open_ask_reads_as_its_questions_and_options() {
        let d = describe(&part(ask(), None));
        assert_eq!(d["state"], "open");
        let q = &d["questions"][0];
        assert_eq!((q["kind"].as_str(), q["title"].as_str(), q["message"].as_str()), (Some("single"), Some("Which database?"), Some("We need **transactions**.")));
        assert_eq!(q["options"][0], json!({ "id": "0", "label": "Postgres", "description": "The one we run", "recommended": true }));
        assert_eq!(q["freeform"], true);
        assert_eq!(d["questions"][1]["kind"], "multi");
    }

    #[test]
    fn replies_become_answers_and_read_back_as_labels_and_words() {
        let request = part(ask(), None).request;
        let replies = json!([{ "selected": ["1"], "text": "for tests " }, { "selected": ["0", "1"], "text": "" }]);
        let a = answers(&request, &replies).unwrap();
        assert_eq!(a["q0"], json!({ "state": "submitted", "value": { "kind": "selected", "value": "1", "freeformValues": ["for tests"] } }));
        assert_eq!(a["q1"], json!({ "state": "submitted", "value": { "kind": "selected-many", "value": ["0", "1"] } }));
        let mut done = ask();
        done["answers"] = a;
        let d = describe(&part(done, Some("accept")));
        assert_eq!(d["state"], "answered");
        assert_eq!(d["answers"], json!([{ "selected": ["SQLite"], "text": "for tests" }, { "selected": ["Lint", "Tests"], "text": "" }]));
        assert!(answers(&request, &json!([{ "selected": [], "text": "" }, {}])).unwrap_err().contains("Which database?"), "a single choice needs an answer");
        assert_eq!(answers(&request, &json!([{ "selected": [], "text": "mine" }, {}])).unwrap()["q0"]["value"]["value"], "", "words alone");
    }

    #[test]
    fn a_yes_no_question_is_a_choice_of_yes_and_no() {
        let request = json!({ "id": "dialog-1", "questions": [{ "kind": "boolean", "id": "answer", "title": "Clear?", "message": "All lost." }] });
        let d = describe(&part(request.clone(), None));
        let labels: Vec<&str> = d["questions"][0]["options"].as_array().unwrap().iter().map(|o| o["label"].as_str().unwrap()).collect();
        assert_eq!(labels, ["Yes", "No"]);
        let a = answers(&part(request, None).request, &json!([{ "selected": ["no"], "text": "" }])).unwrap();
        assert_eq!(a["answer"]["value"], json!({ "kind": "boolean", "value": false }));
    }

    #[test]
    fn a_dismissed_or_withdrawn_request_says_so() {
        assert_eq!(describe(&part(ask(), Some("decline")))["state"], "dismissed");
        assert_eq!(describe(&part(ask(), Some("cancel")))["state"], "withdrawn");
    }
}
