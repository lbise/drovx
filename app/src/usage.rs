//! Local Pi subscriptions, shared by the Usage tab and the workspace footer. Only the
//! normalized readings cross into JS. Pi owns login and refresh; never write its auth file.
use jiff::Timestamp;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

pub static SNAPSHOT: Mutex<Value> = Mutex::new(Value::Null);
static REFRESH: OnceLock<mpsc::SyncSender<Option<String>>> = OnceLock::new();
const INTERVAL: Duration = Duration::from_secs(120);

pub fn refresh(id: Option<String>) {
    if let Some(tx) = REFRESH.get() {
        let _ = tx.try_send(id);
    }
}

fn publish(snapshot: Value) {
    *SNAPSHOT.lock().unwrap() = snapshot;
    crate::request(crate::Request::UsageChanged);
}

fn now() -> i64 {
    Timestamp::now().as_millisecond()
}

#[derive(Default)]
struct Cache {
    credential: u64,
    reading: Value,
    retry_at: Option<Instant>,
}

pub fn start() {
    let (tx, rx) = mpsc::sync_channel(4);
    if REFRESH.set(tx).is_err() { return; }
    std::thread::spawn(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(12)))
            .max_redirects(0).http_status_as_error(false).build().into();
        let dir = std::env::var_os("PI_CODING_AGENT_DIR").map(PathBuf::from).unwrap_or_else(|| crate::home().join(".pi/agent"));
        let mut cache = HashMap::new();
        let mut only = None;
        let mut next = Instant::now();
        loop {
            if only.is_none() { next = Instant::now() + INTERVAL; }
            match read_auth(&dir.join("auth.json")) {
                Ok(auth) => {
                    let settings = std::fs::read(dir.join("settings.json")).ok().and_then(|s| serde_json::from_slice::<Value>(&s).ok()).unwrap_or_default();
                    let cap = settings["usage"]["copilotCreditCap"].as_f64().filter(|n| *n > 0.);
                    update(&auth, &mut cache, only.as_deref(), |id, entry| fetch(&agent, id, entry, cap));
                }
                Err(()) => publish(json!({"providers": [], "error": "Cannot read Pi’s auth.json. Check the file and its permissions."})),
            }
            only = rx.recv_timeout(next.saturating_duration_since(Instant::now())).ok().flatten();
        }
    });
}

fn read_auth(path: &std::path::Path) -> Result<Value, ()> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes).ok().filter(Value::is_object).ok_or(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(_) => Err(()),
    }
}

const PROVIDERS: [(&str, &str, &str); 4] = [
    ("anthropic", "Anthropic", "https://claude.ai/settings/usage"),
    ("openai-codex", "Codex", "https://chatgpt.com/codex/settings/usage"),
    ("openai", "OpenAI", "https://chatgpt.com/settings/usage"),
    ("github-copilot", "Copilot", "https://github.com/settings/billing/usage"),
];

fn api_key(id: &str) -> bool {
    let name = match id {
        "anthropic" => "ANTHROPIC_API_KEY",
        "openai" => "OPENAI_API_KEY",
        _ => return false,
    };
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}

fn update(auth: &Value, cache: &mut HashMap<&'static str, Cache>, only: Option<&str>, fetch: impl Fn(&str, &Value) -> Result<Value, Failure> + Sync) {
    let mut rows = vec![];
    let mut requests = vec![];
    for (id, name, link) in PROVIDERS {
        let entry = &auth[id];
        if entry.is_null() && !api_key(id) {
            cache.remove(id);
            continue;
        }
        // A stale reading must never follow a login change.
        let mut hash = DefaultHasher::new();
        entry.hash(&mut hash);
        let key = hash.finish();
        let state = cache.entry(id).or_default();
        if state.credential != key || state.reading.is_null() {
            *state = Cache { credential: key, reading: json!({"id":id, "name":name, "link":link, "windows":[]}), retry_at: None };
        }
        let row = &mut state.reading;
        if entry.is_null() || entry["type"] == "api_key" {
            row["note"] = json!("API key · Subscription limits unavailable");
            row["link"] = json!(if id == "anthropic" { "https://platform.claude.com/usage" } else { "https://platform.openai.com/usage" });
        } else if entry["type"] != "oauth" {
            row["error"] = json!("Unsupported Pi credential");
        } else if id == "openai" {
            // Pi's ChatGPT login is scoped to api.openai.com, not the Codex usage endpoint.
            row["note"] = if auth["openai-codex"]["type"] == "oauth" {
                json!("View app limits in ChatGPT · Codex limits are shown separately")
            } else {
                json!("View app limits in ChatGPT · For Codex bars, run /login openai-codex in Pi")
            };
        } else if id == "github-copilot" && entry["enterpriseUrl"].as_str().is_some_and(|s| !s.is_empty() && s != "github.com") {
            row["note"] = json!("Check usage on your GitHub Enterprise host");
            row["link"] = Value::Null;
        } else if state.retry_at.is_none_or(|at| Instant::now() >= at) && (only.is_none_or(|s| s == id) || (row["at"].is_null() && row["error"].is_null())) {
            row["loading"] = json!(true);
            requests.push((rows.len(), id, entry));
        }
        rows.push(row.clone());
    }
    publish(json!({"providers":rows}));
    std::thread::scope(|scope| {
        let (tx, rx) = mpsc::channel();
        for (index, id, entry) in requests {
            let tx = tx.clone();
            let fetch = &fetch;
            scope.spawn(move || {
                let _ = tx.send((index, id, fetch(id, entry)));
            });
        }
        drop(tx);
        for (index, id, result) in rx {
            let state = cache.get_mut(id).unwrap();
            state.finish(result);
            rows[index] = state.reading.clone();
            publish(json!({"providers":rows}));
        }
    });
}

