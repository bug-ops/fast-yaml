//! Comment, blank line and style behavior of the formatter.

use fast_yaml_core::{
    BlankLines, CommentPolicy, EmitError, EmitResult, Emitter, EmitterConfig, FormatStyle,
    MaxScanAhead, Parser, QuoteStyle, UnsupportedCommentKind, find_comments,
};

fn format_with(input: &str, config: &EmitterConfig) -> EmitResult<String> {
    Emitter::format_with_config(input, config)
}

fn format(input: &str) -> String {
    format_with(input, &EmitterConfig::default()).unwrap()
}

fn comment_texts(source: &str) -> Vec<&str> {
    let mut texts: Vec<&str> = find_comments(source, MaxScanAhead::DEFAULT)
        .unwrap()
        .into_iter()
        .map(|range| source[range].trim_end())
        .collect();
    texts.sort_unstable();
    texts
}

/// Formatting keeps data and comments, and a second run changes nothing.
fn assert_preserved(source: &str) -> String {
    let once = format(source);
    assert_eq!(format(&once), once, "not idempotent for {source:?}");
    assert_eq!(
        comment_texts(&once),
        comment_texts(source),
        "{source:?} -> {once:?}"
    );
    assert_eq!(
        Parser::parse_all(&once).unwrap(),
        Parser::parse_all(source).unwrap(),
        "{source:?} -> {once:?}"
    );
    once
}

#[test]
fn already_formatted_comments_are_unchanged() {
    for source in [
        "# head\n\nname: demo # inline\nitems:\n  - a\n  # keep\n  - b\n",
        "key: # c\n  value\n",
        "- # c\n  a: 1\n",
        "k: &a # c\n  v\n",
        "k: !!str # c\n  v\n",
        "--- # c\nfoo\n",
        "a:\n  # c\n  v\n",
        "a: # c\n  - x\n",
        "a:\n  b: 1\n  # tail of a\nc: 2\n",
        "a:\n  - 1\n  # tail of list\n\n# about b\nb: 2\n",
        "- # c\n  v\n",
        "s: | # h\n  text\n# after\nk: v\n",
        "a: 1\n# end\n",
        "# only\n",
        "# a\n# b\n\n%YAML 1.2 # v\n---\na: 1\n",
        "a: 1\n\n# doc two\n---\n# body\nb: 2\n",
    ] {
        assert_eq!(assert_preserved(source), source, "{source:?}");
    }
}

#[test]
fn unusual_placements_keep_every_comment() {
    for source in [
        "a: [ # c\n  1, # d\n  2 ] # e\nb: 1\n",
        "a: {x: 1, # c\n  y: 2\n  # d\n  }\n",
        "a: [ # c\n ]\n",
        "a: # c\nb: 1\n",
        "a:\n# c\nb:\n",
        "? k # c\n: v\n",
        "key: # c\n  |\n    x\n",
        "- - # c\n    a\n  - b # d\n",
        "- &x # c\n  k: v\n- *x # d\n",
        "k: &a # c\n  - x\n",
        "? [a]\n# c\n: v\n",
        "a: \"x # y\" # c\nb: 'p # q' # d\n",
        "a: one\n  two # c\n",
        "a: 1 # c\r\n# d\r\nb: 2\r\n",
        "\u{e9}: \u{1F600} # \u{fc}\n",
        "%TAG !e! tag:x#\n--- # c\n!e!a b\n",
        "a: 1\n... # c\n--- \nb: 2\n# z\n",
        "-\n# c\n-\n",
        "a: !!null # c\n",
        "a:\n- x # c\n# d\n- y\n# e\n",
    ] {
        assert_preserved(source);
    }
}

#[test]
fn comments_that_cannot_be_placed_are_errors() {
    let long = "k".repeat(1100);
    for (source, expected) in [
        (
            "? - a # c\n  - b\n: v\n".to_owned(),
            UnsupportedCommentKind::ExplicitKey,
        ),
        (
            format!("? &a # c\n  {long}\n: v\n"),
            UnsupportedCommentKind::LongKey,
        ),
    ] {
        match format_with(&source, &EmitterConfig::default()) {
            Err(EmitError::UnsupportedComment { kind, .. }) => assert_eq!(kind, expected),
            Ok(out) => assert_eq!(comment_texts(&out), ["# c"], "{source:?} -> {out:?}"),
            Err(other) => panic!("{source:?}: {other}"),
        }
    }
}

