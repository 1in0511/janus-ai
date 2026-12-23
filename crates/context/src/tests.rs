//! The same examples run under Cargo and the Rattle test harness.

use super::*;

#[test]
fn input_reserves_output_before_applying_the_provider_limit() {
    assert_eq!(input_limit(200_000, None, None, Some(32_000)), 168_000);
    assert_eq!(
        input_limit(200_000, None, Some(6000), Some(32_000)),
        194_000
    );
    assert_eq!(input_limit(4096, Some(1500), None, None), 1500);
    assert_eq!(input_limit(4096, None, None, None), 3072);
    assert_eq!(input_limit(4096, None, Some(5000), None), 0);
}

#[test]
fn a_packet_must_fit_both_limits_including_its_reserve() {
    assert!(fits(33_554_432, 3000, 72, 3072));
    assert!(!fits(33_554_433, 0, 0, 3072));
    assert!(!fits(1, 3001, 72, 3072));
    assert!(!fits(1, usize::MAX, 1, usize::MAX));
    assert!(!fits(1, 0, 1, 0));
    assert!(fits(1, 0, 0, 0));
}

#[test]
fn calibration_ignores_short_samples_and_refusals_remove_discounts() {
    assert_eq!(calibration_sample(1999, 100), None);
    assert_eq!(calibration_sample(2000, 0), None);
    assert_eq!(calibration_sample(2000, 20_000), Some(0.5));
    assert_eq!(calibration_sample(2000, 1900), Some(1.0));
    assert_eq!(calibration_sample(2000, 100), Some(1.8));
    assert_eq!(refused_tokens(2000, 1.8, 2000), 2500);
    assert_eq!(refused_tokens(2000, 0.5, 4000), 5000);
    assert_eq!(refused_tokens(usize::MAX, 0.5, usize::MAX), usize::MAX);
    // Refused with three quarters of the window used, it took all of it and more.
    assert_eq!(refused_tokens(3000, 1.0, 4000), 4500);
}

#[test]
fn frames_and_results_leave_room_on_small_and_large_windows() {
    let small = FrameBudget::new(4096, 2048);
    assert!(FrameBudget::tools_fit(4096, 2048));
    assert!(!FrameBudget::tools_fit(4096, 2049));
    assert_eq!(small.tokens, 2048);
    assert_eq!(small.recent_bytes, 1024);
    assert_eq!(small.round(3000).share(1), 4096);
    assert_eq!(small.round(3000).share(15), 1024);
    let normal = FrameBudget::new(32_000, 2000);
    assert_eq!(normal.tokens, 27_000);
    assert_eq!(normal.round(24_000).share(2), 4500);
    let large = FrameBudget::new(usize::MAX, 0);
    assert_eq!(large.tokens, 200_000);
    assert_eq!(large.round(10).share(1), INLINE_BYTES);
    assert_eq!(attachment_budget(1027), 770);
}

#[test]
fn streamed_and_whole_text_have_the_same_cost() {
    let text = "a中é😀b";
    let size = TextSize::default().append("a").append("中é").append("😀b");
    assert_eq!(size.tokens(), text_tokens(text));
    assert_eq!(size.tokens(), 6);
    assert_eq!(size.weight(), 23);
    assert_eq!(weight(text), 23);
    assert_eq!(attachment_tokens(text), 6);
    assert_eq!(head(text, 8), "a中");
    assert_eq!(tail(text, 8), "b");
    assert_eq!(tail(text, 9), "😀b");
}

#[test]
fn recall_offsets_address_the_original_bytes() {
    let text = "a中😀z";
    let first = page(text, 0, 8);
    assert_eq!(first.content, "a中");
    assert_eq!(first.next, Some(4));
    let middle = page(text, 6, 8);
    assert_eq!(middle.offset, 4);
    assert_eq!(middle.content, "😀");
    assert_eq!(middle.next, Some(8));
    let last = page(text, 8, 8);
    assert_eq!(last.content, "z");
    assert_eq!(last.next, None);
    let empty = page(text, usize::MAX, 8);
    assert_eq!(empty.offset, text.len());
    assert!(empty.content.is_empty());
    assert_eq!(empty.next, None);
}