#[derive(Debug)]
struct Failure(&'static str, Option<Duration>);
const LOGIN: Failure = Failure("Sign in again with Pi’s /login", None);
const INVALID: Failure = Failure("Provider returned no readable limits", None);

impl Cache {
    fn finish(&mut self, result: Result<Value, Failure>) {
        self.reading["loading"] = json!(false);
        match result {
            Ok(data) => {
                self.reading["windows"] = data["windows"].clone();
                self.reading["note"] = data["note"].clone();
                self.reading["plan"] = data["plan"].clone();
                self.reading["at"] = json!(now());
                self.reading["error"] = Value::Null;
                self.retry_at = None;
            }
            Err(Failure(message, wait)) => {
                self.reading["error"] = json!(message);
                self.retry_at = wait.and_then(|d| Instant::now().checked_add(d));
            }
        }
    }
}

fn fetch(agent: &ureq::Agent, id: &str, entry: &Value, cap: Option<f64>) -> Result<Value, Failure> {
    let token = if id == "github-copilot" {
        // Pi's Copilot access token is for inference. Its refresh field is the GitHub OAuth token.
        &entry["refresh"]
    } else {
        if entry["expires"].as_f64().is_some_and(|t| t <= now() as f64) {
            return Err(Failure("Login expired · Use this provider in Pi to refresh", None));
        }
        &entry["access"]
    };
    let token = token.as_str().filter(|s| !s.is_empty()).ok_or(LOGIN)?;
    let request = match id {
        "anthropic" if token.starts_with("sk-ant-oat") => agent.get("https://api.anthropic.com/api/oauth/usage")
            .header("anthropic-beta", "oauth-2025-04-20"),
        "openai-codex" => agent.get("https://chatgpt.com/backend-api/wham/usage")
            .header("chatgpt-account-id", entry["accountId"].as_str().ok_or(LOGIN)?)
            .header("originator", "pi"),
        "github-copilot" => agent.get("https://api.github.com/copilot_internal/user")
            .header("Editor-Version", "vscode/1.107.0").header("Editor-Plugin-Version", "copilot-chat/0.35.0")
            .header("Copilot-Integration-Id", "vscode-chat"),
        _ => return Err(LOGIN),
    };
    let mut response = request.header("Accept", "application/json").header("User-Agent", concat!("drovx/", env!("CARGO_PKG_VERSION")))
        .header("Authorization", format!("Bearer {token}")).call().map_err(|_| Failure("Cannot reach provider", None))?;
    match response.status().as_u16() {
        200 => (),
        401 => return Err(LOGIN),
        403 => return Err(Failure("This login cannot read usage", None)),
        429 => {
            let wait = response.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|s| {
                s.parse::<u64>().ok().or_else(|| {
                    let at = jiff::fmt::rfc2822::DateTimeParser::new().parse_timestamp(s).ok()?;
                    Some(((at.as_millisecond() - now()).max(0) as u64).div_ceil(1000))
                })
            }).unwrap_or(300);
            return Err(Failure("Rate limited · Retrying automatically", Some(Duration::from_secs(wait.max(60)))));
        }
        _ => return Err(Failure("Provider unavailable", None)),
    }
    let bytes = response.body_mut().with_config().limit(512 * 1024).read_to_vec().map_err(|_| INVALID)?;
    let data = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    parse(id, &data, cap)
}

fn number(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.parse().ok()).filter(|n| n.is_finite() && *n >= 0.)
}

