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
    assert_eq!(refused_tokens(2000, 1.8), 2500);
    assert_eq!(refused_tokens(2000, 0.5), 5000);
    assert_eq!(refused_tokens(usize::MAX, 0.5), usize::MAX);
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

struct Cost(usize, usize);

impl RoundCost for Cost {
    fn inline_tokens(&self) -> usize {
        self.0
    }

    fn folded_tokens(&self) -> usize {
        self.1
    }
}

#[test]
fn folding_preserves_the_newest_and_only_advances() {
    let rounds = [Cost(500, 20), Cost(500, 20), Cost(500, 20)];
    let first = Folding::default().fit(0, &rounds, 1500);
    assert_eq!(first.folded, 0);
    let next = first.fit(0, &rounds, 1400);
    assert_eq!((next.folded, next.terse), (1, 0));
    let larger = next.fit(0, &rounds, 2000);
    assert_eq!(larger.folded, next.folded);
    let tight = larger.fit(2000, &rounds, 100);
    assert_eq!((tight.folded, tight.terse), (2, 2));
    assert!(tight.further(3).is_none());
}

#[test]
fn forced_folding_always_terminates() {
    let empty = Folding::default();
    assert!(empty.further(0).is_none());
    assert!(empty.further(1).is_none());
    let labels = empty.further(10).unwrap();
    assert_eq!((labels.folded, labels.terse), (9, 0));
    let terse = labels.further(10).unwrap();
    assert_eq!((terse.folded, terse.terse), (9, 3));
    let many = empty.further(usize::MAX).unwrap();
    assert!(many.further(usize::MAX).unwrap().terse > 0);
}