#[test]
fn comments_are_reindented() {
    let config = EmitterConfig::default().with_indent(fast_yaml_core::Indent::new(4).unwrap());
    assert_eq!(
        format_with("a:\n  # c\n  b: 1\n", &config).unwrap(),
        "a:\n    # c\n    b: 1\n"
    );
}

#[test]
fn blank_line_policy_applies() {
    let source = "a:\n\n  b: 1\n\n\n  c: 2\n\n";
    let with = |blank_lines, comments| {
        let style = FormatStyle {
            blank_lines,
            ..FormatStyle::default()
        };
        let config = EmitterConfig::default()
            .with_style(style)
            .with_comments(comments);
        format_with(source, &config).unwrap()
    };
    for comments in [CommentPolicy::Keep, CommentPolicy::Strip] {
        assert_eq!(with(BlankLines::Single, comments), "a:\n  b: 1\n\n  c: 2\n");
        assert_eq!(with(BlankLines::Strip, comments), "a:\n  b: 1\n  c: 2\n");
        assert_eq!(
            with(BlankLines::Preserve, comments),
            "a:\n  b: 1\n\n\n  c: 2\n"
        );
    }
    let stripped = EmitterConfig::default().with_comments(CommentPolicy::Strip);
    assert_eq!(
        format_with("a: 1 # x\n\n# c\n\n\nb: 2\n", &stripped).unwrap(),
        "a: 1\n\nb: 2\n"
    );
}

#[test]
fn quote_style_applies_to_quoted_scalars_only() {
    let with = |quote, source| {
        let style = FormatStyle {
            quote,
            ..FormatStyle::default()
        };
        format_with(source, &EmitterConfig::default().with_style(style)).unwrap()
    };
    assert_eq!(
        with(
            QuoteStyle::Single,
            "a: \"x\"\nb: \"it's\"\nc: \"x\\ny\"\nd: plain\n"
        ),
        "a: 'x'\nb: 'it''s'\nc: \"x\\ny\"\nd: plain\n"
    );
    assert_eq!(
        with(QuoteStyle::Double, "a: 'x'\nb: 'it''s'\nc: plain\n"),
        "a: \"x\"\nb: \"it's\"\nc: plain\n"
    );
}

#[test]
fn format_ignore_keeps_the_next_entry_verbatim() {
    for source in [
        "# fy: format-ignore\nkey:    [1,  2]  # keep\nb: 1\n",
        "a:\n  # fy: format-ignore\n  m:\n      x:    1   # y\n  n: 2\n",
        "# fy: format-ignore\n- [a,   b]\n- c\n",
        "a: 1\n# fy: format-ignore\nb:\n  c:   2\n  # tail\nd: 3\n",
        "# fy: format-ignore\n[1,   2]\n",
    ] {
        assert_eq!(assert_preserved(source), source, "{source:?}");
    }
    assert_eq!(
        assert_preserved("a:\n    # fy: format-ignore\n    b:   |\n          text\nc:    1\n"),
        "a:\n  # fy: format-ignore\n  b:   |\n        text\nc: 1\n"
    );
}

#[test]
fn format_ignore_inside_a_flow_collection_is_an_error() {
    let source = "a: [1,\n  # fy: format-ignore\n  2]\n";
    assert!(matches!(
        format_with(source, &EmitterConfig::default()),
        Err(EmitError::UnsupportedComment { .. })
    ));
}