fn time(v: &Value) -> Option<i64> {
    let s = v.as_str()?;
    let t = if s.len() == 10 { format!("{s}T00:00:00Z") } else { s.to_owned() };
    t.parse::<Timestamp>().ok().map(|t| t.as_millisecond())
}

fn parse(id: &str, data: &Value, cap: Option<f64>) -> Result<Value, Failure> {
    let mut windows = vec![];
    let mut note = None;
    let mut plan = None;
    match id {
        "anthropic" => {
            for (key, label, minutes) in [("five_hour", "5 hours", 300), ("seven_day", "Weekly", 10080), ("seven_day_sonnet", "Sonnet", 10080), ("seven_day_opus", "Opus", 10080)] {
                let w = &data[key];
                if let Some(percent) = number(&w["utilization"]) {
                    windows.push(json!({"label":label, "minutes":minutes, "percent":percent, "reset":time(&w["resets_at"])}));
                }
            }
            let extra = &data["extra_usage"];
            if extra["is_enabled"] == true {
                let scale = 10f64.powi(extra["decimal_places"].as_u64().unwrap_or(2).min(8) as i32);
                let used = number(&extra["used_credits"]).map(|n| n / scale);
                let limit = number(&extra["monthly_limit"]).map(|n| n / scale);
                let percent = number(&extra["utilization"]).or_else(|| Some(100. * used? / limit.filter(|n| *n > 0.)?));
                if used.is_some() || percent.is_some() {
                    windows.push(json!({"label":"Extra", "percent":percent, "used":used, "limit":limit, "currency":extra["currency"].as_str().unwrap_or("USD")}));
                }
            }
        }
        "openai-codex" => {
            plan = data["plan_type"].as_str();
            for (key, fallback) in [("primary_window", "Primary"), ("secondary_window", "Secondary")] {
                let w = &data["rate_limit"][key];
                let Some(percent) = number(&w["used_percent"]) else { continue };
                let seconds = w["limit_window_seconds"].as_u64().filter(|n| *n > 0);
                let label = match seconds {
                    Some(604800) => "Weekly".into(),
                    Some(s) if s % 3600 == 0 => format!("{} hours", s / 3600),
                    Some(s) => format!("{} min", s.div_ceil(60)),
                    None => fallback.to_string(),
                };
                let reset = w["reset_at"].as_i64().and_then(|s| s.checked_mul(1000))
                    .or_else(|| now().checked_add(w["reset_after_seconds"].as_i64()?.checked_mul(1000)?));
                windows.push(json!({"label":label, "percent":percent, "minutes":seconds.map(|s| s / 60), "reset":reset}));
            }
            let credits = &data["credits"];
            if credits["unlimited"] == true {
                note = Some("Unlimited credits".to_owned());
            } else if credits["has_credits"] == true && let Some(balance) = number(&credits["balance"]) {
                note = Some(format!("{balance} credits remaining"));
            }
        }
        "github-copilot" => {
            plan = data["copilot_plan"].as_str();
            let quotas = &data["quota_snapshots"];
            let q = if quotas["premium_models"].is_object() { &quotas["premium_models"] } else { &quotas["premium_interactions"] };
            if q["unlimited"] == true || q["entitlement"] == -1 {
                note = Some("Unlimited".to_owned());
            } else {
                let reset = time(&q["reset_date"]).or_else(|| time(&data["quota_reset_date_utc"])).or_else(|| time(&data["quota_reset_date"]));
                let limit = number(&q["entitlement"]);
                let remaining = number(&q["remaining"]).or_else(|| number(&q["quota_remaining"]));
                let over = number(&q["overage_count"]).unwrap_or(0.);
                let used = limit.zip(remaining).map(|(l,r)| (l-r).max(0.) + over);
                let percent = used.zip(limit).filter(|(_,l)| *l > 0.).map(|(u,l)| u/l*100.)
                    .or_else(|| number(&q["percent_remaining"]).filter(|n| *n <= 100.).map(|n| 100.-n));
                if percent.is_some() || remaining.is_some() {
                    windows.push(json!({"label":"Monthly", "used":used, "limit":limit, "remaining":remaining, "percent":percent, "reset":reset}));
                }
                if over > 0. { note = Some(format!("{over} overage")); }
                if let (Some(used), Some(cap)) = (used, cap) {
                    windows.push(json!({"label":"Local cap", "used":used, "limit":cap, "percent":used/cap*100., "reset":reset}));
                }
            }
        }
        _ => return Err(INVALID),
    }
    if windows.is_empty() && note.is_none() { return Err(INVALID); }
    Ok(json!({"windows":windows, "note":note, "plan":plan}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_windows_and_extra_have_distinct_units() {
        let data = json!({
            "five_hour":{"utilization":0,"resets_at":"2026-11-01T02:00:00+02:00"},
            "seven_day":{"utilization":42.5}, "seven_day_opus":null,
            "extra_usage":{"is_enabled":true,"used_credits":1250,"monthly_limit":5000,"currency":"USD"}
        });
        let result = parse("anthropic", &data, None).unwrap();
        let windows = &result["windows"];
        assert_eq!(windows.as_array().unwrap().len(), 3);
        assert_eq!(windows[0]["percent"], 0.0);
        assert_eq!(windows[0]["reset"], time(&json!("2026-11-01")).unwrap());
        assert_eq!(windows[1]["percent"], 42.5);
        assert_eq!(windows[2]["used"], 12.5);
        assert_eq!(windows[2]["percent"], 25.0);
    }

    #[test]
    fn adding_codex_login_shows_its_limits_separately_from_chatgpt() {
        let mut auth = json!({"openai":{"type":"oauth"}});
        let mut cache = HashMap::new();
        update(&auth, &mut cache, None, |_, _| panic!("ChatGPT login cannot fetch Codex limits"));
        assert!(cache["openai"].reading["note"].as_str().unwrap().contains("/login openai-codex"));

        auth["openai-codex"] = json!({"type":"oauth","accountId":"account"});
        update(&auth, &mut cache, None, |id, _| {
            assert_eq!(id, "openai-codex");
            parse(id, &json!({"rate_limit":{"primary_window":{"used_percent":42}}}), None)
        });
        assert_eq!(cache["openai-codex"].reading["windows"][0]["percent"], 42.0);
        assert_eq!(cache["openai"].reading["windows"], json!([]));
        assert!(!cache["openai"].reading["note"].as_str().unwrap().contains("/login"));
    }

    #[test]
    fn codex_uses_reported_window_lengths_and_unix_seconds() {
        let data = json!({
            "rate_limit":{"primary_window":{"used_percent":82,"limit_window_seconds":7200,"reset_at":1799000000}},
            "credits":{"has_credits":true,"balance":"12.50"}
        });
        let result = parse("openai-codex", &data, None).unwrap();
        assert_eq!(result["windows"][0]["label"], "2 hours");
        assert_eq!(result["windows"][0]["reset"], 1799000000000_i64);
        assert_eq!(result["note"], "12.5 credits remaining");
        assert!(parse("openai-codex", &json!({"rate_limit":null}), None).is_err());
    }

    #[test]
    fn copilot_prefers_counts_and_never_invents_them_from_rounded_percentages() {
        let quota = |q| parse("github-copilot", &json!({"quota_snapshots":{"premium_models":q}}), Some(400.)).unwrap();
        let result = quota(json!({"entitlement":"300","remaining":0,"overage_count":15,"percent_remaining":0}));
        assert_eq!(result["windows"][0]["used"], 315.0);
        assert_eq!(result["windows"][0]["percent"], 105.0);
        assert_eq!(result["windows"][1]["percent"], 78.75);
        let rounded = quota(json!({"entitlement":300,"percent_remaining":40}));
        assert!(rounded["windows"][0]["used"].is_null());
        assert_eq!(rounded["windows"][0]["percent"], 60.0);
        assert_eq!(quota(json!({"unlimited":true}))["note"], "Unlimited");
    }

    #[test]
    fn refresh_is_scoped_and_preserves_only_the_same_accounts_reading() {
        let mut auth = json!({
            "anthropic":{"type":"oauth","access":"private"},
            "openai":{"type":"api_key","key":"private"},
            "github-copilot":{"type":"oauth","refresh":"private"}
        });
        let mut cache = HashMap::new();
        update(&auth, &mut cache, None, |id, _| match id {
            "anthropic" => parse(id, &json!({"five_hour":{"utilization":35}}), None),
            "github-copilot" => Err(LOGIN),
            _ => panic!("must not send API keys"),
        });
        assert!(!SNAPSHOT.lock().unwrap().to_string().contains("private"));
        update(&auth, &mut cache, Some("anthropic"), |id, _| {
            assert_eq!(id, "anthropic");
            Err(Failure("Rate limited", Some(INTERVAL)))
        });
        assert_eq!(cache["anthropic"].reading["windows"][0]["percent"], 35.0);
        assert_eq!(cache["anthropic"].reading["error"], "Rate limited");
        update(&auth, &mut cache, Some("anthropic"), |_, _| panic!("must honor backoff"));
        auth["anthropic"]["access"] = json!("new account");
        update(&auth, &mut cache, Some("anthropic"), |_, _| Err(LOGIN));
        assert_eq!(cache["anthropic"].reading["windows"], json!([]));
    }
}