#[test]
fn raw_byte_cuts_leave_partial_characters_out_of_both_ends() {
    let text = "abc中😀DEF";
    assert_eq!(byte_ends(text, 4, 4), Some(("abc", "DEF")));
    assert_eq!(byte_ends(text, 6, 3), Some(("abc中", "DEF")));
    assert!(byte_ends(text, 6, 7).is_none());
    assert!(byte_ends(text, usize::MAX, 1).is_none());
    assert_eq!(byte_floor(text, 8), 6);
    assert_eq!(byte_floor(text, usize::MAX), text.len());
}

#[test]
fn short_files_leave_the_rest_of_the_pool_to_long_files() {
    let shares = fair_shares([500, 0, 4, 300].into_iter(), 100);
    assert_eq!(shares[0].allowed, 48);
    assert_eq!(shares[1].allowed, 0);
    assert_eq!(shares[2].allowed, 4);
    assert_eq!(shares[3].allowed, 48);
    let (start, end) = attachment_ends("abc\n01234567890123456789\nxyz", 6);
    assert_eq!(start, "abc\n");
    assert_eq!(end, "xyz");
}

#[test]
fn a_history_cut_prefers_the_first_exchange_then_the_longest_suffix() {
    let starts = [1, 3, 5, 7, 9];
    let gap = history_gap(1, &starts, |gap| gap.end - gap.start >= 4).unwrap();
    assert_eq!((gap.start, gap.end), (3, 7));
    let gap = history_gap(1, &starts, |gap| gap.end - gap.start >= 8).unwrap();
    assert_eq!((gap.start, gap.end), (1, 9));
    assert!(history_gap(1, &starts, |_| false).is_none());
    assert!(history_gap(1, &[], |_| true).is_none());
}

#[test]
fn a_chat_over_its_window_goes_on_from_the_same_place_for_a_while() {
    let sizes = [100; 60];
    let starts: Vec<usize> = (1..=60)
        .map(|n| settled_start(100, &sizes[..n], 1000))
        .collect();
    // Nine fit beside the first. One more, and four go at once.
    assert!(starts[..9].iter().all(|&start| start == 0));
    assert_eq!(starts[9..14], [4, 4, 4, 4, 8]);
    let moves = starts.windows(2).filter(|pair| pair[0] != pair[1]).count();
    assert!(moves <= 60 / 3, "{moves}");
    assert!(starts.windows(2).all(|pair| pair[0] <= pair[1]));
    // The newest stays, whatever it takes.
    assert_eq!(settled_start(100, &[5, usize::MAX], 1000), 1);
    assert_eq!(settled_start(usize::MAX, &[usize::MAX, usize::MAX], 0), 1);
    assert_eq!(settled_start(0, &[], 0), 0);
}

struct Cost(usize, usize);

impl ItemCost for Cost {
    fn inline_tokens(&self) -> usize {
        self.0
    }

    fn folded_tokens(&self) -> usize {
        self.1
    }

    fn appended_tokens(&self) -> usize {
        self.1
    }
}

const PRICE: CachePrice = CachePrice {
    read: 100,
    write: 1100,
};

/// Everything belongs to the current request.
fn room(budget: usize, keep: usize) -> Room {
    Room {
        fixed: 0,
        budget,
        keep,
        carry: keep,
        own: 0,
        spare: usize::MAX,
        relaid: 0,
    }
}

#[test]
fn a_fold_waits_until_the_stale_rounds_have_cost_as_much() {
    // Each round is 100 tokens and folds to nothing; the newest beside one other stays.
    let rounds: Vec<Cost> = (0..40).map(|_| Cost(100, 0)).collect();
    let mut cut = Cut::default();
    let mut folds = Vec::new();
    for n in 1..=rounds.len() {
        let next = cut.plan(&rounds[..n], room(100_000, 100), PRICE);
        if next.at != cut.at {
            folds.push((n, next.at));
        }
        cut = next;
    }
    // Sending one round again costs 1000 a token more than reading it. The stale rounds
    // cost 100 a token each time: 1 + 2 + 3 + 4 of them make up for it.
    assert_eq!(folds[0], (6, 4));
    assert_eq!(folds[1], (10, 8));
    assert_eq!(folds.len(), 9);
}

