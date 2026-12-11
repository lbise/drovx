//! The agent's questions as AHP input requests: Pi's extension dialogs (`select`, `confirm`,
//! `input`, `editor`: Pi's `rpc-extension-ui.md`) and the `ask_user` tool.
//!
//! - A dialog is one input request (`chat/inputRequested`) in the running turn, of one question:
//!   a `select` a single choice among its options (no words of Leo's own), a `confirm` a yes/no
//!   question, an `input` or `editor` a text question (the editor's text its default). A client's
//!   `chat/inputCompleted` answers it: accepted, the option's text, yes or no, or the text go to
//!   the agent (`extension_ui_response`); declined or cancelled, the dialog is cancelled.
//! - `ask_user` (herdr-chat's tool, Leo's Pi setup) reaches RPC as a run of `select` and `input`
//!   dialogs, one question at a time (ask.ts `askInTui`). The host reads the questions from the
//!   running call's arguments instead and makes one input request of them all, when the first
//!   question's `select` comes: each a single or multiple choice (context as Markdown, options
//!   with descriptions and the recommended one), Leo's own words allowed. Once he answers, the
//!   host answers the extension's dialogs for him, by position as ask.ts lays them out: each
//!   question's option rows, then a row to write words (an `input` follows), then Done (several
//!   choices, or words alone on a single choice). Dismissed, its `select` is cancelled, which
//!   dismisses the ask.
//! - A dialog the agent stops waiting for (its `timeout`), or one open when the turn ends
//!   (stopped, failed, done), is withdrawn: the host completes it as `cancel` and tells the
//!   agent so. Leo's own dismissal is `decline`. A dialog with no turn running (an extension's,
//!   between turns) is cancelled at once: AHP has nowhere to put it. So is one while only clients
//!   that cannot answer are connected (drovx before input requests, which does not say
//!   `_meta["drovx/asks"]`); with none connected, it waits for Leo.
//! - A resumed conversation's `ask_user` calls come back as their questions and answers (the
//!   tool's `details.answers`: one `{ selected, text }` per question, null when dismissed).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use ahp_types::actions::{ActionOrigin, ChatInputCompletedAction, StateAction};
use ahp_types::state::{ChatInputResponseKind, ResponsePart};
use serde_json::{Value, json};

use crate::hub::Hub;
use crate::log;
use crate::pi::act;

/// The tool whose questions become one input request.
pub const ASK_TOOL: &str = "ask_user";

/// The question ID of a dialog's one question.
const ANSWER: &str = "answer";

/// What an open request answers.
enum What {
    /// A `select`: its options' texts.
    Select(Vec<String>),
    Confirm,
    /// An `input` or an `editor`.
    Text,
    /// `ask_user` call `call`; `listed` is the rows of its `select` waiting for the answer.
    Ask { call: String, listed: Vec<String> },
}

/// An input request open in the running turn: its ID, the Pi dialog waiting on it, what it is,
/// and when the agent stops waiting.
struct Open {
    id: String,
    pi: String,
    what: What,
    deadline: Option<Instant>,
}

/// One `ask_user` question, as its arguments give it.
#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub text: String,
    pub context: Option<String>,
    pub options: Vec<Choice>,
    pub multi: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub label: String,
    pub description: Option<String>,
    pub recommended: bool,
}

/// One response to one of ask.ts's dialogs: a row of its `select`, or the words for its `input`.
#[derive(Debug, PartialEq)]
enum Step {
    Row(usize),
    Words(String),
}

/// A running `ask_user` call: its questions, whether its request was made, and, once Leo
/// answered, the responses its dialogs still get.
struct Call {
    id: String,
    questions: Vec<Question>,
    asked: bool,
    steps: Option<VecDeque<Step>>,
}

#[derive(Default)]
pub struct Dialogs {
    open: Vec<Open>,
    calls: Vec<Call>,
}

/// `ask_user`'s questions from its arguments (as ask.ts reads them), if they read.
pub fn questions(args: &Value) -> Option<Vec<Question>> {
    let list = args["questions"].as_array().filter(|l| !l.is_empty())?;
    list.iter()
        .map(|q| {
            let text = q["question"].as_str().filter(|t| !t.trim().is_empty())?.to_owned();
            let options = q["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|o| {
                    let label = o["label"].as_str().filter(|l| !l.trim().is_empty())?.to_owned();
                    let description = o["description"].as_str().filter(|d| !d.is_empty()).map(str::to_owned);
                    Some(Choice { label, description, recommended: o["recommended"] == true })
                })
                .collect();
            let context = q["context"].as_str().filter(|c| !c.trim().is_empty()).map(str::to_owned);
            Some(Question { text, context, options, multi: q["multi"] == true })
        })
        .collect()
}

