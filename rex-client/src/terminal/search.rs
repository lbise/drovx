//! Searching a terminal's screen and scrollback with Ghostty's search, which keeps up with
//! new output and scrolls the viewport to the selected match.
use anyhow::Result;
use ghostty_vt::{
    Terminal,
    search::{Search, Status},
    selection::Selection,
    terminal::{PointCoordinate, PointSpace},
};

/// One match on screen, from `start` to `end` inclusive, as viewport (column, row) cells.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct Match {
    pub start: (u16, u16),
    pub end: (u16, u16),
}

/// The caller assigns a fresh id for every search, even when returning to an earlier needle.
#[derive(Clone, Debug, Default)]
pub struct Query {
    pub id: u64,
    pub needle: String,
}

impl Query {
    pub fn new(id: u64, needle: impl Into<String>) -> Self {
        Self {
            id,
            needle: needle.into(),
        }
    }
}

/// What a frame shows of a search.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Results {
    /// The id supplied with the search command, retained across snapshot restores.
    pub query_id: u64,
    /// Whether the count is complete for this frame, rather than a partial count.
    pub complete: bool,
    /// Matches on screen.
    pub matches: Vec<Match>,
    /// The selected match, when it is on screen.
    pub selected: Option<Match>,
    /// The selected match's place among all matches, newest first.
    pub index: Option<usize>,
    pub total: usize,
    rows: Vec<Vec<(usize, usize, bool)>>,
}

impl Results {
    fn new(
        matches: Vec<Match>,
        selected: Option<Match>,
        index: Option<usize>,
        total: usize,
        (cols, rows): (usize, usize),
        query_id: u64,
        complete: bool,
    ) -> Self {
        let mut by_row = vec![Vec::new(); rows];
        for found in &matches {
            let first_row = usize::from(found.start.1).min(rows);
            let last_row = usize::from(found.end.1).min(rows.saturating_sub(1));
            for (y, row) in by_row
                .iter_mut()
                .enumerate()
                .take(last_row.saturating_add(1))
                .skip(first_row)
            {
                let first = if usize::from(found.start.1) == y {
                    usize::from(found.start.0)
                } else {
                    0
                };
                let last = if usize::from(found.end.1) == y {
                    usize::from(found.end.0)
                } else {
                    cols.saturating_sub(1)
                };
                row.push((first, last, selected == Some(*found)));
            }
        }
        Self {
            matches,
            selected,
            index,
            total,
            query_id,
            complete,
            rows: by_row,
        }
    }

    /// The inclusive columns each match covers on viewport row `y`, and whether it is selected.
    pub fn on_row(&self, y: usize) -> &[(usize, usize, bool)] {
        self.rows.get(y).map(Vec::as_slice).unwrap_or_default()
    }
}

/// One terminal's search, if the user is searching it. The needle outlives the terminal it
/// was typed for, so a pane that reconnects to a fresh snapshot is searched again.
#[derive(Default)]
pub struct Controller {
    query: Query,
    search: Option<Search>,
    // Live output can make the count partial again, but must not block navigation.
    ready: bool,
    size: (u16, u16),
    active_order: Option<Vec<usize>>,
    index: Option<usize>,
    pending_steps: Vec<bool>,
    jump_to_match: bool,
}

pub struct Update {
    pub pending: bool,
    pub navigated: bool,
}

impl Controller {
    /// Search this terminal or the one a snapshot brings later. Empty stops searching.
    pub fn set_query(&mut self, terminal: Option<&Terminal>, query: Query) -> Result<()> {
        self.cancel_navigation();
        self.query = query;
        self.active_order = None;
        self.index = None;
        self.ready = false;
        match (terminal, &mut self.search) {
            (Some(terminal), Some(search)) if !self.query.needle.is_empty() => {
                search.set_needle(terminal, Some(&self.query.needle))?;
            }
            _ => self.search = None,
        }
        Ok(())
    }

    pub(crate) fn cancel_navigation(&mut self) {
        self.pending_steps.clear();
        self.jump_to_match = false;
    }

    /// A subsequent copy motion cancels the deferred cursor jump, not Find steps.
    pub(crate) fn defer_copy_jump(&mut self, to_match: bool) {
        self.jump_to_match = to_match && !self.ready && !self.query.needle.is_empty();
    }

