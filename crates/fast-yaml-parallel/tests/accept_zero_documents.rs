//! Acceptance tests: parallel loading finds no document where there is no content (#844).

use fast_yaml_core::Value;
use fast_yaml_parallel::{Config, parse_parallel, parse_parallel_tapes};

#[test]
fn a_stream_without_content_has_no_document_and_no_tape() {
    for input in ["", "  \n", "# c\n", "...\n", "# c\n...\n", "\u{FEFF}"] {
        assert_eq!(parse_parallel(input).unwrap(), [], "{input:?}");
        let tapes = parse_parallel_tapes(input, &Config::default()).unwrap();
        assert!(tapes.is_empty(), "{input:?}: {} tapes", tapes.len());
    }
}

#[test]
fn a_document_marker_alone_is_one_null_document() {
    assert_eq!(parse_parallel("---\n").unwrap(), [Value::Null]);
}