#[test]
fn format_ignore_that_would_change_the_data_is_an_error() {
    for source in [
        "# fy: format-ignore\n? a\n: 1\n",
        "# fy: format-ignore\n? a\nb: 2\n",
        "x:\n  # fy: format-ignore\n  ? a\n  : 1\n",
        "- x:\n    # fy: format-ignore\n    ? a\n    : 1\n",
        "a: 1\n---\n# fy: format-ignore\n? a\n: 1\n",
        // The comment would be written both above the entry and inside it.
        "# fy: format-ignore\n-\n  # c\n  - a\n",
    ] {
        assert!(
            matches!(
                format_with(source, &EmitterConfig::default()),
                Err(EmitError::UnsupportedComment {
                    kind: UnsupportedCommentKind::FormatIgnore,
                    ..
                })
            ),
            "{source:?}"
        );
    }
}

#[test]
fn format_ignore_keeps_block_scalars_and_key_properties() {
    for source in [
        "# fy: format-ignore\nk: |+\n  text\n\nz: 1\n",
        "x:\n  # fy: format-ignore\n  - |+\n    text\n\ny: 2\n",
        "# fy: format-ignore\n- |+\n  x\n\n- y\n- z\n",
        "# fy: format-ignore\n- >+\n  x\n\n- y\n",
        "# fy: format-ignore\na: >+\n  x\n\nb: y\nc: 1\n",
        "# fy: format-ignore\n&m k:    a\nz: *m\n",
        "# fy: format-ignore\n!t k:    a\n",
        "x:\n  # fy: format-ignore\n  &m !t k:    |\n    text\ny: 2\n",
    ] {
        assert_eq!(assert_preserved(source), source);
    }
}

#[test]
fn comments_after_implicit_nulls_in_flow_collections_are_kept() {
    for source in [
        "c: {b} #C1\n",
        "{a} #C1\n",
        "- {a} #C1\n",
        "{? b} #C1\n",
        "{b, a} #C1\n",
        "[? b] #C1\n",
        "{a, # C1\n  b} # C2\n",
    ] {
        assert_eq!(comment_texts(source).len(), source.matches('#').count());
        assert_preserved(source);
    }
}

/// Checks by marker text, independently of how the formatter and `find_comments` read sources.
#[test]
fn injected_comments_are_written_or_refused() {
    const DOCUMENTS: [&str; 10] = [
        "c: {b}\nd: 1",
        "- {a, b}\n- [c, ? d]",
        "{? a, b: , : c}",
        "a:\n- b\n-\n- c:\nd:",
        "? a\n? b",
        "a: &x\nb: !!str\nc: *x",
        "a: |\n  t\nb: >+\n  u\n\nc: 'd'",
        "k: [a, {b}, \"c\"]\n---\nm: {n: }",
        "- - a\n  -\n- b:\n    c: d",
        "plain\n  over lines",
    ];
    for document in DOCUMENTS {
        let lines: Vec<&str> = document.lines().collect();
        for at in 0..lines.len() {
            for comment in [" #C1", "\n#C1", "\n    #C1"] {
                let mut injected = lines.clone();
                let line = format!("{}{comment}", lines[at]);
                injected[at] = &line;
                let source = format!("{}\n", injected.join("\n"));
                // A `#` inside a block scalar is content, and some injections do not parse.
                if Parser::parse_all(&source).is_err() {
                    continue;
                }
                if let Ok(out) = format_with(&source, &EmitterConfig::default()) {
                    assert!(out.contains("#C1"), "{source:?} -> {out:?}");
                }
            }
        }
    }
}

#[test]
fn comment_that_would_end_up_inside_an_explicit_key_is_refused_at_once() {
    assert!(matches!(
        format_with("? [a, b] #C1\n: c\n", &EmitterConfig::default()),
        Err(EmitError::UnsupportedComment {
            kind: UnsupportedCommentKind::ExplicitKey,
            ..
        })
    ));
}

#[test]
fn comments_near_empty_nodes_with_properties_settle_in_one_call() {
    for source in [
        "- !!x # C1\n-\n- &n\n",
        "- - &n\n# C1\n- !t\n  # C2\n- a\n",
        "- !!x\n  # C1\n- - &n # C2\n      # C3\n-\n",
        "a: &n\n      # C1\nb: !!x # C2\n# C3\nc: &m !t\n  # C4\n",
    ] {
        assert_preserved(source);
    }
}

