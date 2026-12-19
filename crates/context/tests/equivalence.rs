//! Compare the production cuts with deliberately simple, independent searches.
//! These exercise many more combinations than a scripted conversation can.

use janus_context::{
    Folding, RoundCost, TextSize, attachment_budget, attachment_ends, attachment_tokens, byte_ends,
    byte_floor, clipped_ends, fair_shares, head, history_gap, index_gap, page, tail, weight,
};

struct Cost(usize, usize);

impl RoundCost for Cost {
    fn inline_tokens(&self) -> usize {
        self.0
    }

    fn folded_tokens(&self) -> usize {
        self.1
    }
}

/// The original host algorithm, summing every candidate from scratch. Widen
/// the arithmetic here so it can also check extreme costs and token limits.
fn reference(fixed: usize, rounds: &[Cost], previous: Folding, budget: usize) -> (usize, usize) {
    let fixed = fixed as u128;
    let budget = budget as u128;
    let total = |k: usize, t: usize| {
        fixed
            + if t == 0 { 0 } else { 64 }
            + rounds[t..k].iter().map(|r| r.1 as u128).sum::<u128>()
            + rounds[k..].iter().map(|r| r.0 as u128).sum::<u128>()
    };
    let (mut k, mut t) = (previous.folded, previous.terse);
    if total(k, t) > budget {
        let target = (budget * 3 / 4).max(fixed + budget.saturating_sub(fixed) / 2);
        while k + 1 < rounds.len() && total(k, t) > target {
            k += 1;
        }
        while t < k && total(k, t) > target {
            t += 1;
        }
    }
    (k, t)
}

