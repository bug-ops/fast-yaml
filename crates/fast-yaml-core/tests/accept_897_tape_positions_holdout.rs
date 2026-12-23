//! Holdout test: sliced recording saturates positions as whole recording does (#897).
#![cfg(target_pointer_width = "64")]

use std::num::NonZeroUsize;

use fast_yaml_core::events::{TapeReader, TapeRecorder};
use fast_yaml_core::{LineCount, NormalizedInput, ParseLimits, StreamBudget};

#[test]
fn test_next_slice_saturates_lines_that_cross_u32_max() {
    let limit = u32::MAX as usize;
    let input = NormalizedInput::new("- a\n- b\n- c\n- d\n").unwrap();
    let budget = StreamBudget::new(ParseLimits::default());
    let mut recorder = TapeRecorder::new(&input, &budget, LineCount::new(limit - 2));
    let bytes = NonZeroUsize::MIN;
    let tapes: Vec<_> = std::iter::from_fn(|| recorder.next_slice(bytes)).collect();
    let lines: Vec<usize> = TapeReader::new(tapes)
        .map(|item| item.unwrap().at.line().get())
        .collect();
    assert_eq!(lines.first(), Some(&(limit - 1)), "{lines:?}");
    assert!(lines.contains(&limit), "{lines:?}");
    assert!(lines.iter().all(|line| *line <= limit), "{lines:?}");
}