/// The input request of `ask_user`'s questions: question `q{i}`, option `{j}`.
pub fn ask_request(id: &str, questions: &[Question]) -> Value {
    let questions: Vec<Value> = questions
        .iter()
        .enumerate()
        .map(|(i, q)| {
            let options: Vec<Value> = q
                .options
                .iter()
                .enumerate()
                .map(|(j, o)| {
                    let mut v = json!({ "id": j.to_string(), "label": o.label });
                    if let Some(d) = &o.description {
                        v["description"] = d.as_str().into();
                    }
                    if o.recommended {
                        v["recommended"] = true.into();
                    }
                    v
                })
                .collect();
            let kind = if q.multi { "multi-select" } else { "single-select" };
            json!({ "kind": kind, "id": format!("q{i}"), "title": q.text, "message": q.context.as_deref().unwrap_or(""), "options": options, "allowFreeformInput": true, "required": !q.multi })
        })
        .collect();
    json!({ "id": id, "questions": questions })
}

/// A dialog's input request, and what answers it.
fn dialog_request(id: &str, v: &Value) -> Option<(Value, What)> {
    let title = v["title"].as_str().unwrap_or("").to_owned();
    let (question, what) = match v["method"].as_str()? {
        "select" => {
            let options: Vec<String> = v["options"].as_array()?.iter().filter_map(|o| o.as_str().map(str::to_owned)).collect();
            let listed: Vec<Value> = options.iter().enumerate().map(|(i, o)| json!({ "id": i.to_string(), "label": o })).collect();
            (json!({ "kind": "single-select", "id": ANSWER, "title": title, "message": "", "options": listed, "required": true }), What::Select(options))
        }
        "confirm" => (json!({ "kind": "boolean", "id": ANSWER, "title": title, "message": v["message"].as_str().unwrap_or(""), "required": true }), What::Confirm),
        "input" => (json!({ "kind": "text", "id": ANSWER, "title": title, "message": "" }), What::Text),
        "editor" => {
            let mut q = json!({ "kind": "text", "id": ANSWER, "title": title, "message": "" });
            if let Some(prefill) = v["prefill"].as_str() {
                q["defaultValue"] = prefill.into();
            }
            (q, What::Text)
        }
        _ => return None,
    };
    Some((json!({ "id": id, "questions": [question] }), what))
}

/// One question's answer as Leo gave it: the option IDs chosen, his words, a yes or no.
#[derive(Default, Debug)]
struct Reply {
    chosen: Vec<String>,
    words: String,
    yes: Option<bool>,
}

/// The reply in an AHP answer (`ChatInputAnswer` as JSON); a skipped one is none.
fn reply(answer: Option<&Value>) -> Reply {
    let Some(a) = answer.filter(|a| a["state"] != "skipped") else { return Reply::default() };
    let v = &a["value"];
    let words = v["freeformValues"].as_array().map(|w| w.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n")).unwrap_or_default();
    let mut r = Reply { words, ..Reply::default() };
    match v["kind"].as_str().unwrap_or("") {
        "selected" => r.chosen = v["value"].as_str().filter(|s| !s.is_empty()).map(|s| vec![s.to_owned()]).unwrap_or_default(),
        "selected-many" => r.chosen = v["value"].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_owned)).collect(),
        "text" => r.words = v["value"].as_str().unwrap_or("").to_owned(),
        "boolean" => r.yes = v["value"].as_bool(),
        _ => {}
    }
    r
}

/// The answers to request `id`: the drafts the turn has for it, then `given` over them.
fn answers(hub: &Hub, id: &str, given: Option<&std::collections::HashMap<String, ahp_types::state::ChatInputAnswer>>) -> Value {
    let drafts = hub.chat.active_turn.iter().flat_map(|t| &t.response_parts).find_map(|p| match p {
        ResponsePart::InputRequest(r) if r.request.id == id => r.request.answers.clone(),
        _ => None,
    });
    let mut all = serde_json::to_value(drafts.unwrap_or_default()).unwrap_or_else(|_| json!({}));
    if let (Some(all), Ok(Value::Object(given))) = (all.as_object_mut(), serde_json::to_value(given.cloned().unwrap_or_default())) {
        all.extend(given);
    }
    all
}

