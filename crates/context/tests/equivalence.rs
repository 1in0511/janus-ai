//! Compare the production cuts with deliberately simple, independent searches.
//! These exercise many more combinations than a scripted conversation can.

use janus_context::{
    CachePrice, Candidate, Cut, FrameBudget, ItemCost, Room, TextSize, attachment_budget,
    attachment_ends, attachment_tokens, byte_ends, byte_floor, clipped_ends, fair_shares, head,
    history_gap, index_gap, left_out, page, pick, tail, weight,
};

/// In full, folded, and put at the end of the folded part.
#[derive(Clone, Copy, Debug)]
struct Cost(usize, usize, usize);

impl ItemCost for Cost {
    fn inline_tokens(&self) -> usize {
        self.0
    }

    fn folded_tokens(&self) -> usize {
        self.1
    }

    fn appended_tokens(&self) -> usize {
        self.2
    }
}

/// How many tokens folding an item takes out of a frame. An item can fold into more
/// than it was, which takes nothing out.
fn saving(cost: &Cost) -> u128 {
    (cost.0 as u128).saturating_sub(cost.1 as u128)
}

/// Where the cut goes when a fold is due, trying every place from scratch: the first one
/// after which the items before the newest fit their room, those of an earlier request
/// the smaller one.
fn due(items: &[Cost], cut: usize, room: &Room) -> usize {
    let last = items.len().saturating_sub(1);
    let fits = |at: usize| {
        (at..last).all(|first| {
            let kept: u128 = items[first..last].iter().map(saving).sum();
            let allowed = if first < room.own {
                room.keep.min(room.carry)
            } else {
                room.keep
            };
            kept <= allowed as u128
        })
    };
    (cut..=last).find(|&at| fits(at)).unwrap_or(last)
}

/// The policy as it is described, with every total counted anew. `paid` starts at zero,
/// so one step can be compared.
fn reference(items: &[Cost], from: Cut, room: &Room, price: CachePrice) -> (usize, usize) {
    let last = items.len().saturating_sub(1);
    let cut = from.at.min(last);
    let at = due(items, cut, room);
    let aside = from.aside as u128;
    let whole: u128 =
        items[cut..].iter().map(|i| i.0 as u128).sum::<u128>() + room.fixed as u128 + aside;
    let kept: u128 = items[at..last].iter().map(saving).sum();
    let outlived = at > cut || kept + aside > room.keep as u128;
    let stale: u128 =
        items[cut..at].iter().map(saving).sum::<u128>() + if outlived { aside } else { 0 };
    let added: u128 = items[cut..at].iter().map(|i| i.2 as u128).sum();
    let anew = added > room.spare as u128;
    let again: u128 = items[cut..at].iter().map(|i| i.1 as u128).sum::<u128>()
        + items[at..last].iter().map(|i| i.0 as u128).sum::<u128>()
        + if anew { room.relaid as u128 } else { 0 };
    let rent = stale.saturating_mul(price.read as u128);
    let price = again.saturating_mul(price.write.saturating_sub(price.read) as u128);
    let over = whole > room.budget as u128;
    if !over && (stale == 0 || rent < price) {
        return (cut, from.aside);
    }
    // Over the budget still: one item more at a time, but for the newest.
    let at = (at..=last)
        .find(|&end| {
            let out: u128 = items[cut..end].iter().map(saving).sum();
            whole - aside - out <= room.budget as u128
        })
        .unwrap_or(last);
    (at, 0)
}

/// A small generator, so that the cases are the same on every machine.
fn numbers(mut seed: u64) -> impl FnMut(usize) -> usize {
    move |below| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % below as u64) as usize
    }
}

const SIZES: [usize; 12] = [
    0,
    1,
    3,
    40,
    64,
    500,
    2048,
    8192,
    32_000,
    200_000,
    usize::MAX - 1,
    usize::MAX,
];
const PRICES: [CachePrice; 6] = [
    CachePrice {
        read: 0,
        write: 1000,
    },
    CachePrice {
        read: 20,
        write: 1000,
    },
    CachePrice {
        read: 50,
        write: 1250,
    },
    CachePrice {
        read: 100,
        write: 1000,
    },
    CachePrice {
        read: 1000,
        write: 1000,
    },
    CachePrice {
        read: u32::MAX,
        write: u32::MAX,
    },
];

