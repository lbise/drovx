//! What a pane reports besides its layout (program status, title and process) follows
//! Rex's combining rule, per value: a live report applies when its seq is above the newest
//! one applied, a read's reply when its seq is at least that, since the reply holds every
//! report the server queued before it started the read. A layout read carries none of
//! them and moves none of these floors. Reports, reads and layout reads can then be taken
//! in any order, and the newest always wins.
use super::activity::{BlockEvent, StatusRecord};
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Default)]
pub(super) struct ReportSeqs {
    title: u64,
    process: u64,
    /// The newest status read taken.
    status: u64,
    /// Live reports stay ordered even when a read overtakes them.
    records: HashMap<String, Live>,
}

#[derive(Debug, Default)]
struct Live {
    seq: u64,
    /// A deferred report left the state held by the read. Wait for its return.
    away: bool,
}

/// Rex's rule for a live report: only a newer seq replaces what was applied.
fn report(last: &mut u64, seq: u64) -> bool {
    let newer = seq > *last;
    if newer {
        *last = seq;
    }
    newer
}

/// Rex's rule for a read: a tie goes to the reply.
fn read(last: &mut u64, seq: u64) -> bool {
    let newer = seq >= *last;
    if newer {
        *last = seq;
    }
    newer
}

impl ReportSeqs {
    /// Whether a live report at `seq` is newer than what was applied of what it changes,
    /// taking its place if so. A removal keeps only the ids it is newer for. Progress,
    /// bells and notifications are never read, so nothing races them.
    pub fn report(&mut self, change: &mut BlockEvent, seq: u64) -> bool {
        match change {
            BlockEvent::Title { .. } => report(&mut self.title, seq),
            BlockEvent::Process { .. } => report(&mut self.process, seq),
            BlockEvent::StatusChanged { id, .. } => self.record(id, seq),
            BlockEvent::StatusRemoved { ids } => {
                ids.retain(|id| self.record(id, seq));
                !ids.is_empty()
            }
            _ => true,
        }
    }

    fn record(&mut self, id: &str, seq: u64) -> bool {
        if seq <= self.status {
            return false;
        }
        let live = self.records.entry(id.to_owned()).or_default();
        if !report(&mut live.seq, seq) {
            return false;
        }
        live.away = false;
        true
    }

    /// Whether a title read at `seq` is at least as new as the title applied.
    pub fn title(&mut self, seq: u64) -> bool {
        read(&mut self.title, seq)
    }

    /// Whether a process read at `seq` is at least as new as the process applied.
    pub fn process(&mut self, seq: u64) -> bool {
        read(&mut self.process, seq)
    }

    /// Take a status read at `seq` into a block's `records`, unless a newer read was
    /// taken. The read replaces each record, except one whose live change or removal is
    /// newer. A record held from a live report stays news: the read either confirms it,
    /// keeping its age, or shows a change made since, whose report is still on its way.
    pub fn status(
        &mut self,
        seq: u64,
        records: &mut BTreeMap<String, StatusRecord>,
        reply: Vec<(String, StatusRecord)>,
    ) {
        if !read(&mut self.status, seq) {
            return;
        }
        let mut known = std::mem::take(records);
        for (id, mut record) in reply {
            if self.records.get(&id).is_some_and(|live| live.seq > seq) {
                continue;
            }
            if let Some(held) = known.get(&id) {
                record.observe_read(held);
                if held.live && held.state != record.state {
                    // This read already announced the change. Its reports cannot repeat it.
                    self.records.insert(id.clone(), Live { seq, away: false });
                }
            }
            records.insert(id, record);
        }
        self.records.retain(|id, live| {
            if live.seq <= seq {
                return records.contains_key(id);
            }
            if let Some(record) = known.remove(id) {
                records.insert(id.clone(), record);
            }
            true // Keep newer removals too.
        });
    }