/// The responses to ask.ts's dialogs that give `replies` (one per question), or why they cannot.
fn steps(questions: &[Question], replies: &[Reply]) -> Result<VecDeque<Step>, String> {
    let mut steps = VecDeque::new();
    for (q, r) in questions.iter().zip(replies) {
        let n = q.options.len();
        let mut rows = Vec::new();
        for id in &r.chosen {
            match id.parse::<usize>() {
                Ok(i) if i < n => rows.push(i),
                _ => return Err(format!("\"{}\" has no option {id}", q.text)),
            }
        }
        rows.sort_unstable();
        rows.dedup();
        let words = r.words.trim();
        if !q.multi && rows.len() > 1 {
            return Err(format!("\"{}\" takes one option only", q.text));
        }
        if !q.multi && rows.is_empty() && words.is_empty() {
            return Err(format!("Answer \"{}\" first: pick an option or write your own words", q.text));
        }
        // The write row, then its input.
        if !words.is_empty() {
            steps.push_back(Step::Row(n));
            steps.push_back(Step::Words(words.to_owned()));
        }
        if q.multi {
            steps.extend(rows.iter().map(|&i| Step::Row(i)));
            steps.push_back(Step::Row(n + 1));
        } else {
            // An option, or Done ("Send your words as the answer").
            steps.push_back(Step::Row(rows.first().copied().unwrap_or(n + 1)));
        }
    }
    Ok(steps)
}

/// Pi's response to dialog `pi` for `step`, or `None` when the dialog is not the one expected.
fn play(pi: &str, method: &str, listed: &[String], step: &Step) -> Option<Value> {
    match (method, step) {
        ("select", Step::Row(i)) => listed.get(*i).map(|row| json!({ "type": "extension_ui_response", "id": pi, "value": row })),
        ("input", Step::Words(w)) => Some(json!({ "type": "extension_ui_response", "id": pi, "value": w })),
        _ => None,
    }
}

fn cancelled(pi: &str) -> Value {
    json!({ "type": "extension_ui_response", "id": pi, "cancelled": true })
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|o| o.as_str().map(str::to_owned)).collect()
}

impl Dialogs {
    /// A tool call starts running: an `ask_user` call's questions are kept for its dialogs.
    pub fn call_started(&mut self, id: &str, name: &str, args: &Value) {
        if name != ASK_TOOL {
            return;
        }
        if let Some(questions) = questions(args) {
            self.calls.push(Call { id: id.to_owned(), questions, asked: false, steps: None });
        }
    }

    /// A tool call ended: an `ask_user` call's request still open is withdrawn.
    pub fn call_ended(&mut self, hub: &mut Hub, id: &str, out: &dyn Fn(Value)) {
        self.calls.retain(|c| c.id != id);
        let gone: Vec<String> = self.open.iter().filter(|o| matches!(&o.what, What::Ask { call, .. } if call == id)).map(|o| o.id.clone()).collect();
        for request in gone {
            self.withdraw(hub, &request, out);
        }
    }

    /// An `extension_ui_request` from the agent (dialogs only; the rest are not shown).
    pub fn request(&mut self, hub: &mut Hub, v: &Value, out: &dyn Fn(Value)) {
        let (method, pi) = (v["method"].as_str().unwrap_or(""), v["id"].as_str().unwrap_or("").to_owned());
        if !matches!(method, "select" | "confirm" | "input" | "editor") {
            return;
        }
        let title = v["title"].as_str().unwrap_or("");
        if hub.chat.active_turn.is_none() {
            log(&format!("dialog cancelled (no turn to show it in): {title}"));
            return out(cancelled(&pi));
        }
        let listed = strings(&v["options"]);
        // An ask Leo answered: its next dialog gets the next response.
        if let Some(call) = self.calls.iter_mut().rev().find(|c| c.steps.is_some()) {
            let steps = call.steps.as_mut().expect("answered");
            let response = steps.pop_front().and_then(|step| play(&pi, method, &listed, &step));
            if response.is_none() {
                log(&format!("error: {ASK_TOOL} asked what drovx did not expect ({method} {title:?}): dismissed"));
                call.steps = Some(VecDeque::new());
            }
            return out(response.unwrap_or_else(|| cancelled(&pi)));
        }
        if !hub.can_ask() {
            log(&format!("dialog cancelled (the drovx connected cannot answer it; update it): {title}"));
            return out(cancelled(&pi));
        }
        let deadline = v["timeout"].as_u64().map(|ms| Instant::now() + Duration::from_millis(ms));
        // The first question of an ask_user call: the ask, all its questions at once.
        let ask = self.calls.iter_mut().rev().find(|c| {
            let q = &c.questions[0];
            !c.asked && method == "select" && title.contains(&q.text) && listed.len() > q.options.len() && q.options.iter().zip(&listed).all(|(o, row)| row.contains(&o.label))
        });
        if let Some(call) = ask {
            call.asked = true;
            let id = format!("ask-{}", call.id);
            log(&format!("asks: {}", call.questions.iter().map(|q| q.text.as_str()).collect::<Vec<_>>().join(" · ")));
            let request = ask_request(&id, &call.questions);
            hub.emit(&hub.chat_uri.clone(), act(json!({ "type": "chat/inputRequested", "request": request })), None);
            self.open.push(Open { id, pi, what: What::Ask { call: call.id.clone(), listed }, deadline });
            return;
        }
        let id = format!("dialog-{pi}");
        let Some((request, what)) = dialog_request(&id, v) else { return out(cancelled(&pi)) };
        log(&format!("asks: {}", title.lines().next().unwrap_or("")));
        hub.emit(&hub.chat_uri.clone(), act(json!({ "type": "chat/inputRequested", "request": request })), None);
        self.open.push(Open { id, pi, what, deadline });
    }

