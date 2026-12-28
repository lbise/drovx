//! Agent status (`CONTEXT.md`) outside the chat: what each pane's program reports to Rex (OSC 7501
//! program status, which rex-rune's connection keeps per block), rolled up per tab and per
//! workspace, with one rule of drovx's own: Done shows from the end of a turn until its tab has
//! been on screen with the window focused, then reads Idle.

use std::collections::{HashMap, HashSet};

use rex_client::connection::{HostModel, activity::ProgramState};

/// Only a known program identifies a TUI: a terminal title or a progress report alone
/// could just as easily come from an editor or a build.
fn program(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "pi" | "pi-coding-agent" => Some("Pi"),
        "claude" | "claude-code" => Some("Claude"),
        "codex" => Some("Codex"),
        "opencode" => Some("OpenCode"),
        "gemini" | "gemini-cli" => Some("Gemini"),
        "copilot" => Some("Copilot"),
        "aider" => Some("Aider"),
        _ => None,
    }
}

pub fn agent_label(
    model: &HostModel,
    block: &str,
    hosted: bool,
    title: Option<String>,
    tab: usize,
    pane: usize,
) -> Option<String> {
    let reports = model
        .activity
        .get(block)
        .into_iter()
        .flat_map(|r| r.values());
    let name = if hosted {
        "Agent"
    } else {
        reports
            .clone()
            .find_map(|r| program(r.app.as_deref()?))
            .or_else(|| program(model.programs.get(block)?))
            .or_else(|| {
                model
                    .scripts
                    .get(block)?
                    .ends_with("/pi-coding-agent/dist/cli.js")
                    .then_some("Pi")
            })?
    };
    let label = title
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            reports
                .filter_map(|r| r.title.as_deref())
                .find(|s| !s.trim().is_empty())
        })
        .or_else(|| model.title(block))
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(name));
    Some(label.map_or_else(|| format!("{name} · {tab}.{pane}"), str::to_owned))
}

/// An agent's status, in urgency order: a tab or workspace shows its most urgent one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Status {
    #[default]
    Idle,
    Done,
    Working,
    Error,
    NeedsYou,
}

impl Status {
    /// Its name in `@drovx/app`'s `rex()`, as the chat names it too.
    pub fn name(self) -> &'static str {
        match self {
            Status::Idle => "idle",
            Status::Done => "done",
            Status::Working => "working",
            Status::Error => "error",
            Status::NeedsYou => "needs",
        }
    }
}

/// The most urgent of `statuses` (Needs you, Error, Working, Done, Idle); Idle for none.
pub fn rollup(statuses: impl IntoIterator<Item = Status>) -> Status {
    statuses.into_iter().max().unwrap_or_default()
}

/// A turn ended: the program worked (or waited on Leo) and now does not.
fn finished(before: ProgramState, now: ProgramState) -> bool {
    matches!(before, ProgramState::Working | ProgramState::Blocked)
        && matches!(now, ProgramState::Done | ProgramState::Idle)
}

/// Track each block before rolling up: a sibling can still be working when a turn ends.
#[derive(Default)]
pub struct Seen {
    last: HashMap<String, ProgramState>,
    unseen_done: HashSet<String>,
}