#[test]
fn incremental_totals_match_recounting_at_every_valid_cut() {
    // Labels can cost more than short results. The first terse range adds a
    // 64-token charge, so neither stage can assume strictly decreasing costs.
    let rounds = [
        Cost(4, 40),
        Cost(500, 3),
        Cost(80, 112),
        Cost(0, 0),
        Cost(1, 70),
        Cost(2000, 600),
        Cost(999, 5),
        Cost(2048, 1),
        Cost(usize::MAX, 1),
        Cost(17, usize::MAX),
        Cost(usize::MAX, usize::MAX),
    ];
    for n in 0..=rounds.len() {
        let costs = &rounds[..n];
        for folded in 0..n.max(1) {
            for terse in 0..=folded {
                let before = Folding { folded, terse };
                for fixed in [0, 1, 100, 800, 7000, usize::MAX] {
                    for budget in [0, 1, 63, 64, 65, 504, 1024, 2048, 5000, 7500, usize::MAX] {
                        let got = before.fit(fixed, costs, budget);
                        assert_eq!(
                            (got.folded, got.terse),
                            reference(fixed, costs, before, budget),
                            "n={n}, cut={folded}/{terse}, fixed={fixed}, budget={budget}",
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn a_full_fold_reads_each_round_at_most_four_times() {
    use std::cell::Cell;
    struct Counted(Cell<usize>);
    impl RoundCost for Counted {
        fn inline_tokens(&self) -> usize {
            self.0.set(self.0.get() + 1);
            200
        }
        fn folded_tokens(&self) -> usize {
            self.0.set(self.0.get() + 1);
            40
        }
    }
    let rounds: Vec<_> = (0..200).map(|_| Counted(Cell::new(0))).collect();
    let cut = Folding::default().fit(0, &rounds, 1);
    assert_eq!((cut.folded, cut.terse), (199, 199));
    assert!(rounds.iter().all(|round| round.0.get() <= 4));
}

#[test]
fn smaller_round_lists_repair_stale_cuts_and_refusals_always_progress() {
    let stale = Folding {
        folded: usize::MAX,
        terse: usize::MAX,
    };
    for n in 0usize..=200 {
        let rounds: Vec<_> = (0..n).map(|i| Cost(i, i * 2)).collect();
        let repaired = stale.fit(0, &rounds, 0);
        let last = n.saturating_sub(1);
        assert_eq!((repaired.folded, repaired.terse), (last, last));
        let mut cut = Folding::default();
        while let Some(next) = cut.further(n) {
            assert!(next.folded <= last && next.terse <= next.folded);
            assert!(next.folded >= cut.folded && next.terse >= cut.terse);
            assert!(next.folded > cut.folded || next.terse > cut.terse);
            cut = next;
        }
        assert_eq!((cut.folded, cut.terse), (last, last));
    }
}

#[test]
fn history_bisection_matches_trying_every_suffix() {
    for system in 0..=2 {
        for count in 0..=60 {
            let starts: Vec<_> = (0..count).map(|n| system + 2 * n).collect();
            for omit in 1..=count * 2 + 1 {
                let expected = starts.get(1).into_iter().chain([&system]).find_map(|&a| {
                    starts
                        .iter()
                        .copied()
                        .find(|&b| b >= a + omit)
                        .map(|b| (a, b))
                });
                let got = history_gap(system, &starts, |gap| gap.end - gap.start >= omit);
                assert_eq!(got.map(|gap| (gap.start, gap.end)), expected);
            }
        }
    }
}

#[test]
fn an_index_keeps_its_edges_even_if_they_exceed_the_budget() {
    let lines = ["规则", "a", "b", "a long request", "最新"].map(str::to_owned);
    let total = lines.iter().map(|s| weight(s) + 1).sum::<usize>();
    assert!(index_gap(&[], 0).is_none());
    assert!(index_gap(&lines[..2], 0).is_none());
    assert!(index_gap(&lines, total).is_none());
    let gap = index_gap(&lines, total - 1).unwrap();
    assert_eq!((gap.start, gap.end), (1, 2));
    let gap = index_gap(&lines, 0).unwrap();
    assert_eq!((gap.start, gap.end), (1, 4));
}

#[test]
fn raw_byte_cuts_match_searching_all_utf8_boundaries() {
    let text = "aé\n中文😀👍🏾e\u{301}\r\n𐀀xyz";
    let boundaries: Vec<_> = text
        .char_indices()
        .map(|(i, _)| i)
        .chain([text.len()])
        .collect();
    for front in 0..=text.len() + 1 {
        let i = *boundaries.iter().rev().find(|&&i| i <= front).unwrap();
        assert_eq!(byte_floor(text, front), i);
        for back in 0..=text.len() + 1 {
            let cut = byte_ends(text, front, back);
            if front + back >= text.len() {
                assert_eq!(cut, None);
            } else {
                let j = *boundaries
                    .iter()
                    .find(|&&j| j + back >= text.len())
                    .unwrap();
                assert_eq!(cut, Some((&text[..i], &text[j..])));
            }
        }
    }
}

#[test]
fn all_unicode_cuts_are_maximal_and_paging_is_lossless() {
    let text = "aé\n中文😀👍🏾e\u{301}\r\n𐀀xyz";
    let size = TextSize::measure(text);
    for cut in 0..=text.len() {
        if text.is_char_boundary(cut) {
            let both = TextSize::measure(&text[..cut]).append(&text[cut..]);
            assert_eq!(both.tokens(), size.tokens());
            assert_eq!(both.weight(), size.weight());
        }
    }
    for room in 0..=weight(text) + 1 {
        let front = head(text, room);
        let back = tail(text, room);
        assert!(weight(front) <= room && weight(back) <= room);
        if let Some(c) = text[front.len()..].chars().next() {
            assert!(weight(front) + weight(&c.to_string()) > room);
        }
        if let Some(c) = text[..text.len() - back.len()].chars().next_back() {
            assert!(weight(back) + weight(&c.to_string()) > room);
        }
        let mut offset = 0;
        let mut read = String::new();
        loop {
            let part = page(text, offset, room);
            assert_eq!(part.offset, offset);
            assert!(weight(part.content) <= room.max(8));
            read.push_str(part.content);
            let Some(next) = part.next else { break };
            assert!(next > offset && text.is_char_boundary(next));
            offset = next;
        }
        assert_eq!(read, text);
        if let Some((a, b)) = clipped_ends(text, room) {
            assert!(text.starts_with(a) && text.ends_with(b));
            assert!(a.len() + b.len() < text.len());
            assert!(weight(a) + weight(b) <= room);
        } else {
            assert!(weight(text) <= room);
        }
        if attachment_tokens(text) > room {
            let (a, b) = attachment_ends(text, room);
            assert!(text.starts_with(a) && text.ends_with(b));
            assert!(a.len() + b.len() < text.len());
            assert!(attachment_tokens(a) <= room / 3);
            assert!(attachment_tokens(b) <= room / 3);
        }
    }
}

#[test]
fn attachments_share_a_single_pool_without_charging_binary_files() {
    let files = [None, Some(30), Some(0), Some(123), Some(3), None, Some(30)];
    for window in 0..=300 {
        let budget = attachment_budget(window);
        let shares = fair_shares(files.into_iter().map(|n| n.unwrap_or(0)), budget);
        let requested = files.iter().flatten().sum::<usize>();
        assert_eq!(
            shares.iter().map(|s| s.allowed).sum::<usize>(),
            requested.min(budget)
        );
        for (need, got) in files.iter().zip(shares) {
            assert_eq!(got.needed, need.unwrap_or(0));
            assert!(got.allowed <= got.needed);
        }
    }
}