#[test]
fn a_plan_matches_counting_every_place_anew() {
    let mut random = numbers(0x9e37_79b9_7f4a_7c15);
    for case in 0..60_000 {
        let extreme = case % 3 == 0;
        let size = |random: &mut dyn FnMut(usize) -> usize| match extreme {
            true => SIZES[random(SIZES.len())],
            false => random(3000),
        };
        let items: Vec<Cost> = (0..random(12))
            .map(|_| Cost(size(&mut random), size(&mut random), size(&mut random)))
            .collect();
        let cut = random(items.len() + 2);
        let room = Room {
            fixed: size(&mut random),
            budget: size(&mut random).saturating_mul(1 + random(8)),
            keep: size(&mut random),
            carry: size(&mut random),
            own: random(items.len() + 2),
            spare: size(&mut random).saturating_mul(random(6)),
            relaid: size(&mut random),
        };
        let price = PRICES[random(PRICES.len())];
        let from = Cut::with_aside(cut, size(&mut random) * random(2));
        let got = from.plan(&items, room, price);
        assert_eq!(
            (got.at, got.aside),
            reference(&items, from, &room, price),
            "{items:?}, {from:?}, {room:?}, {price:?}"
        );
        // It only moves forwards, and never past the newest item.
        assert!(got.at >= cut.min(items.len().saturating_sub(1)));
        assert!(got.at <= items.len().saturating_sub(1));
    }
}

#[test]
fn a_fold_comes_with_the_request_that_makes_waiting_cost_as_much() {
    let mut random = numbers(0xd1b5_4a32_d192_ed03);
    for _ in 0..300 {
        let items: Vec<Cost> = (0..120)
            .map(|_| Cost(200 + random(6000), random(60), 0))
            .collect();
        let price = PRICES[1 + random(3)];
        let keep = 8000 + random(30_000);
        let room = Room {
            fixed: 2000,
            budget: usize::MAX,
            keep,
            carry: keep,
            own: 0,
            spare: 0,
            relaid: 0,
        };
        let (mut cut, mut read, mut folds) = (Cut::default(), 0u128, 0);
        for n in 1..=items.len() {
            let now = &items[..n];
            let at = due(now, cut.at, &room);
            // What reading the stale rounds has cost since the last fold, and what
            // folding them here sends once more.
            read += now[cut.at..at].iter().map(saving).sum::<u128>() * price.read as u128;
            let again = now[cut.at..at].iter().map(|i| i.1 as u128).sum::<u128>()
                + now[at..n - 1].iter().map(|i| i.0 as u128).sum::<u128>();
            let cost = again * (price.write - price.read) as u128;
            let next = cut.plan(now, room, price);
            assert_eq!(next.at != cut.at, at != cut.at && read >= cost);
            if next.at != cut.at {
                assert_eq!(next.at, at);
                read = 0;
                folds += 1;
            }
            cut = next;
        }
        assert!(folds > 0);
    }
}

#[test]
fn planning_reads_each_item_a_few_times_only() {
    use std::cell::Cell;
    struct Counted(Cell<usize>);
    impl ItemCost for Counted {
        fn inline_tokens(&self) -> usize {
            self.0.set(self.0.get() + 1);
            200
        }
        fn folded_tokens(&self) -> usize {
            self.0.set(self.0.get() + 1);
            40
        }
        fn appended_tokens(&self) -> usize {
            self.0.set(self.0.get() + 1);
            40
        }
    }
    let items: Vec<_> = (0..2000).map(|_| Counted(Cell::new(0))).collect();
    let room = Room {
        fixed: 0,
        budget: 1,
        keep: 100_000,
        carry: 100_000,
        own: 0,
        spare: 0,
        relaid: 1000,
    };
    let cut = Cut::default().plan(&items, room, PRICES[2]);
    assert_eq!(cut.at, 1999);
    assert!(items.iter().all(|item| item.0.get() <= 8));
}

/// What counts against a round: 175 for each doubling of its age, where 500 tokens more or
/// less say nothing, 100 for each of its size, and what its kind adds.
fn rank(round: &Candidate) -> f64 {
    let age = (round.age as f64 + 500.).log2();
    let size = (round.tokens.max(64) as f64).log2();
    // Rounded, for the ranks of two rounds to be equal when they should be.
    (175. * age + 100. * size + round.handicap as f64).round()
}