#[test]
fn format_ignore_before_a_root_block_scalar_that_cannot_be_copied_is_an_error() {
    for source in [
        "# fy: format-ignore\n--- |\n  a\n  ---\n  b\n",
        "# fy: format-ignore\n--- >\n  a\n    b\n      c\n  d\n",
        "# fy: format-ignore\n--- |2\n    a\n  ---\n",
    ] {
        assert!(
            matches!(
                format_with(source, &EmitterConfig::default()),
                Err(EmitError::UnsupportedComment {
                    kind: UnsupportedCommentKind::FormatIgnore,
                    ..
                })
            ),
            "{source:?}"
        );
    }
}

/// Every entry of the list keeps its own comment, including the entries that hold nothing.
#[test]
fn comments_stay_with_their_sequence_entry() {
    const ENTRIES: [&str; 9] = [
        "- #",
        "- v #",
        "- &a #",
        "- !t #",
        "- - #",
        "- k: #",
        "- |- #",
        "- #\n  name: a",
        "- [a] #",
    ];
    for first in ENTRIES {
        for second in ENTRIES {
            for third in ["- #", "- x #"] {
                let entries: Vec<String> = [first, second, third]
                    .iter()
                    .zip(1..)
                    .map(|(entry, n)| {
                        let entry = entry.replacen('#', &format!("# C{n}."), 1);
                        entry.replace("&a", &format!("&a{n}"))
                    })
                    .collect();
                let source = format!("{}\n", entries.join("\n"));
                let Ok(out) = format_with(&source, &EmitterConfig::default()) else {
                    continue;
                };
                // The text of each top-level entry.
                let chunks: Vec<&str> = out.split("\n-").collect();
                assert_eq!(chunks.len(), 3, "{source:?} -> {out:?}");
                for (chunk, n) in chunks.iter().zip(1..) {
                    assert!(chunk.contains(&format!("# C{n}.")), "{source:?} -> {out:?}");
                }
                assert_preserved(&source);
            }
        }
    }
}

/// Quadratic column lookup took minutes on such a line; linear work takes well under a second.
#[test]
fn long_flow_line_with_a_comment_is_formatted_in_linear_time() {
    let source = format!("# c\n[{}]\n", vec!["k: v"; 40_000].join(", "));
    let started = std::time::Instant::now();
    let out = format(&source);
    assert!(out.starts_with("# c\n"));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(60),
        "took {:?}",
        started.elapsed()
    );
}

/// Looking for a tail comment by finding the line end of every implicit null was quadratic.
#[test]
fn long_flow_line_of_implicit_nulls_with_a_comment_is_formatted_in_linear_time() {
    let keys: Vec<String> = (0..200_000).map(|i| format!("k{i}")).collect();
    let mapping = format!("{{{}}}", keys.join(", "));
    let timed = |source: String| {
        let started = std::time::Instant::now();
        let out = format(&source);
        (out, started.elapsed())
    };
    // Measured against the same work without a comment, so that a loaded machine does not fail it.
    let (_, plain) = timed(format!("a: {mapping}\n"));
    let limit = plain * 10 + std::time::Duration::from_secs(1);
    for source in [
        format!("# c\n{mapping}\n"),
        format!("a: {mapping}\n# c\n"),
        format!("a: {mapping} # c\n"),
    ] {
        let (out, took) = timed(source);
        assert!(out.contains("# c"));
        assert!(took < limit, "took {took:?}, without comments {plain:?}");
    }
}

/// A comment after a flow opener must not take the next node onto its line.
#[test]
fn comments_after_flow_openers_keep_the_data() {
    for source in [
        "a: [[ # c\n y]]\n",
        "- x\n- [[ # c\n y]]\n",
        "a: [{ # c\n k: y}]\n",
        "a: [x, [ # c\n y]]\n",
        "a: [ # c\n y]\n",
    ] {
        assert_preserved(source);
    }
}

#[test]
fn displaced_comments_settle_in_one_call() {
    for source in [
        "a: [x, # c1\n ] # c2\nb: 1\n",
        "- &n # c0\n  !!x # c1\n  -\n",
    ] {
        assert_preserved(source);
    }
}