    /// Apply steps on the next render so output cannot scroll a new selection away
    /// between the command and its first frame. Never save Enter on a completed miss.
    pub fn step(&mut self, older: bool) {
        if !self.query.needle.is_empty() && (!self.ready || self.index.is_some()) {
            self.pending_steps.push(older);
        }
    }

    pub(crate) fn output_changed(&mut self) {
        self.active_order = None;
    }

    pub fn update(&mut self, terminal: &Terminal) -> Result<Update> {
        if self.query.needle.is_empty() {
            return Ok(Update {
                pending: false,
                navigated: false,
            });
        }
        // Reflow discards Ghostty's history scan, unlike ordinary appended output.
        let size = (terminal.cols()?, terminal.rows()?);
        if size != self.size {
            self.size = size;
            self.ready = false;
            self.active_order = None;
        }
        let search = match &mut self.search {
            Some(search) => search,
            None => {
                let mut search = Search::new(terminal)?;
                search.set_needle(terminal, Some(&self.query.needle))?;
                self.search.insert(search)
            }
        };

        // Keep the larger scan budget for pending navigation, in either copy mode.
        let navigating = self.jump_to_match || !self.pending_steps.is_empty();
        let budget = if navigating && !self.ready { 64 } else { 1 };
        // Ticks only read Ghostty's copy. Reconcile new output before using its hits.
        search.feed(terminal)?;
        for _ in 0..budget {
            match search.status()? {
                Status::Running => {
                    search.tick()?;
                }
                Status::FeedRequired => search.feed(terminal)?,
                Status::Complete => break,
            }
        }
        self.ready |= search.status()? == Status::Complete;

        let total = search.total_matches()?;
        let navigated = self.ready && navigating && total > 0;
        self.index = None;
        if total > 0 {
            if self.active_order.is_none() {
                self.active_order = Some(active_order(terminal, &self.query.needle)?);
            }
            let order = self.active_order.as_deref().unwrap_or_default();
            let initial = search.selected_index()?.is_none();
            if initial {
                select(terminal, search, order, true)?;
            }
            if self.ready {
                for older in self.pending_steps.drain(..) {
                    select(terminal, search, order, older)?;
                }
            }
            if initial || navigated {
                // The viewport may have changed since the last feed.
                search.feed(terminal)?;
            }
            self.index = search.selected_index()?.map(|raw| rank(order, raw));
        }
        if self.ready {
            self.jump_to_match = false;
            self.pending_steps.clear();
        }
        Ok(Update {
            pending: search.status()? != Status::Complete,
            navigated,
        })
    }

    /// The search no longer applies to the terminal it ran on: a fresh snapshot replaced it.
    pub fn forget_terminal(&mut self) {
        self.search = None;
        self.active_order = None;
        self.index = None;
        self.ready = false;
        self.jump_to_match = false;
    }

    /// The selected match's starting cell in full-screen (scrollback + active) coordinates,
    /// or `None` when no search match is selected.
    pub fn selected_match_screen(&self, terminal: &Terminal) -> Result<Option<PointCoordinate>> {
        let Some(search) = &self.search else {
            return Ok(None);
        };
        let Some(found) = search.selected_match(terminal)? else {
            return Ok(None);
        };
        Ok(terminal.point_from_grid_ref(&found.start(), PointSpace::Screen)?)
    }

    pub fn results(&self, terminal: &Terminal) -> Result<Option<Results>> {
        let Some(search) = &self.search else {
            return Ok(None);
        };
        let mut matches = Vec::new();
        for found in search.viewport_matches(terminal)? {
            matches.extend(on_screen(terminal, &found)?);
        }
        let selected = match search.selected_match(terminal)? {
            Some(found) => on_screen(terminal, &found)?,
            None => None,
        };
        Ok(Some(Results::new(
            matches,
            selected,
            self.index,
            search.total_matches()?,
            (usize::from(terminal.cols()?), usize::from(terminal.rows()?)),
            self.query.id,
            search.status()? == Status::Complete,
        )))
    }
}

