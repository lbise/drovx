use super::*;

fn highlighted<'a>(found: &Match, hay: &'a str) -> Vec<&'a str> {
    found.ranges(hay).into_iter().map(|r| &hay[r]).collect()
}

fn score(query: &str, hay: &str) -> i32 {
    match_str(query, hay).expect("a match").score
}

/// Whether every character of `query` is in `hay`, in order, ignoring case: stated without
/// the matcher.
fn in_order(query: &str, hay: &str) -> bool {
    let hay: Vec<char> = hay.chars().flat_map(char::to_lowercase).collect();
    let mut rest = hay.into_iter();
    query
        .chars()
        .flat_map(char::to_lowercase)
        .all(|q| rest.any(|h| h == q))
}

/// The ranges are inside `hay`, on character boundaries, sorted and apart.
fn assert_ranges_valid(ranges: &[Range<usize>], hay: &str) {
    for r in ranges {
        assert!(r.start < r.end && r.end <= hay.len(), "{r:?} in {hay:?}");
        assert!(hay.is_char_boundary(r.start) && hay.is_char_boundary(r.end));
    }
    for pair in ranges.windows(2) {
        assert!(pair[0].end < pair[1].start, "{ranges:?} in {hay:?}");
    }
}

#[test]
fn an_empty_query_matches_with_nothing_placed() {
    let found = match_str("", "Split right").expect("a match");
    assert_eq!(found.score, 0);
    assert!(found.positions.is_empty() && found.ranges("Split right").is_empty());
    assert!(match_crisp("", "anything").is_some());
}

#[test]
fn letters_must_all_be_there_in_order() {
    assert!(match_str("splr", "Split right").is_some());
    assert!(match_str("rspl", "Split right").is_none());
    assert!(match_str("splitx", "Split right").is_none());
    assert!(match_str("longer than it", "short").is_none());
    assert!(
        match_str("SPLR", "split right").is_some(),
        "case is ignored"
    );
}

#[test]
fn exact_beats_prefix_beats_word_start_beats_middle_beats_scattered() {
    let exact = score("pane", "pane");
    let prefix = score("pane", "panel");
    let word = score("pane", "move pane");
    let middle = score("pane", "windowpane");
    let scattered = score("pane", "parent node");
    assert!(exact > prefix, "{exact} {prefix}");
    assert!(prefix > word, "{prefix} {word}");
    assert!(word > middle, "{word} {middle}");
    assert!(middle > scattered, "{middle} {scattered}");
}

#[test]
fn separators_and_capitals_start_words() {
    for hay in [
        "x/bar", "x\\bar", "x bar", "x-bar", "x_bar", "x:bar", "x.bar", "xBar",
    ] {
        let found = match_str("b", hay).expect("a match");
        assert!(found.starts_at_boundary, "{hay}");
        assert!(score("b", hay) > score("b", "xbar"), "{hay}");
    }
    // A slash starts more than a space, a space more than a capital, a capital more than a dot.
    assert!(score("b", "x/bar") > score("b", "x bar"));
    assert!(score("b", "x bar") > score("b", "xBar"));
    assert!(score("b", "xBar") > score("b", "x.bar"));
    assert!(!match_str("b", "xbar").unwrap().starts_at_boundary);
}

#[test]
fn the_placement_shown_is_the_one_that_reads_as_words() {
    let hay = "Split right";
    let found = match_str("splr", hay).unwrap();
    assert_eq!(found.ranges(hay), [0..3, 6..7]);
    assert_eq!(highlighted(&found, hay), ["Spl", "r"]);
    assert!(found.starts_at_boundary && !found.contiguous);

    let hay = "Close pane or tab…";
    assert_eq!(
        highlighted(&match_str("clpt", hay).unwrap(), hay),
        ["Cl", "p", "t"]
    );
    // The run, not the first letters that happen to fit.
    let hay = "Show sidebar";
    let found = match_str("bar", hay).unwrap();
    assert_eq!(highlighted(&found, hay), ["bar"]);
    assert!(found.contiguous);
}

#[test]
fn of_equal_places_the_earlier_is_shown() {
    let found = match_str("b", "a b b").unwrap();
    assert_eq!(found.positions, [2]);
    // o at 1 then a gap, or a gap then o at 2 in a run with k: both score
    // 950 + 1000 - 10, and the placement shown is the leftmost.
    let found = match_str("bok", "book").unwrap();
    assert_eq!((found.positions, found.score), (vec![0, 1, 3], 1940));
    // [0, 1, 4, 5, 7] scores 950 + 1000 - 20 + 1000 - 10 as well; [0, 1, 3, 6, 7] is
    // leftmost at the first place they differ.
    let found = match_str("aaaba", "aabaabba").unwrap();
    assert_eq!((found.positions, found.score), (vec![0, 1, 3, 6, 7], 2920));
    let found = match_str("ab", "ab ab").unwrap();
    assert_eq!(found.positions, [0, 1]);
}

