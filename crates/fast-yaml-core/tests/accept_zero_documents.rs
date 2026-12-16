//! Acceptance tests: documents are exactly the document events of a stream (#844).

use fast_yaml_core::{Parser, Value};

const BLANK: [&str; 8] = [
    "",
    "  \n",
    "\n\t\n",
    "# c\n",
    "...\n",
    "# c\n...\n",
    "...\n...\n",
    "\u{FEFF}",
];

#[test]
fn a_stream_without_content_has_no_document() {
    for input in BLANK {
        assert_eq!(Parser::parse_all(input).unwrap(), [], "{input:?}");
        assert_eq!(Parser::parse_str(input).unwrap(), None, "{input:?}");
    }
}

#[test]
fn a_document_marker_alone_is_one_null_document() {
    for input in ["---", "---\n", "# c\n---\n...\n"] {
        assert_eq!(
            Parser::parse_all(input).unwrap(),
            [Value::Null],
            "{input:?}"
        );
        assert_eq!(
            Parser::parse_str(input).unwrap(),
            Some(Value::Null),
            "{input:?}"
        );
    }
}
