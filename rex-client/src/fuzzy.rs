//! Fuzzy matching for lists searched by name, after fzy (<https://github.com/jhawthorn/fzy>).
//!
//! A query matches a name when its characters appear in the name in order, ignoring case.
//! Of every way to place them, the one that puts them at the starts of words and in runs
//! scores best, and that placement is what a list highlights. Scores are whole numbers (fzy's
//! scaled by 1000), so ranking never meets a NaN.
//!
//! Pure and bounded: nothing here knows about the UI, and a match never allocates more than
//! two tables of `MAX_QUERY_CHARS` × `MAX_HAYSTACK_CHARS` cells. Longer input is matched as a
//! plain substring instead.
use std::cmp::Reverse;
use std::ops::Range;

/// The longest query, in lower-case characters, that is matched fuzzily.
pub const MAX_QUERY_CHARS: usize = 64;
/// The longest name, in lower-case characters, that is matched fuzzily.
pub const MAX_HAYSTACK_CHARS: usize = 512;

const SCORE_MATCH_CONSECUTIVE: i32 = 1000;
const SCORE_MATCH_START: i32 = 950;
const SCORE_MATCH_SLASH: i32 = 900;
const SCORE_MATCH_WORD: i32 = 800;
const SCORE_MATCH_CAPITAL: i32 = 700;
const SCORE_MATCH_DOT: i32 = 600;
/// A step steeper than trailing, so of two equal places for a word the earlier wins.
const SCORE_GAP_LEADING: i32 = -6;
const SCORE_GAP_TRAILING: i32 = -5;
const SCORE_GAP_INNER: i32 = -10;
/// The average score per query character a scattered match needs to be shown in a list.
const CRISP_MIN_AVG: i64 = 450;
/// An unreachable cell; far enough from `i32::MIN` that adding scores cannot overflow.
const NEG_INF: i32 = i32::MIN / 4;

/// Where a query was found in a name, and how well.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    /// Higher is better.
    pub score: i32,
    /// The byte offsets in the name of the characters matched, strictly increasing, each
    /// the start of a character.
    pub positions: Vec<usize>,
    /// Lower-case characters from the first match to the last, both included; 0 for none.
    pub span: usize,
    /// The first match is at the start of the name or of a word in it.
    pub starts_at_boundary: bool,
    /// The matched characters are one run, with nothing between them.
    pub contiguous: bool,
    /// Every run of matched characters begins a word, so each one typed after a skip is
    /// an initial ("fsize" in Font size, not "osc" in Copy on selection).
    pub word_starts: bool,
}

impl Match {
    fn empty() -> Self {
        Self {
            score: 0,
            positions: Vec::new(),
            span: 0,
            starts_at_boundary: false,
            contiguous: true,
            word_starts: true,
        }
    }

    /// The matched characters of `haystack` (the name this matched) as sorted, disjoint byte
    /// ranges, adjacent ones joined.
    pub fn ranges(&self, haystack: &str) -> Vec<Range<usize>> {
        let mut ranges: Vec<Range<usize>> = Vec::new();
        for &start in &self.positions {
            let Some(ch) = haystack.get(start..).and_then(|rest| rest.chars().next()) else {
                continue;
            };
            let end = start + ch.len_utf8();
            match ranges.last_mut() {
                Some(last) if last.end == start => last.end = end,
                Some(last) if last.end > start => {}
                _ => ranges.push(start..end),
            }
        }
        ranges
    }

    /// Whether a list should show this match: the query as typed, or a match that starts a
    /// word and scores at least `CRISP_MIN_AVG` per character of a query `query_chars` long.
    /// Scattered letters in the middle of words are not.
    pub fn is_crisp(&self, query_chars: usize) -> bool {
        query_chars == 0
            || self.contiguous
            || (self.starts_at_boundary
                && i64::from(self.score) >= CRISP_MIN_AVG * query_chars as i64)
    }
}

/// One lower-case character of a name and the character of the name it came from. A
/// character whose lower case is longer (`İ` is `i` and a combining dot) gives several.
struct HayChar {
    folded: char,
    start: usize,
    source: char,
}

fn fold_hay(haystack: &str) -> Vec<HayChar> {
    haystack
        .char_indices()
        .flat_map(|(start, source)| {
            source.to_lowercase().map(move |folded| HayChar {
                folded,
                start,
                source,
            })
        })
        .collect()
}