#[test]
fn every_round_is_picked_unless_better_ones_took_its_room() {
    let mut next = numbers(0x51c4);
    for case in 0..20_000 {
        let mut doubled = 0;
        let mut rounds: Vec<Candidate> = (0..next(12))
            .map(|_| {
                // Whole doublings, where the straight lines between them make no difference.
                doubled += next(3);
                Candidate {
                    tokens: 64 << next(6),
                    age: (500 << doubled) - 500,
                    handicap: [-500, 0, 100, 650, -35][next(5)],
                    earlier: false,
                }
            })
            .collect();
        rounds.reverse();
        let earlier = next(rounds.len() + 1);
        rounds[..earlier].iter_mut().for_each(|r| r.earlier = true);
        let (keep, carry) = (next(6000), next(3000));
        let picked = pick(&rounds, keep, carry);
        let label = format!("{case}: {keep}, {carry}, {picked:?}");
        assert!(picked.is_sorted_by(|a, b| a < b), "{label}");
        let taken = |better_than: Option<usize>, only_earlier: bool| -> usize {
            let before = |i: usize, than: usize| {
                let (a, b) = (rank(&rounds[i]), rank(&rounds[than]));
                a < b || a == b && i > than
            };
            picked
                .iter()
                .filter(|&&i| better_than.is_none_or(|than| before(i, than)))
                .filter(|&&i| !only_earlier || rounds[i].earlier)
                .map(|&i| rounds[i].tokens)
                .sum()
        };
        assert!(taken(None, false) <= keep, "{label}");
        assert!(taken(None, true) <= carry, "{label}");
        for (i, round) in rounds.iter().enumerate() {
            let room = taken(Some(i), false) + round.tokens <= keep
                && (!round.earlier || taken(Some(i), true) + round.tokens <= carry);
            assert_eq!(picked.contains(&i), room, "{label}: {i}");
        }
    }
}

#[test]
fn a_cut_beyond_a_shorter_list_is_repaired_and_refusals_always_progress() {
    for n in 0usize..=200 {
        let items: Vec<_> = (0..n).map(|i| Cost(i, i * 2, 0)).collect();
        let last = n.saturating_sub(1);
        let room = Room {
            fixed: 0,
            budget: usize::MAX,
            keep: usize::MAX,
            carry: usize::MAX,
            own: 0,
            spare: 0,
            relaid: 0,
        };
        let stale = Cut::new(usize::MAX);
        assert_eq!(stale.plan(&items, room, PRICES[2]).at, last);
        let mut cut = Cut::default();
        let mut steps = 0;
        while let Some(next) = cut.further(n) {
            assert!(next.at > cut.at && next.at <= last);
            cut = next;
            steps += 1;
        }
        assert_eq!(cut.at, last);
        assert!(steps <= 9, "{steps}");
    }
}

#[test]
fn leaving_lines_out_takes_as_few_as_leave_half_of_the_room() {
    let mut random = numbers(0xa076_1d64_78bd_642f);
    for case in 0..20_000 {
        let mut size = || match case % 4 {
            0 => SIZES[random(SIZES.len())],
            _ => random(300),
        };
        let room = size().saturating_mul(3);
        let sizes: Vec<usize> = (0..case % 30).map(|_| size()).collect();
        let rest = |out: usize| sizes[out..].iter().map(|&s| s as u128).sum::<u128>();
        let expected = if rest(0) <= room as u128 {
            0
        } else {
            (0..=sizes.len())
                .find(|&out| rest(out) <= (room / 2) as u128)
                .unwrap()
        };
        assert_eq!(left_out(&sizes, room), expected, "{sizes:?} in {room}");
    }
}

#[test]
fn what_a_frame_gives_its_parts_always_fits_it() {
    for input in [
        0,
        3000,
        8192,
        32_000,
        128_000,
        400_000,
        1_000_000,
        usize::MAX,
    ] {
        for tools in [0, 700, 7000, 30_000] {
            let frame = FrameBudget::new(input, tools);
            for fixed in [0, 500, 5000, 60_000, 199_000, 900_000, usize::MAX] {
                let total = frame.total(fixed);
                assert!(total >= frame.tokens);
                let most = (input.saturating_sub(tools) as u128 * 9 / 10) as usize;
                assert!(total <= most.max(2048), "{total} of {input}");
                for newest in [0, 100, 9000, usize::MAX] {
                    let keep = frame.keep(fixed, newest);
                    let taken = fixed as u128 + newest as u128 + 2 * keep as u128;
                    assert!(keep == 0 || taken <= total as u128, "{keep} in {total}");
                }
            }
        }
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