#[test]
fn ties_go_to_the_tighter_then_the_shorter_name() {
    let tight = match_str("ab", "a b").unwrap();
    let loose = match_str("ab", "a  b").unwrap();
    assert!(tight.span < loose.span);
    assert!(rank_key(&tight, 3) < rank_key(&loose, 4));
    let same = match_str("ab", "ab").unwrap();
    assert!(rank_key(&same, 2) < rank_key(&same, 3), "shorter first");
}

#[test]
fn abbreviations_are_crisp_and_letters_scattered_through_words_are_not() {
    for (query, hay) in [
        ("splr", "Split right"),
        ("zmp", "Zoom pane"),
        ("clpt", "Close pane or tab…"),
        ("cpid", "Copy pane ID"),
        ("sbar", "Show sidebar"),
        ("rconf", "Reload config"),
        ("jbm", "JetBrainsMono Nerd Font"),
        ("bar", "Show sidebar"),
        ("lose", "Close app"),
    ] {
        assert!(match_crisp(query, hay).is_some(), "{query} in {hay}");
    }
    for (query, hay) in [
        ("close", "Increase terminal font size"),
        ("dev", "Find previous"),
        ("tests", "Collapse other hosts"),
        // A word's first letter, then letters strewn through the middle of another.
        ("sdbr", "Show sidebar"),
    ] {
        let found = match_str(query, hay).expect("letters in order");
        assert!(!found.is_crisp(query.chars().count()), "{query} in {hay}");
        assert!(match_crisp(query, hay).is_none(), "{query} in {hay}");
    }
}

#[test]
fn word_starts_tells_initials_from_letters_inside_words() {
    for (query, hay, initials) in [
        ("fsize", "Font size", true),
        ("splr", "Split right", true),
        ("clpt", "Close pane or tab…", true),
        ("osc", "Copy on selection", false),
        ("zmp", "Zoom pane", false),
        ("bar", "Show sidebar", false),
    ] {
        let found = match_str(query, hay).expect("letters in order");
        assert_eq!(found.word_starts, initials, "{query} in {hay}");
    }
}

#[test]
fn a_name_that_holds_the_query_is_always_crisp() {
    // A long way in, the run alone scores low; it is still shown, as the run.
    let hay = format!("q{}xz {}", "w".repeat(60), "xz");
    let found = match_crisp("xz", &hay).expect("a crisp match");
    assert!(found.contiguous);
}

#[test]
fn unicode_ranges_stay_on_character_boundaries() {
    for (query, hay, expect) in [
        ("rose", "Rosé Pine", vec!["Ros", "e"]),
        ("rosé", "Rosé Pine", vec!["Rosé"]),
        ("frappe", "Catppuccin Frappé", vec![]),
        ("frap", "Catppuccin Frappé", vec!["Frap"]),
        ("i", "İstanbul", vec!["İ"]),
        ("ist", "İstanbul", vec!["İst"]),
        ("k", "\u{212A}elvin", vec!["\u{212A}"]),
        ("при", "Привет мир", vec!["При"]),
        ("мир", "Привет мир", vec!["мир"]),
        ("日本", "日本語 tab", vec!["日本"]),
        ("tab", "日本語 tab", vec!["tab"]),
        ("e", "e\u{301}cole", vec!["e"]),
        ("ab", "👩\u{200D}💻 a b", vec!["a", "b"]),
    ] {
        let found = match_str(query, hay);
        if expect.is_empty() {
            assert!(found.is_none(), "{query} in {hay}");
            continue;
        }
        let found = found.unwrap_or_else(|| panic!("{query} in {hay}"));
        assert_ranges_valid(&found.ranges(hay), hay);
        assert_eq!(highlighted(&found, hay), expect, "{query} in {hay}");
    }
}

#[test]
fn ranges_from_another_name_are_dropped_not_sliced() {
    let found = match_str("é", "é").unwrap();
    assert!(found.ranges("").is_empty());
    let found = match_str("b", "xxb").unwrap();
    assert!(found.ranges("é").is_empty(), "offset 2 is inside é");
}

#[test]
fn merging_sorts_and_joins_ranges() {
    assert_eq!(
        merge_ranges(vec![5..7, 0..2, 2..3, 6..9, 4..4]),
        [0..3, 5..9]
    );
    assert!(merge_ranges(Vec::new()).is_empty());
}

#[test]
fn long_input_is_matched_as_a_run_without_the_tables() {
    let query = "a".repeat(MAX_QUERY_CHARS + 1);
    let hay = format!("x {query} y");
    let found = match_str(&query, &hay).expect("the run");
    assert!(found.contiguous);
    assert_eq!(highlighted(&found, &hay), [query.as_str()]);
    let scattered: String = query.chars().flat_map(|c| [c, '-']).collect();
    assert!(match_str(&query, &scattered).is_none());

    for len in [600, 4000] {
        let hay = format!("{}needle", "z".repeat(len));
        let found = match_str("needle", &hay).expect("the run");
        assert_eq!(found.ranges(&hay).first().map(|r| r.start), Some(len));
        assert_eq!(highlighted(&found, &hay), ["needle"]);
        assert!(
            match_str("nedl", &hay).is_none(),
            "scattered past the limit"
        );
    }
    for len in 65..=200 {
        let query = "q".repeat(len);
        assert!(match_str(&query, &"q".repeat(len - 1)).is_none());
    }
}