// Ghostty can enumerate active pages of a restored terminal in reverse page order.
// The first feed, before any ticks, contains just those pages. History follows
// that prefix in newest-first order, so never enumerate or sort scrollback.
fn active_order(terminal: &Terminal, needle: &str) -> Result<Vec<usize>> {
    let mut active = Search::new(terminal)?;
    active.set_needle(terminal, Some(needle))?;
    active.feed(terminal)?;
    let mut hits = Vec::new();
    for (i, hit) in active.matches(terminal)?.into_iter().enumerate() {
        let point = terminal.point_from_grid_ref(&hit.start(), PointSpace::Active)?;
        hits.push((std::cmp::Reverse(point.map(|p| (p.y, p.x))), i));
    }
    if hits.is_sorted_by_key(|&(pos, _)| pos) {
        return Ok(Vec::new());
    }
    // Keep the order within the part of the oldest active page above the screen.
    hits.sort_by_key(|&(pos, _)| pos);
    Ok(hits.into_iter().map(|(_, i)| i).collect())
}

fn rank(order: &[usize], raw: usize) -> usize {
    order.iter().position(|&i| i == raw).unwrap_or(raw)
}

/// Ghostty scrolls when it selects, even on wraparound to a single hit.
fn select(terminal: &Terminal, search: &mut Search, order: &[usize], older: bool) -> Result<()> {
    let total = search.total_matches()?;
    let current = search.selected_index()?;
    let index = match current {
        None => 0,
        Some(raw) if older => (rank(order, raw) + 1) % total,
        Some(raw) => (rank(order, raw) + total - 1) % total,
    };
    let target = order.get(index).copied().unwrap_or(index);
    // Ghostty exposes only relative movement. Take the shorter path so a
    // reversed page boundary never sends us around the entire scrollback.
    let next = current.map_or(target + 1, |i| (target + total - i) % total);
    let prev = current.map_or(total - target, |i| (i + total - target) % total);
    if next <= prev {
        for _ in 0..next.max(1) {
            search.select_next(terminal)?;
        }
    } else {
        for _ in 0..prev {
            search.select_prev(terminal)?;
        }
    }
    Ok(())
}