    /// A client's `chat/inputCompleted`: published, and the agent answered; refused (the request
    /// stays open) when it is not an open request or the answer does not fit it.
    pub fn answer(&mut self, hub: &mut Hub, action: StateAction, origin: Option<ActionOrigin>, a: &ChatInputCompletedAction, out: &dyn Fn(Value)) {
        let chat = hub.chat_uri.clone();
        let Some(at) = self.open.iter().position(|o| o.id == a.request_id) else {
            hub.reject(&chat, action, origin, &format!("There is no open question {}: it was answered or withdrawn", a.request_id));
            return;
        };
        let open = &self.open[at];
        if a.response != ChatInputResponseKind::Accept {
            let open = self.open.remove(at);
            log("dismissed the question");
            hub.emit(&chat, action, origin);
            if let What::Ask { call, .. } = &open.what {
                self.calls.retain(|c| &c.id != call);
            }
            return out(cancelled(&open.pi));
        }
        let all = answers(hub, &a.request_id, a.answers.as_ref());
        let response = match &open.what {
            What::Select(options) => {
                let r = reply(all.get(ANSWER));
                match r.chosen.first().and_then(|id| id.parse::<usize>().ok()).and_then(|i| options.get(i)) {
                    Some(option) => Ok(json!({ "type": "extension_ui_response", "id": open.pi, "value": option })),
                    None => Err("Choose one of the options".to_owned()),
                }
            }
            What::Confirm => match reply(all.get(ANSWER)).yes {
                Some(yes) => Ok(json!({ "type": "extension_ui_response", "id": open.pi, "confirmed": yes })),
                None => Err("Answer yes or no".to_owned()),
            },
            What::Text => Ok(json!({ "type": "extension_ui_response", "id": open.pi, "value": reply(all.get(ANSWER)).words })),
            What::Ask { call, listed } => {
                let Some(c) = self.calls.iter_mut().find(|c| &c.id == call) else {
                    hub.reject(&chat, action, origin, "The agent no longer waits for this answer");
                    return;
                };
                let replies: Vec<Reply> = (0..c.questions.len()).map(|i| reply(all.get(format!("q{i}")))).collect();
                steps(&c.questions, &replies).and_then(|mut steps| {
                    let first = steps.pop_front().and_then(|s| play(&open.pi, "select", listed, &s)).ok_or_else(|| "The agent's question changed; dismiss it".to_owned())?;
                    c.steps = Some(steps);
                    Ok(first)
                })
            }
        };
        match response {
            Ok(response) => {
                self.open.remove(at);
                log("answered the question");
                hub.emit(&chat, action, origin);
                out(response);
            }
            Err(why) => {
                hub.reject(&chat, action, origin, &why);
            }
        }
    }

    /// A client's `chat/inputAnswerChanged` (a draft): published while the request is open.
    pub fn draft(&mut self, hub: &mut Hub, action: StateAction, origin: Option<ActionOrigin>, request: &str) {
        let chat = hub.chat_uri.clone();
        if self.open.iter().any(|o| o.id == request) {
            hub.emit(&chat, action, origin);
        } else {
            hub.reject(&chat, action, origin, &format!("There is no open question {request}"));
        }
    }

    /// Withdraws request `id`: completed as `cancel`, and the agent's dialog cancelled.
    fn withdraw(&mut self, hub: &mut Hub, id: &str, out: &dyn Fn(Value)) {
        let Some(at) = self.open.iter().position(|o| o.id == id) else { return };
        let open = self.open.remove(at);
        hub.emit(&hub.chat_uri.clone(), act(json!({ "type": "chat/inputCompleted", "requestId": open.id, "response": "cancel" })), None);
        out(cancelled(&open.pi));
    }