fn fold_query(query: &str) -> Vec<char> {
    query.chars().flat_map(char::to_lowercase).collect()
}

/// `text` in lower case one character at a time, as this module compares text: every list
/// that matches literally beside a fuzzy match folds both sides with this, so the two never
/// disagree. Unlike `str::to_lowercase` it has no context rules, so `ΟΣ` folds to `οσ` here
/// as a name and as a query.
pub fn fold(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).collect()
}

/// What a match at each place earns before runs: the start of the name, after a separator,
/// or a capital after a lower-case letter.
fn bonuses(hay: &[HayChar]) -> Vec<i32> {
    hay.iter()
        .enumerate()
        .map(|(j, here)| {
            let Some(before) = j.checked_sub(1).map(|i| &hay[i]) else {
                return SCORE_MATCH_START;
            };
            if before.start == here.start {
                return 0;
            }
            match before.source {
                '/' | '\\' => SCORE_MATCH_SLASH,
                '-' | '_' | ':' => SCORE_MATCH_WORD,
                c if c.is_whitespace() => SCORE_MATCH_WORD,
                '.' => SCORE_MATCH_DOT,
                c if c.is_lowercase() && here.source.is_uppercase() => SCORE_MATCH_CAPITAL,
                _ => 0,
            }
        })
        .collect()
}

fn is_subsequence(query: &[char], hay: &[HayChar]) -> bool {
    let mut rest = hay.iter();
    query.iter().all(|q| rest.by_ref().any(|h| h.folded == *q))
}

fn reachable(score: i32) -> bool {
    score > NEG_INF / 2
}

/// The score of placing the query at `at` (indices into `hay`, increasing), as the tables
/// would count it. Counted wide and saturated, as a run past the tables' limits can be
/// longer than an `i32` of points.
fn score_of(at: &[usize], len: usize, bonus: &[i32]) -> i32 {
    let (Some(&first), Some(&last)) = (at.first(), at.last()) else {
        return 0;
    };
    let wide = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
    let mut score = wide(first)
        .saturating_mul(SCORE_GAP_LEADING.into())
        .saturating_add(bonus[first].into());
    for pair in at.windows(2) {
        let step = if pair[1] == pair[0] + 1 {
            SCORE_MATCH_CONSECUTIVE.into()
        } else {
            wide(pair[1] - pair[0] - 1)
                .saturating_mul(SCORE_GAP_INNER.into())
                .saturating_add(bonus[pair[1]].into())
        };
        score = score.saturating_add(step);
    }
    score = score.saturating_add(wide(len - 1 - last).saturating_mul(SCORE_GAP_TRAILING.into()));
    i32::try_from(score).unwrap_or(if score < 0 { i32::MIN } else { i32::MAX })
}

fn build(at: &[usize], hay: &[HayChar], bonus: &[i32], score: i32) -> Match {
    let (Some(&first), Some(&last)) = (at.first(), at.last()) else {
        return Match::empty();
    };
    let mut positions: Vec<usize> = at.iter().map(|&j| hay[j].start).collect();
    positions.dedup();
    Match {
        score,
        positions,
        span: last - first + 1,
        starts_at_boundary: bonus[first] > 0,
        contiguous: at.windows(2).all(|pair| pair[1] == pair[0] + 1),
        word_starts: at
            .iter()
            .enumerate()
            .all(|(k, &j)| (k > 0 && at[k - 1] + 1 == j) || bonus[j] > 0),
    }
}

/// The query as one run, where it first appears; linear in the name's length.
fn substring(query: &[char], hay: &[HayChar], bonus: &[i32]) -> Option<Match> {
    let needle: String = query.iter().collect();
    let mut folded = String::new();
    let mut offsets = Vec::with_capacity(hay.len());
    for h in hay {
        offsets.push(folded.len());
        folded.push(h.folded);
    }
    let byte = folded.find(&needle)?;
    let first = offsets.binary_search(&byte).ok()?;
    let at: Vec<usize> = (first..first + query.len()).collect();
    Some(build(&at, hay, bonus, score_of(&at, hay.len(), bonus)))
}

/// The score of query character `i + 1` at `k` after character `i` at `j`: a run, or a gap
/// and what starting there earns.
fn step(j: usize, k: usize, bonus: &[i32]) -> i32 {
    if k == j + 1 {
        SCORE_MATCH_CONSECUTIVE
    } else {
        (k - j - 1) as i32 * SCORE_GAP_INNER + bonus[k]
    }
}