/// A match's cells on screen, cut to the viewport; none when it is off screen.
fn on_screen(terminal: &Terminal, found: &Selection<'_>) -> Result<Option<Match>> {
    let last = (
        terminal.cols()?.saturating_sub(1),
        terminal.rows()?.saturating_sub(1),
    );
    // A cell below a scrolled-up viewport still gets a viewport row, past the last one.
    let point = |at| -> Result<Option<(u16, u16)>> {
        Ok(terminal
            .point_from_grid_ref(&at, PointSpace::Viewport)?
            .and_then(|p| Some((p.x, u16::try_from(p.y).ok()?)))
            .filter(|p| p.1 <= last.1))
    };
    Ok(match (point(found.start())?, point(found.end())?) {
        (None, None) => None,
        (start, end) => Some(Match {
            start: start.unwrap_or((0, 0)),
            end: end.unwrap_or(last),
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finish(search: &mut Controller, terminal: &Terminal) {
        for _ in 0..10_000 {
            if !search.update(terminal).unwrap().pending {
                return;
            }
        }
        panic!("search did not finish");
    }

    #[test]
    fn a_search_selects_the_newest_match_and_steps_through_the_rest() {
        let mut terminal = Terminal::new(ghostty_vt::TerminalOptions {
            cols: 20,
            rows: 3,
            max_scrollback: 1 << 20,
        })
        .unwrap();
        terminal.vt_write(b"needle one\r\nother\r\nneedle two\r\nlast");
        let mut search = Controller::default();
        assert_eq!(search.results(&terminal).unwrap(), None);
        search
            .set_query(Some(&terminal), Query::new(1, "needle"))
            .unwrap();
        finish(&mut search, &terminal);
        let results = search.results(&terminal).unwrap().unwrap();
        assert_eq!(results.total, 2);
        assert_eq!(results.index, Some(0), "the newest match first");
        let newest = Match {
            start: (0, 1),
            end: (5, 1),
        };
        assert_eq!(results.selected, Some(newest));
        assert_eq!(results.on_row(1), [(0, 5, true)]);

        // The older match is in scrollback: selecting it scrolls it into view.
        search.step(true);
        finish(&mut search, &terminal);
        let results = search.results(&terminal).unwrap().unwrap();
        assert_eq!(results.index, Some(1));
        let selected = results.selected.expect("scrolled into view");
        assert_eq!((selected.start.0, selected.end.0), (0, 5));
        search.step(false);
        finish(&mut search, &terminal);
        assert_eq!(search.results(&terminal).unwrap().unwrap().index, Some(0));

        // New output is searched too.
        terminal.vt_write(b"\r\nneedle three");
        finish(&mut search, &terminal);
        assert_eq!(search.results(&terminal).unwrap().unwrap().total, 3);

        search.set_query(Some(&terminal), Query::default()).unwrap();
        assert_eq!(search.results(&terminal).unwrap(), None);
    }

    #[test]
    fn a_fresh_terminal_is_searched_for_the_same_needle() {
        let options = ghostty_vt::TerminalOptions {
            cols: 20,
            rows: 3,
            ..Default::default()
        };
        let mut search = Controller::default();
        let first = Terminal::new(options).unwrap();
        search.set_query(None, Query::new(1, "abc")).unwrap();
        assert_eq!(search.results(&first).unwrap(), None, "no terminal yet");
        finish(&mut search, &first);
        assert_eq!(search.results(&first).unwrap().unwrap().total, 0);
        search.forget_terminal();
        let mut second = Terminal::new(options).unwrap();
        second.vt_write(b"xx abc");
        finish(&mut search, &second);
        let results = search.results(&second).unwrap().unwrap();
        assert_eq!(results.total, 1);
        assert_eq!(
            results.matches,
            [Match {
                start: (3, 0),
                end: (5, 0)
            }]
        );
    }

    #[test]
    fn a_match_below_a_scrolled_up_viewport_is_off_screen() {
        let mut terminal = Terminal::new(ghostty_vt::TerminalOptions {
            cols: 20,
            rows: 5,
            max_scrollback: 1 << 20,
        })
        .unwrap();
        terminal.vt_write(b"needle top\r\n");
        for row in 0..12 {
            terminal.vt_write(format!("row {row}\r\n").as_bytes());
        }
        terminal.vt_write(b"needle bottom\r\n");
        let mut search = Controller::default();
        search
            .set_query(Some(&terminal), Query::new(1, "needle"))
            .unwrap();
        finish(&mut search, &terminal);
        search.step(true);
        finish(&mut search, &terminal);
        let results = search.results(&terminal).unwrap().unwrap();
        assert_eq!(results.total, 2);
        let older = Match {
            start: (0, 0),
            end: (5, 0),
        };
        assert_eq!(results.selected, Some(older));
        assert_eq!(
            results.matches,
            [older],
            "the newer match is below the screen"
        );
    }

    #[test]
    fn a_restored_and_resized_terminal_selects_the_newest_match_first() {
        let mut restored = Terminal::new(ghostty_vt::TerminalOptions {
            cols: 80,
            rows: 24,
            max_scrollback: 1 << 20,
        })
        .unwrap();
        restored.vt_write(b"mise WARN x\r\n\r\n$ ");
        let snapshot = ghostty_vt::snapshot::encode(&restored).unwrap();
        let mut stream = crate::terminal::TerminalStream::new(1);
        stream.feed(&snapshot).unwrap();
        let terminal = stream.terminal.as_mut().unwrap();
        terminal.resize(120, 29, 0, 0).unwrap();
        terminal.vt_write(b"\x1b[H\x1b[2J\x1b[3J      needle-top\r\n\r\n\r\n");
        for row in 1..=28 {
            terminal.vt_write(format!("row {row}\r\n").as_bytes());
        }
        terminal.vt_write(b"needle-bottom\r\n$ ");
        let terminal = stream.terminal.as_ref().unwrap();
        let mut search = Controller::default();
        for needle in ["n", "ne", "nee", "need", "needl", "needle"] {
            search
                .set_query(Some(terminal), Query::new(1, needle))
                .unwrap();
            search.update(terminal).unwrap();
        }
        finish(&mut search, terminal);
        let selected = search.results(terminal).unwrap().unwrap().selected.unwrap();
        assert_eq!(selected.start.0, 0, "needle-bottom, not needle-top");
    }
}