#[test]
fn a_run_too_long_to_score_in_points_saturates() {
    // Past two million characters a run's points no longer fit an i32.
    let query = "a".repeat(2_200_000);
    let hay = format!("é {query} z");
    let found = match_str(&query, &hay).expect("the run");
    assert_eq!(found.score, i32::MAX);
    let ranges = found.ranges(&hay);
    assert_ranges_valid(&ranges, &hay);
    let spans: Vec<(usize, usize)> = ranges.iter().map(|r| (r.start, r.end)).collect();
    assert_eq!(spans, [(3, 3 + query.len())], "é is two bytes");
    let crisp = match_crisp(&query, &hay).expect("crisp");
    assert_eq!(crisp.ranges(&hay), ranges);
}

#[test]
fn fold_is_the_one_lower_case_both_sides_use() {
    assert_eq!(fold("ΟΣ"), "οσ");
    assert_eq!(fold("Rosé PINE"), "rosé pine");
    let found = match_crisp("ΟΣ", "ΟΣ").expect("a name matches itself");
    assert_eq!(highlighted(&found, "ΟΣ"), ["ΟΣ"]);
    assert!(match_crisp(&fold("ΟΣ"), "ΟΣ").is_some());
}

/// A fixed-seed xorshift, so the property runs the same way every time.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn word(&mut self, alphabet: &[char], max: usize) -> String {
        let len = self.below(max + 1);
        (0..len)
            .map(|_| alphabet[self.below(alphabet.len())])
            .collect()
    }
}

#[test]
fn any_query_matches_exactly_when_its_letters_are_in_order_and_ranges_are_valid() {
    let alphabet = [
        'a', 'b', 'A', 'B', ' ', '-', '/', '.', 'é', 'É', 'İ', 'ß', '日', 'K', '\u{212A}', '😀',
    ];
    let mut rng = Rng(0x5eed_f00d_cafe_d00d);
    let mut matched = 0;
    for _ in 0..4000 {
        let hay = rng.word(&alphabet, 24);
        let query = rng.word(&alphabet, 5);
        let found = match_str(&query, &hay);
        assert_eq!(
            found.is_some(),
            in_order(&query, &hay),
            "{query:?} in {hay:?}"
        );
        assert_eq!(found, match_str(&query, &hay), "deterministic");
        let Some(found) = found else { continue };
        matched += 1;
        let ranges = found.ranges(&hay);
        assert_ranges_valid(&ranges, &hay);
        // The highlighted characters hold the query, in order.
        let lit: String = ranges.iter().map(|r| &hay[r.clone()]).collect();
        assert!(in_order(&query, &lit), "{query:?} lit {lit:?} in {hay:?}");
        if let Some(crisp) = match_crisp(&query, &hay) {
            assert_ranges_valid(&crisp.ranges(&hay), &hay);
        }
        let folded = |s: &str| s.chars().flat_map(char::to_lowercase).collect::<String>();
        if folded(&hay).contains(&folded(&query)) {
            assert!(match_crisp(&query, &hay).is_some(), "{query:?} in {hay:?}");
        }
    }
    assert!(matched > 1000, "the inputs exercise matches: {matched}");
}

/// Every placement of `query` in `hay`, as indices into the folded name.
fn placements(query: &[char], hay: &[HayChar]) -> Vec<Vec<usize>> {
    fn from(
        q: &[char],
        hay: &[HayChar],
        start: usize,
        out: &mut Vec<Vec<usize>>,
        at: &mut Vec<usize>,
    ) {
        let Some((first, rest)) = q.split_first() else {
            out.push(at.clone());
            return;
        };
        for j in start..hay.len() {
            if hay[j].folded == *first {
                at.push(j);
                from(rest, hay, j + 1, out, at);
                at.pop();
            }
        }
    }
    let mut out = Vec::new();
    from(query, hay, 0, &mut out, &mut Vec::new());
    out
}

#[test]
fn the_tables_find_the_best_score_and_the_leftmost_placement_with_it() {
    let alphabet = ['a', 'b', 'B', ' ', '-'];
    let mut rng = Rng(0x0dd_ba11_5eed);
    for _ in 0..3000 {
        let hay = rng.word(&alphabet, 10);
        let query = rng.word(&alphabet[..3], 4);
        let (q, h) = (fold_query(&query), fold_hay(&hay));
        let all = placements(&q, &h);
        if q.is_empty() || all.is_empty() {
            continue;
        }
        let bonus = bonuses(&h);
        // By enumeration: the best score, and the smallest placement that has it.
        let best = all.iter().map(|at| score_of(at, h.len(), &bonus)).max();
        let leftmost = all
            .iter()
            .filter(|at| Some(score_of(at, h.len(), &bonus)) == best)
            .min();
        let (score, placed) = align(&q, &h, &bonus);
        assert_eq!(Some(score), best, "{query:?} in {hay:?}");
        assert_eq!(Some(&placed), leftmost, "{query:?} in {hay:?}");
    }
}