    /// A read owns the displayed state, but deferred live reports can still prove
    /// that we left and returned to it (e.g. Done → Working → Done).
    pub fn confirm(
        &mut self,
        records: Option<&mut BTreeMap<String, StatusRecord>>,
        change: &BlockEvent,
        seq: u64,
    ) {
        let (Some(records), BlockEvent::StatusChanged { id, record }) = (records, change) else {
            return;
        };
        let Some(held) = records.get_mut(id) else {
            return;
        };
        let live = self.records.entry(id.clone()).or_default();
        if !report(&mut live.seq, seq) {
            return;
        }
        if held.state != record.state {
            live.away = held.live;
            return;
        }
        if std::mem::take(&mut live.away) {
            held.transition = held.transition.wrapping_add(2);
        }
        held.live = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::activity::ProgramState;

    fn record(state: ProgramState, live: bool) -> StatusRecord {
        StatusRecord {
            state,
            live,
            ..Default::default()
        }
    }

    fn changed(id: &str, state: ProgramState) -> BlockEvent {
        BlockEvent::StatusChanged {
            id: id.into(),
            record: record(state, true),
        }
    }

    #[test]
    fn a_report_applies_above_the_newest_seq_and_a_read_from_it_on() {
        let mut seqs = ReportSeqs::default();
        let mut title = BlockEvent::Title {
            text: "a".into(),
            owner: None,
        };
        assert!(seqs.report(&mut title, 4));
        assert!(!seqs.report(&mut title, 4), "the same report twice");
        assert!(!seqs.title(3), "a read the report is newer than");
        assert!(seqs.title(4), "a tie goes to the read");
        assert!(!seqs.report(&mut title, 4), "a report the read holds");
        assert!(seqs.report(&mut title, 5));
        // Each value keeps its own order.
        assert!(seqs.process(1));
        let mut bell = BlockEvent::Bell;
        assert!(seqs.report(&mut bell, 1), "nothing reads a bell");
    }

    #[test]
    fn a_read_keeps_newer_reports_and_takes_the_rest() {
        let mut seqs = ReportSeqs::default();
        let mut records = BTreeMap::new();
        // Live: `a` blocked at 5, `b` removed at 6, `c` working at 2.
        for (id, seq) in [("a", 5), ("c", 2)] {
            let mut change = changed(id, ProgramState::Blocked);
            assert!(seqs.report(&mut change, seq));
            records.insert(id.to_owned(), record(ProgramState::Blocked, true));
        }
        let mut removed = BlockEvent::StatusRemoved {
            ids: vec!["b".into()],
        };
        assert!(seqs.report(&mut removed, 6));
        // A read at 4 has `a` working, `b` back and `c` gone.
        let reply = vec![
            ("a".to_owned(), record(ProgramState::Working, false)),
            ("b".to_owned(), record(ProgramState::Error, false)),
        ];
        seqs.status(4, &mut records, reply);
        assert_eq!(records.len(), 1, "{records:?}");
        assert_eq!(records["a"], record(ProgramState::Blocked, true));
        // An older read changes nothing; reports the newer read holds are old.
        seqs.status(3, &mut records, vec![]);
        assert_eq!(records.len(), 1);
        seqs.status(6, &mut records, vec![]);
        assert!(records.is_empty());
        let mut late = changed("a", ProgramState::Done);
        assert!(!seqs.report(&mut late, 6));
        // A removal applies only to the records it is newer for.
        assert!(seqs.report(&mut late, 8));
        let mut removal = BlockEvent::StatusRemoved {
            ids: vec!["a".into(), "d".into()],
        };
        assert!(seqs.report(&mut removal, 7));
        assert_eq!(
            removal,
            BlockEvent::StatusRemoved {
                ids: vec!["d".into()]
            }
        );
    }

    #[test]
    fn a_read_crossing_a_quick_turn_keeps_one_new_completion() {
        use ProgramState::{Done, Working};
        let mut seqs = ReportSeqs::default();
        assert!(seqs.report(&mut changed("pi", Done), 5));
        let mut records = BTreeMap::from([("pi".into(), record(Done, true))]);
        let done = || vec![("pi".into(), record(Done, false))];
        seqs.status(7, &mut records, done());
        assert_eq!(records["pi"].transition, 0, "read alone repeats Done");
        for (seq, state, expected) in [(6, Working, 0), (7, Done, 2), (6, Working, 2), (7, Done, 2)]
        {
            let mut change = changed("pi", state);
            assert!(!seqs.report(&mut change, seq));
            seqs.confirm(Some(&mut records), &change, seq);
            assert_eq!(records["pi"].state, Done, "never roll back the read");
            assert_eq!(records["pi"].transition, expected, "after {seq}");
        }
        seqs.status(8, &mut records, done());
        assert_eq!(records["pi"].transition, 2);
    }

    #[test]
    fn a_read_overtaking_two_turns_does_not_prove_an_adjacent_completion() {
        use ProgramState::{Done, Working};
        let mut seqs = ReportSeqs::default();
        assert!(seqs.report(&mut changed("pi", Working), 5));
        let mut records = BTreeMap::from([("pi".into(), record(Working, true))]);
        let working = records["pi"].transition;
        seqs.status(8, &mut records, vec![("pi".into(), record(Done, false))]);
        let done = records["pi"].transition;
        assert_ne!(done, working);
        assert_ne!(done, working + 1, "the read may have skipped a turn");
        for (seq, state) in [(6, Done), (7, Working), (8, Done)] {
            let mut change = changed("pi", state);
            assert!(!seqs.report(&mut change, seq));
            seqs.confirm(Some(&mut records), &change, seq);
            assert_eq!(records["pi"].state, Done);
            assert_eq!(records["pi"].transition, done, "no duplicate after {seq}");
        }
    }

    #[test]
    fn a_read_or_a_late_report_keeps_the_news_of_what_it_confirms() {
        let mut seqs = ReportSeqs::default();
        let mut records = BTreeMap::new();
        // A read that comes ahead of a report is not news by itself...
        let blocked = || vec![(String::new(), record(ProgramState::Blocked, false))];
        seqs.status(3, &mut records, blocked());
        assert!(!records[""].live);
        // ...until the report it already holds arrives.
        seqs.confirm(Some(&mut records), &changed("", ProgramState::Working), 2);
        assert!(!records[""].live, "a report of another state");
        seqs.confirm(Some(&mut records), &changed("", ProgramState::Blocked), 3);
        assert!(records[""].live);
        // A later read keeps the news when it agrees, and when it shows a change made
        // since: that change's own report is still on its way.
        seqs.status(4, &mut records, blocked());
        assert!(records[""].live);
        let done = vec![(String::new(), record(ProgramState::Done, false))];
        seqs.status(5, &mut records, done);
        let expected = StatusRecord {
            transition: 2,
            ..record(ProgramState::Done, true)
        };
        seqs.confirm(Some(&mut records), &changed("", ProgramState::Working), 4);
        seqs.confirm(Some(&mut records), &changed("", ProgramState::Done), 5);
        assert_eq!(records[""], expected);
        // A confirming read must not turn the same completion into another notification.
        seqs.status(
            6,
            &mut records,
            vec![(String::new(), record(ProgramState::Done, false))],
        );
        assert_eq!(records[""], expected);
    }
}