impl Seen {
    /// A `done` read back at startup or reconnect is not itself a turn ending.
    pub fn update<'a>(
        &mut self,
        blocks: impl IntoIterator<Item = (&'a str, &'a str, ProgramState)>,
        seen: Option<&str>,
        reading: bool,
    ) -> HashMap<String, Status> {
        let mut out = HashMap::new();
        let mut last = HashMap::new();
        for (block, tab, now) in blocks {
            if self
                .last
                .get(block)
                .is_some_and(|before| finished(*before, now))
            {
                self.unseen_done.insert(block.to_owned());
            }
            if seen == Some(tab)
                || matches!(
                    now,
                    ProgramState::Working | ProgramState::Blocked | ProgramState::Error
                )
            {
                self.unseen_done.remove(block);
            }
            let status = match now {
                ProgramState::Blocked => Status::NeedsYou,
                ProgramState::Error => Status::Error,
                ProgramState::Working => Status::Working,
                _ if self.unseen_done.contains(block) => Status::Done,
                _ => Status::Idle,
            };
            out.insert(block.to_owned(), status);
            last.insert(block.to_owned(), now);
        }
        // Inactive workspaces can still be in flight after reconnecting.
        if !reading {
            self.unseen_done.retain(|block| last.contains_key(block));
        }
        self.last = last;
        out
    }

    /// Forgets the states last seen, keeping what is Done and unseen: the connection dropped
    /// what its programs reported (a reconnect), and reads it again, which is no turn ending.
    pub fn forget(&mut self) {
        self.last.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ProgramState as P;

    fn tabs<'a>(
        states: &'a [(&'a str, ProgramState)],
    ) -> impl Iterator<Item = (&'a str, &'a str, ProgramState)> {
        states.iter().map(|&(t, s)| (t, t, s))
    }

    fn status(seen: &mut Seen, tab: &str, now: ProgramState, on_screen: Option<&str>) -> Status {
        seen.update([(tab, tab, now)], on_screen, false)[tab]
    }

    #[test]
    fn finishing_beside_a_blocked_agent_is_done_until_that_tab_is_seen() {
        let mut seen = Seen::default();
        let split = |state| [("a", "tab", state), ("b", "tab", P::Blocked)];
        seen.update(split(P::Working), None, false);
        let got = seen.update(split(P::Done), None, false);
        assert_eq!(got["a"], Status::Done);
        assert_eq!(got["b"], Status::NeedsYou);
        assert_eq!(rollup(got.into_values()), Status::NeedsYou);
        seen.forget();
        seen.update([], None, true);
        assert_eq!(seen.update(split(P::Done), None, false)["a"], Status::Done);
        assert_eq!(
            seen.update(split(P::Done), Some("tab"), false)["a"],
            Status::Idle
        );
    }

    #[test]
    fn the_most_urgent_status_speaks_for_a_tab_or_workspace() {
        use Status::*;
        assert_eq!(rollup([]), Idle);
        assert_eq!(rollup([Idle, Done]), Done);
        assert_eq!(rollup([Done, Working, Idle]), Working);
        assert_eq!(rollup([Working, Error, Done]), Error);
        assert_eq!(rollup([Error, NeedsYou, Working]), NeedsYou);
        assert_eq!(rollup([NeedsYou, Idle]), NeedsYou);
    }

    #[test]
    fn reported_states_read_as_agent_statuses() {
        let mut seen = Seen::default();
        let got = seen.update(
            tabs(&[
                ("a", P::Idle),
                ("b", P::Working),
                ("c", P::Blocked),
                ("d", P::Error),
            ]),
            None,
            false,
        );
        assert_eq!(got["a"], Status::Idle);
        assert_eq!(got["b"], Status::Working);
        assert_eq!(got["c"], Status::NeedsYou);
        assert_eq!(got["d"], Status::Error);
    }

    #[test]
    fn done_lasts_from_the_end_of_a_turn_until_its_tab_is_seen() {
        let mut seen = Seen::default();
        assert_eq!(status(&mut seen, "t", P::Working, None), Status::Working);
        assert_eq!(
            status(&mut seen, "t", P::Done, None),
            Status::Done,
            "the turn ended unseen"
        );
        assert_eq!(
            status(&mut seen, "t", P::Done, None),
            Status::Done,
            "still unseen"
        );
        assert_eq!(
            status(&mut seen, "t", P::Done, Some("other")),
            Status::Done,
            "another tab on screen"
        );
        assert_eq!(
            status(&mut seen, "t", P::Done, Some("t")),
            Status::Idle,
            "seen"
        );
        assert_eq!(
            status(&mut seen, "t", P::Done, None),
            Status::Idle,
            "and stays Idle once seen"
        );
    }

    #[test]
    fn a_turn_ending_to_idle_or_after_a_question_is_done_too() {
        let mut seen = Seen::default();
        status(&mut seen, "t", P::Working, None);
        assert_eq!(status(&mut seen, "t", P::Idle, None), Status::Done);
        let mut seen = Seen::default();
        status(&mut seen, "t", P::Blocked, None);
        assert_eq!(status(&mut seen, "t", P::Done, None), Status::Done);
    }

    #[test]
    fn a_turn_that_ends_on_screen_is_never_done() {
        let mut seen = Seen::default();
        status(&mut seen, "t", P::Working, Some("t"));
        assert_eq!(status(&mut seen, "t", P::Done, Some("t")), Status::Idle);
    }

    #[test]
    fn a_new_turn_clears_done() {
        let mut seen = Seen::default();
        status(&mut seen, "t", P::Working, None);
        status(&mut seen, "t", P::Done, None);
        assert_eq!(status(&mut seen, "t", P::Working, None), Status::Working);
        assert_eq!(
            status(&mut seen, "t", P::Done, Some("t")),
            Status::Idle,
            "ended on screen"
        );
    }

    #[test]
    fn done_read_back_is_not_a_turn_ending() {
        let mut seen = Seen::default();
        assert_eq!(
            status(&mut seen, "t", P::Done, None),
            Status::Idle,
            "first seen done: when drovx starts"
        );
        assert_eq!(status(&mut seen, "u", P::Idle, None), Status::Idle);
        assert_eq!(
            status(&mut seen, "u", P::Done, None),
            Status::Idle,
            "idle to done: a status read after the layout"
        );
    }

    #[test]
    fn a_reconnect_is_no_turn_ending_and_keeps_unseen_done() {
        let mut seen = Seen::default();
        seen.update(tabs(&[("a", P::Working), ("b", P::Working)]), None, false);
        seen.update(tabs(&[("a", P::Working), ("b", P::Done)]), None, false);
        seen.forget();
        // The connection dropped the reports: both read idle, then come back.
        let got = seen.update(tabs(&[("a", P::Idle), ("b", P::Idle)]), None, false);
        assert_eq!(
            got["a"],
            Status::Idle,
            "working to nothing is a reconnect, not a turn ending"
        );
        assert_eq!(got["b"], Status::Done, "what was unseen stays");
    }

    #[test]
    fn a_tab_that_goes_forgets_its_done() {
        let mut seen = Seen::default();
        status(&mut seen, "t", P::Working, None);
        status(&mut seen, "t", P::Done, None);
        seen.update([], None, false);
        assert_eq!(status(&mut seen, "t", P::Done, None), Status::Idle);
    }
}