/// fzy's scoring, solved from the end: `rest[i][j]` is the best the query's characters after
/// `i` can add with character `i` on name character `j`, and `ahead[i][j]` the best of
/// those from `j` on, ready to add an inner gap to. Placing the query from its first
/// character, each at the earliest place that keeps the best score, gives the leftmost of
/// equal placements. Returns that score and placement.
fn align(query: &[char], hay: &[HayChar], bonus: &[i32]) -> (i32, Vec<usize>) {
    let (n, len) = (query.len(), hay.len());
    let mut rest = vec![NEG_INF; n * len];
    let mut ahead = vec![NEG_INF; n * len];
    for i in (0..n).rev() {
        let mut best = NEG_INF;
        for j in (0..len).rev() {
            let at = i * len + j;
            if hay[j].folded == query[i] {
                rest[at] = if i + 1 == n {
                    (len - 1 - j) as i32 * SCORE_GAP_TRAILING
                } else {
                    let next = (i + 1) * len;
                    let mut here = NEG_INF;
                    if j + 1 < len && reachable(rest[next + j + 1]) {
                        here = SCORE_MATCH_CONSECUTIVE + rest[next + j + 1];
                    }
                    if j + 2 < len && reachable(ahead[next + j + 2]) {
                        here = here.max(ahead[next + j + 2] - SCORE_GAP_INNER * (j as i32 + 1));
                    }
                    here
                };
                if reachable(rest[at]) {
                    best = best.max(SCORE_GAP_INNER * j as i32 + bonus[j] + rest[at]);
                }
            }
            ahead[at] = best;
        }
    }
    let first = |j: usize| j as i32 * SCORE_GAP_LEADING + bonus[j] + rest[j];
    let starts = || (0..len).filter(|&j| reachable(rest[j]));
    let score = starts().map(first).max().unwrap_or(NEG_INF);
    let mut placed = Vec::with_capacity(n);
    placed.extend(starts().find(|&j| first(j) == score));
    for i in 1..n {
        let Some(&j) = placed.last() else { break };
        let wanted = rest[(i - 1) * len + j];
        let next = (j + 1..len).find(|&k| {
            reachable(rest[i * len + k]) && step(j, k, bonus) + rest[i * len + k] == wanted
        });
        placed.extend(next);
    }
    (score, placed)
}

fn match_folded(query: &[char], hay: &[HayChar], bonus: &[i32]) -> Option<Match> {
    if query.is_empty() {
        return Some(Match::empty());
    }
    if query.len() > hay.len() || !is_subsequence(query, hay) {
        return None;
    }
    if query.len() > MAX_QUERY_CHARS || hay.len() > MAX_HAYSTACK_CHARS {
        return substring(query, hay, bonus);
    }
    let (score, at) = align(query, hay, bonus);
    Some(build(&at, hay, bonus, score))
}

/// The best placement of `query`'s characters in `haystack`, in order and ignoring case, or
/// None where they are not all there. An empty query matches with nothing placed. Past the
/// length limits, only the query as one run matches.
pub fn match_str(query: &str, haystack: &str) -> Option<Match> {
    let hay = fold_hay(haystack);
    match_folded(&fold_query(query), &hay, &bonuses(&hay))
}

/// A match a list shows ([`Match::is_crisp`]). A name that holds the query as typed always
/// matches, as that run where a scattered placement would not be shown.
pub fn match_crisp(query: &str, haystack: &str) -> Option<Match> {
    let query = fold_query(query);
    let hay = fold_hay(haystack);
    let bonus = bonuses(&hay);
    let found = match_folded(&query, &hay, &bonus)?;
    if found.is_crisp(query.len()) {
        Some(found)
    } else {
        substring(&query, &hay, &bonus)
    }
}

/// Byte ranges sorted, with overlapping and adjacent ones joined, and empty ones dropped.
pub fn merge_ranges(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.retain(|r| r.start < r.end);
    ranges.sort_by_key(|r| (r.start, r.end));
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for range in ranges {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}

/// Sorts matches best first: the higher score, then the tighter span, then the shorter name
/// (`haystack_chars` long). A stable sort keeps the list's own order after that.
pub fn rank_key(found: &Match, haystack_chars: usize) -> (Reverse<i32>, usize, usize) {
    (Reverse(found.score), found.span, haystack_chars)
}

#[cfg(test)]
mod tests;
