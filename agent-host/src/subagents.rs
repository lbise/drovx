//! Pi's delegate:tasks is a full snapshot, including a last report before removal.
//! Keep the outcome by tool call, not by task ID (a later call can resume a task).
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use ahp_types::actions::StateAction;
use serde_json::{Value, json};

use crate::{pi::text_of, steps};

#[derive(Default)]
pub struct Children {
    live: HashMap<String, Child>,
    finished: HashSet<String>,
}

#[derive(Default)]
struct Child {
    task: Value,
    file: Option<BufReader<File>>,
}

// Paths come only from Pi, never from an AHP client. Keep the verified descriptor
// open while the child works. Pi may not have written its first message yet.
fn history(parent: &Path, row: &Value) -> Option<BufReader<File>> {
    let path = Path::new(row["sessionPath"].as_str()?);
    let id = row["taskId"].as_str().filter(|s| !s.is_empty())?;
    if path.parent() != parent.parent() || path.extension()? != "jsonl" || !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut file = BufReader::new(File::open(path).ok()?);
    let mut line = String::new();
    file.read_line(&mut line).ok()?;
    let header: Value = serde_json::from_str(&line).ok()?;
    if header["type"] != "session" || header["id"] != id || header["parentSession"].as_str()? != parent.to_str()? {
        return None;
    }
    line.clear();
    file.read_line(&mut line).ok()?;
    let marker: Value = serde_json::from_str(&line).ok()?;
    (marker["type"] == "custom" && marker["customType"] == "pi-delegate").then_some(file)
}

// Only the new, complete JSONL records. Tool arguments, results, reasoning and
// images stay on the agent machine; steps get the same labels as the parent.
fn messages(file: &mut BufReader<File>, cwd: &Path, until: Option<i64>) -> Vec<Value> {
    let mut rows = vec![];
    let mut line = String::new();
    loop {
        line.clear();
        let Ok(n) = file.read_line(&mut line) else { break };
        if n == 0 { break }
        if !line.ends_with('\n') {
            let _ = file.seek_relative(-(n as i64));
            break;
        }
        let Ok(entry) = serde_json::from_str::<Value>(&line) else { continue };
        let m = &entry["message"];
        // A resumed task shares a file with its earlier calls. An earlier
        // call's history ends where Pi recorded its outcome.
        if let (Some(end), Some(at)) = (until, m["timestamp"].as_i64()) && at > end {
            break;
        }
        match m["role"].as_str() {
            Some("user") => rows.push(json!({"role":"user", "text":text_of(&m["content"])})),
            Some("assistant") => {
                for block in m["content"].as_array().into_iter().flatten() {
                    match block["type"].as_str() {
                        Some("text") => rows.push(json!({"role":"assistant", "text":block["text"]})),
                        Some("toolCall") => {
                            let name = block["name"].as_str().unwrap_or("tool");
                            let label = steps::invocation(name, &block["arguments"], cwd);
                            rows.push(json!({"role":"tool", "id":block["id"], "tool":name, "label":label}));
                        }
                        _ => {}
                    }
                }
            }
            Some("toolResult") => rows.push(json!({"role":"result", "id":m["toolCallId"], "failed":m["isError"] == true})),
            _ => {}
        }
    }
    rows
}

fn update(task: &Value, append: Vec<Value>) -> StateAction {
    StateAction::Unknown(json!({"type":"drovx/subagent", "task":task, "append":append}))
}

// Saved background tool results mean "started", not "still running". Match
// each one with its own later completion, never with a new run of that task.
fn saved(messages: &[Value]) -> Vec<Value> {
    let mut tasks = vec![];
    let mut endings = HashMap::new();
    for m in messages.iter().rev() {
        let details = &m["details"];
        let Some(id) = details["taskId"].as_str() else { continue };
        if m["role"] == "custom" && m["customType"] == "delegate-completion" {
            endings.insert(id, m);
        } else if m["role"] == "toolResult" && m["toolName"] == "delegate" {
            let mut row = json!({
                "id":m["toolCallId"], "title":details["title"], "model":details["model"], "thinking":details["thinking"],
                "startedAt":m["timestamp"], "taskId":id, "sessionPath":details["sessionPath"],
                "status":details["status"], "endedAt":m["timestamp"],
            });
            if details["background"] == true || matches!(details["status"].as_str(), Some("queued" | "running")) {
                row["status"] = "interrupted".into();
                // No verified end: cap history at the last known event without inventing a finish time.
                row["endedAt"] = Value::Null;
                if let Some(end) = endings.remove(id) {
                    row["status"] = end["details"]["status"].clone();
                    row["endedAt"] = end["timestamp"].clone();
                }
            }
            tasks.push(row);
        }
    }
    tasks
}

impl Children {
    pub fn record(&mut self, v: &Value, id: Option<&str>, parent: Option<&Path>, cwd: &Path) -> Vec<StateAction> {
        if v["type"] == "response" && v["command"] == "get_messages" {
            *self = Self::default();
            if let Some(messages) = v["data"]["messages"].as_array() {
                return self.report(&saved(messages), parent, cwd);
            }
        }
        if v["type"] == "extension_ui_request" && v["method"] == "setStatus" && v["statusKey"] == "drovx-tasks"
            && let Some(report) = v["statusText"].as_str().and_then(|s| serde_json::from_str::<Value>(s).ok())
            && id.is_some() && report["parent"].as_str() == id
            && let Some(tasks) = report["tasks"].as_array()
        {
            return self.report(tasks, parent, cwd);
        }
        vec![]
    }

    pub fn report(&mut self, tasks: &[Value], parent: Option<&Path>, cwd: &Path) -> Vec<StateAction> {
        let mut updates = vec![];
        for row in tasks {
            let Some(id) = row["id"].as_str().filter(|s| !s.is_empty()) else { continue };
            // Siblings can trigger another full snapshot before a finished
            // child disappears. Never reopen that run's file.
            if self.finished.contains(id) { continue }
            let live = matches!(row["status"].as_str(), Some("queued" | "running"));
            let task = json!({
                "id":id, "title":row["title"], "status":row["status"], "startedAt":row["startedAt"],
                "model":row["model"], "thinking":row["thinking"],
                "currentTool":row["currentTool"].as_str().filter(|_| live),
                "endedAt": (!live).then(|| row.get("endedAt").cloned().unwrap_or_else(|| jiff::Timestamp::now().as_millisecond().into())),
            });
            let mut child = self.live.remove(id).unwrap_or_default();
            if child.file.is_none() {
                child.file = parent.and_then(|p| history(p, row));
            }
            let until = row.get("endedAt").and_then(|end| end.as_i64().or_else(|| row["startedAt"].as_i64()));
            let append = child.file.as_mut().map(|f| messages(f, cwd, until)).unwrap_or_default();
            if child.task != task || !append.is_empty() {
                updates.push(update(&task, append));
            }
            if live {
                child.task = task;
                self.live.insert(id.to_owned(), child);
            } else {
                self.finished.insert(id.to_owned());
            }
        }
        self.live.retain(|id, child| {
            let present = tasks.iter().any(|row| row["id"] == *id);
            if !present {
                self.finished.insert(id.clone());
                child.task["status"] = "interrupted".into();
                child.task["endedAt"] = jiff::Timestamp::now().as_millisecond().into();
                child.task["currentTool"] = Value::Null;
                updates.push(update(&child.task, vec![]));
            }
            present
        });
        updates
    }
}