#[test]
fn laying_the_folded_part_out_anew_is_part_of_the_price() {
    let rounds: Vec<Cost> = (0..40).map(|_| Cost(100, 10)).collect();
    let first = |spare: usize| {
        let mut cut = Cut::default();
        let mut limits = room(100_000, 90);
        (limits.spare, limits.relaid) = (spare, 1000);
        (1..=rounds.len()).find(|&n| {
            cut = cut.plan(&rounds[..n], limits, PRICE);
            cut.at > 0
        })
    };
    // While the lines fit it only grows; then its thousand tokens are sent again too.
    assert_eq!(first(1000), Some(8));
    assert_eq!(first(0), Some(19));
}

#[test]
fn a_fold_is_made_at_once_when_it_is_free_or_has_to_be() {
    let rounds: Vec<Cost> = (0..10).map(|_| Cost(100, 10)).collect();
    // The frame would be too long: it folds, and further than usual if it has to.
    let over = Cut::default().plan(&rounds, room(999, 270), PRICE);
    assert_eq!(over, Cut::new(6));
    let tight = Cut::default().plan(&rounds, room(250, 270), PRICE);
    assert_eq!(tight, Cut::new(9));
    // The newest stays even alone.
    let none = Cut::default().plan(&rounds, room(0, 0), PRICE);
    assert_eq!(none, Cut::new(9));
    // Where cached input costs nothing, nothing is gained before the frame is full.
    let free = CachePrice {
        read: 0,
        write: 1000,
    };
    let mut cut = Cut::default();
    for _ in 0..1000 {
        cut = cut.plan(&rounds, room(1000, 0), free);
    }
    assert_eq!(cut.at, 0);
}

#[test]
fn rounds_of_an_earlier_request_stay_only_within_their_own_room() {
    let rounds: Vec<Cost> = (0..10).map(|_| Cost(100, 0)).collect();
    // Too long as it is, so that it folds at once.
    let mut room = room(900, 500);
    room.own = 7;
    room.carry = 300;
    // Two rounds of this request before the newest, so one earlier one still fits.
    let cut = Cut::default().plan(&rounds, room, PRICE);
    assert_eq!(cut.at, 6);
    // A request that has more of its own than that keeps none of the earlier ones.
    room.own = 5;
    let cut = Cut::default().plan(&rounds, room, PRICE);
    assert_eq!(cut.at, 5);
    room.carry = 0;
    let cut = Cut::default().plan(&rounds, room, PRICE);
    assert_eq!(cut.at, 5);
}

#[test]
fn rounds_set_aside_go_once_newer_ones_need_their_room() {
    let rounds: Vec<Cost> = (0..40).map(|_| Cost(100, 10)).collect();
    let start = Cut::with_aside(0, 2000);
    // They stay beside two rounds of 90. After that they cost their cached price each
    // time, 200 a request, until sending the later rounds again is paid for: 300 with
    // three of them, 400 with four.
    let mut cut = start;
    let gone = (1..=rounds.len()).find(|&n| {
        cut = cut.plan(&rounds[..n], room(100_000, 2180), PRICE);
        cut.aside == 0
    });
    assert_eq!(gone, Some(5));
    // Nothing else had to go for that.
    assert_eq!(cut, Cut::new(0));
    // When the frame is too long they are the first to go, and enough if that does it.
    let long = start.plan(&rounds[..5], room(2499, 3000), PRICE);
    assert_eq!(long, Cut::new(0));
    let longer = start.plan(&rounds[..5], room(400, 3000), PRICE);
    assert_eq!(longer, Cut::new(2));
    // So they are after a refusal.
    assert_eq!(start.further(5), Some(Cut::new(0)));
    assert_eq!(start.further(0), Some(Cut::new(0)));
}