    /// The turn ends: every open request is withdrawn, and the asks forgotten.
    pub fn end_turn(&mut self, hub: &mut Hub, out: &dyn Fn(Value)) {
        let ids: Vec<String> = self.open.iter().map(|o| o.id.clone()).collect();
        for id in ids {
            log("withdrew the question: the turn ended");
            self.withdraw(hub, &id, out);
        }
        self.calls.clear();
    }

    /// Whether a request waits on a timeout.
    pub fn timed(&self) -> bool {
        self.open.iter().any(|o| o.deadline.is_some())
    }

    /// Withdraws the requests whose dialogs the agent stopped waiting for.
    pub fn expire(&mut self, hub: &mut Hub, out: &dyn Fn(Value)) {
        let now = Instant::now();
        let ids: Vec<String> = self.open.iter().filter(|o| o.deadline.is_some_and(|d| d <= now)).map(|o| o.id.clone()).collect();
        for id in ids {
            log("withdrew the question: the agent stopped waiting");
            self.withdraw(hub, &id, out);
        }
    }
}

/// A resumed conversation's `ask_user` call `call` in turn `turn` (running): its questions and
/// how Leo answered (`answers`, the tool's `details.answers`: replies by label, null when
/// dismissed), as the chat had them.
pub fn past_ask(hub: &mut Hub, call: &str, args: &Value, answers: &Value) {
    let Some(questions) = questions(args) else { return };
    let id = format!("ask-{call}");
    let chat = hub.chat_uri.clone();
    hub.emit(&chat, act(json!({ "type": "chat/inputRequested", "request": ask_request(&id, &questions) })), None);
    let Some(replies) = answers.as_array() else {
        hub.emit(&chat, act(json!({ "type": "chat/inputCompleted", "requestId": id, "response": "decline" })), None);
        return;
    };
    let mut given = serde_json::Map::new();
    for (i, (q, r)) in questions.iter().zip(replies).enumerate() {
        let labels = strings(&r["selected"]);
        let ids: Vec<String> = q.options.iter().enumerate().filter(|(_, o)| labels.contains(&o.label)).map(|(j, _)| j.to_string()).collect();
        let mut value = if q.multi { json!({ "kind": "selected-many", "value": ids }) } else { json!({ "kind": "selected", "value": ids.first().cloned().unwrap_or_default() }) };
        if let Some(words) = r["text"].as_str().filter(|w| !w.is_empty()) {
            value["freeformValues"] = json!([words]);
        }
        given.insert(format!("q{i}"), json!({ "state": "submitted", "value": value }));
    }
    hub.emit(&chat, act(json!({ "type": "chat/inputCompleted", "requestId": id, "response": "accept", "answers": given })), None);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two() -> Vec<Question> {
        questions(&json!({ "questions": [
            { "question": "Which?", "options": [{ "label": "A" }, { "label": "B" }] },
            { "question": "Checks?", "multi": true, "options": [{ "label": "Lint" }, { "label": "Tests" }, { "label": "Types" }] },
        ] }))
        .unwrap()
    }

    fn r(chosen: &[&str], words: &str) -> Reply {
        Reply { chosen: chosen.iter().map(|s| s.to_string()).collect(), words: words.into(), yes: None }
    }

    #[test]
    fn an_answer_plays_as_ask_ts_lays_out_its_dialogs() {
        let s = steps(&two(), &[r(&["1"], "because"), r(&["2", "0"], "")]).unwrap();
        // Q1: the write row (2), its words, option B; Q2: Lint, Types, Done (3 + 1).
        assert_eq!(Vec::from(s), [Step::Row(2), Step::Words("because".into()), Step::Row(1), Step::Row(0), Step::Row(2), Step::Row(4)]);
        let s = steps(&two(), &[r(&[], "my own"), r(&[], "")]).unwrap();
        assert_eq!(Vec::from(s), [Step::Row(2), Step::Words("my own".into()), Step::Row(3), Step::Row(4)], "words alone send with Done");
    }

    #[test]
    fn an_answer_that_does_not_fit_says_why() {
        assert!(steps(&two(), &[r(&[], ""), r(&[], "")]).unwrap_err().contains("Which?"));
        assert!(steps(&two(), &[r(&["0", "1"], ""), r(&[], "")]).unwrap_err().contains("one option"));
        assert!(steps(&two(), &[r(&["9"], ""), r(&[], "")]).unwrap_err().contains("no option 9"));
    }
}
