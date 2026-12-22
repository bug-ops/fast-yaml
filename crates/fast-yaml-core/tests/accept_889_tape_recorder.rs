//! Acceptance tests: recording a chunk slice by slice replays as the stream itself (#889).

use std::num::NonZeroUsize;

use fast_yaml_core::events::{Event, EventItem, EventStream, EventTape, TapeReader, TapeRecorder};
use fast_yaml_core::{LineCount, NormalizedInput, ParseError, ParseLimits, StreamBudget};

const SLICE_SIZES: [usize; 6] = [1, 7, 64, 200, 1024, usize::MAX];

/// Every event kind, with anchors, tags, merges, aliases and recursive aliases to cross a border.
const LINKED: &str = "\
---
base: &base {x: 1, y: !!str two}
list: &list
  - *base
  - *list
  - &self {me: *self, <<: *base}
  - !local 'quoted'
  - |
    block
---
[&a long-enough-scalar-to-fill-a-slice, *a]
--- !!set
? a
? b
";

fn render(item: Result<EventItem<'_>, ParseError>) -> String {
    format!(
        "{:?}",
        item.map(|item| (item.event, item.at, item.end, item.role))
    )
}

fn streamed(text: &str) -> Vec<String> {
    let input = NormalizedInput::new(text).unwrap();
    EventStream::new(&input, ParseLimits::default())
        .linking_recursive_aliases()
        .filter(|item| {
            !matches!(item, Ok(item) if matches!(item.event, Event::StreamStart | Event::StreamEnd))
        })
        .map(render)
        .collect()
}

fn slices(text: &str, bytes: usize, lines: LineCount) -> Vec<EventTape> {
    let input = NormalizedInput::new(text).unwrap();
    let budget = StreamBudget::new(ParseLimits::default());
    let mut recorder = TapeRecorder::new(&input, &budget, lines);
    let bytes = NonZeroUsize::new(bytes).unwrap();
    let tapes: Vec<_> = std::iter::from_fn(|| recorder.next_slice(bytes)).collect();
    assert!(recorder.next_slice(bytes).is_none(), "a finished recorder");
    assert!(tapes.iter().all(|tape| !tape.is_empty()), "an empty slice");
    tapes
}

#[track_caller]
fn assert_replays_like_stream(text: &str) {
    let expected = streamed(text);
    for bytes in SLICE_SIZES {
        let replayed: Vec<_> = TapeReader::new(slices(text, bytes, LineCount::ZERO))
            .map(render)
            .collect();
        assert_eq!(replayed, expected, "slices of {bytes} bytes of {text:?}");
    }
}

#[test]
fn test_next_slice_replays_anchors_and_aliases_across_borders() {
    assert_replays_like_stream(LINKED);
}

/// The failing document is the first, a middle or the last one.
#[test]
fn test_next_slice_keeps_the_document_index_of_an_error() {
    for text in [
        "[a, b\n",
        "a: 1\n---\nb: *nowhere\n---\nc: 3\n",
        "a: 1\n---\nb: 2\n---\nc: [d, e\n",
        "a: 1\n---\nb: 2\n---\n- x\n- y\n- *nowhere\n",
    ] {
        assert!(
            streamed(text).last().unwrap().starts_with("Err"),
            "{text:?}"
        );
        assert_replays_like_stream(text);
    }
}

#[test]
fn test_next_slice_of_one_byte_holds_one_event() {
    let tapes = slices(LINKED, 1, LineCount::ZERO);
    assert_eq!(tapes.len(), streamed(LINKED).len());
}

#[test]
fn test_next_slice_shifts_positions_like_record() {
    let lines = LineCount::new(7);
    let input = NormalizedInput::new(LINKED).unwrap();
    let budget = StreamBudget::new(ParseLimits::default());
    let whole: Vec<_> = TapeReader::new(vec![EventTape::record(&input, &budget, lines)])
        .map(render)
        .collect();
    let sliced: Vec<_> = TapeReader::new(slices(LINKED, 64, lines))
        .map(render)
        .collect();
    assert_eq!(sliced, whole);
}

#[test]
fn test_next_slice_of_input_without_events_is_none() {
    assert!(slices("# only a comment\n", 64, LineCount::ZERO).is_empty());
}
