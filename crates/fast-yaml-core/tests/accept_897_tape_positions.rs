//! Acceptance tests: what a packed tape record must keep (#897).

use std::fmt::Write as _;

use fast_yaml_core::events::{Event, EventItem, EventStream, EventTape, TapeReader};
use fast_yaml_core::{LineCount, NormalizedInput, ParseLimits, StreamBudget};

fn replayed(text: &str, lines: LineCount) -> Vec<EventItem<'static>> {
    let input = NormalizedInput::new(text).unwrap();
    let budget = StreamBudget::new(ParseLimits::default());
    TapeReader::new(vec![EventTape::record(&input, &budget, lines)])
        .collect::<Result<_, _>>()
        .unwrap()
}

#[cfg(target_pointer_width = "64")]
#[test]
fn test_record_saturates_lines_above_u32_max() {
    let limit = u32::MAX as usize;
    for item in replayed("a: 1\nb: [2]\n", LineCount::new(limit + 7)) {
        assert_eq!(item.at.line().get(), limit, "{item:?}");
        assert_eq!(item.end.line().get(), limit, "{item:?}");
    }
}

/// Guard: passes before the change. A length kept in fewer bits must not cut a scalar.
#[test]
fn test_record_keeps_long_scalars_and_what_follows_them() {
    let mut text = String::new();
    for len in [1 << 14, (1 << 16) + 1, 3, 1 << 17, 5] {
        writeln!(text, "- \"{}\"", "y".repeat(len)).unwrap();
    }
    let input = NormalizedInput::new(&text).unwrap();
    let streamed: Vec<_> = EventStream::new(&input, ParseLimits::default())
        .map(Result::unwrap)
        .filter(|item| !matches!(item.event, Event::StreamStart | Event::StreamEnd))
        .map(|item| (format!("{:?}", item.event), item.at, item.end))
        .collect();
    let replayed: Vec<_> = replayed(&text, LineCount::ZERO)
        .into_iter()
        .map(|item| (format!("{:?}", item.event), item.at, item.end))
        .collect();
    assert_eq!(replayed, streamed);
}