#[test]
fn the_nearest_the_smallest_and_the_likeliest_rounds_are_picked() {
    let round = |tokens: usize, age: usize| Candidate {
        tokens,
        age,
        handicap: 0,
        earlier: false,
    };
    // All that fits, oldest first.
    let same = [round(1000, 9000), round(1000, 6000), round(1000, 0)];
    assert_eq!(pick(&same, 3000, 0), [0, 1, 2]);
    // The nearest first.
    assert_eq!(pick(&same, 2999, 0), [1, 2]);
    assert_eq!(pick(&same, 999, 0), [0usize; 0]);
    // One a quarter of the size may be somewhat more than twice as old, and what does not
    // fit leaves its room to the next.
    assert_eq!(pick(&[round(1000, 2700), round(4000, 1000)], 4000, 0), [0]);
    assert_eq!(pick(&[round(1000, 3100), round(4000, 1000)], 4000, 0), [1]);
    assert_eq!(pick(&[round(1000, 3100), round(4000, 1000)], 3999, 0), [0]);
    // Of the latest rounds, and among very small ones, the age or the size says little.
    assert_eq!(pick(&[round(900, 60), round(1000, 0)], 1000, 0), [1]);
    assert_eq!(pick(&[round(700, 60), round(1000, 0)], 1000, 0), [0]);
    assert_eq!(pick(&[round(1, 5), round(64, 0)], 64, 0), [1]);
    // A kind that is seldom needed again counts as larger than it is.
    let mut kinds = same;
    kinds[2].handicap = 700;
    assert_eq!(pick(&kinds, 1000, 0), [1]);
    // Those of earlier requests have a room of their own within it.
    let mut earlier = same;
    (earlier[0].earlier, earlier[1].earlier) = (true, true);
    assert_eq!(pick(&earlier, 3000, 1000), [1, 2]);
    assert_eq!(pick(&earlier, 3000, 5000), [0, 1, 2]);
    assert_eq!(pick(&earlier, 3000, 0), [2]);
    // Sizes and ages at the ends of the machine range.
    let huge = [
        round(usize::MAX, usize::MAX),
        Candidate {
            handicap: i64::MIN,
            ..round(usize::MAX, 0)
        },
        Candidate {
            handicap: i64::MAX,
            ..round(1, usize::MAX)
        },
    ];
    assert_eq!(pick(&huge, usize::MAX, usize::MAX), [1]);
}

#[test]
fn folding_further_goes_half_way_each_time_and_ends_at_the_newest() {
    assert!(Cut::default().further(0).is_none());
    assert!(Cut::default().further(1).is_none());
    let half = Cut::default().further(10).unwrap();
    assert_eq!(half.at, 5);
    assert_eq!(half.further(10).unwrap().at, 7);
    assert!(Cut::new(9).further(10).is_none());
    assert!(Cut::new(usize::MAX).further(10).is_none());
    assert_eq!(
        Cut::default().further(usize::MAX).unwrap().at,
        usize::MAX / 2
    );
}

#[test]
fn the_oldest_lines_go_several_at_once() {
    assert_eq!(left_out(&[], 0), 0);
    assert_eq!(left_out(&[10, 10, 10], 30), 0);
    // One token too many leaves half of the room free, for the lines to come.
    assert_eq!(left_out(&[10, 10, 10], 29), 2);
    assert_eq!(left_out(&[10, 10, 10], 0), 3);
    assert_eq!(left_out(&[usize::MAX, usize::MAX, 1], 2), 2);
}

#[test]
fn a_long_request_leaves_room_for_the_work_on_it() {
    let frame = FrameBudget::new(400_000, 0);
    assert_eq!(frame.tokens, 200_000);
    assert_eq!(frame.total(0), 200_000);
    assert_eq!(frame.total(90_000), 200_000);
    assert_eq!(frame.total(150_000), 250_000);
    // What the model takes stays the limit.
    assert_eq!(frame.total(390_000), 360_000);
    // Earlier rounds take at most half of what is free, and no more than they need.
    assert_eq!(frame.keep(0, 0), 24_000);
    assert_eq!(frame.keep(300_000, 40_000), 10_000);
    assert_eq!(frame.keep(400_000, 0), 0);
    assert_eq!(FrameBudget::new(20_000, 2_000).keep(4_000, 4_000), 4_100);
    // Picked one by one, less of them does.
    assert_eq!(frame.pick(0, 0), 16_000);
    assert_eq!(frame.pick(300_000, 40_000), 10_000);
}
