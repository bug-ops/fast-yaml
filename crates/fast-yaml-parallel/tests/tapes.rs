//! Differential tests: replaying `parse_parallel_tapes` must build what a sequential load builds.

use std::assert_matches;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use fast_yaml_core::events::{EventStream, ScalarStyle, Tag, TapeReader};
use fast_yaml_core::host_load::{HostBuilder, Merge, Pair, load_documents};
use fast_yaml_core::{DocumentIndex, NormalizedInput, ParseError, ParseLimits, SourcePosition};
use fast_yaml_parallel::{
    Config, DirectLoad, Inline, MIN_PARALLEL_ITEMS, ParallelLoad, WorkerCount, Workers,
    load_parallel, parse_parallel_tapes, shared_pool,
};

type Cell = Rc<RefCell<Mock>>;

enum Mock {
    Scalar(String),
    Sequence(Vec<Cell>),
    Mapping(Option<Cell>, Vec<(Cell, Cell)>),
    Set(Vec<Cell>),
}

#[derive(Default)]
struct MockBuilder;

fn open(container: Mock) -> (Cell, Cell) {
    let cell = Rc::new(RefCell::new(container));
    (Rc::clone(&cell), cell)
}

impl HostBuilder for MockBuilder {
    type Node = Cell;
    type Error = ParseError;
    type OpenSequence = Cell;
    type OpenMapping = Cell;
    type OpenSet = Cell;

    fn share(&mut self, node: &Cell) -> Cell {
        Rc::clone(node)
    }

    fn null(&mut self) -> Result<Cell, ParseError> {
        Ok(Rc::new(RefCell::new(Mock::Scalar("Null".to_owned()))))
    }

    fn scalar(
        &mut self,
        value: &str,
        style: ScalarStyle,
        tag: Option<&Tag<'_>>,
    ) -> Result<Cell, ParseError> {
        let resolved = fast_yaml_core::resolve_scalar(value, style, tag);
        Ok(Rc::new(RefCell::new(Mock::Scalar(format!("{resolved:?}")))))
    }

    fn open_sequence(&mut self) -> Result<(Cell, Cell), ParseError> {
        Ok(open(Mock::Sequence(Vec::new())))
    }

    fn open_mapping(&mut self) -> Result<(Cell, Cell), ParseError> {
        Ok(open(Mock::Mapping(None, Vec::new())))
    }

    fn open_set(&mut self) -> Result<(Cell, Cell), ParseError> {
        Ok(open(Mock::Set(Vec::new())))
    }

    fn check_key(&mut self, _key: &Cell) -> Result<(), ParseError> {
        Ok(())
    }

    fn close_sequence(&mut self, sequence: Cell, items: Vec<Cell>) -> Result<(), ParseError> {
        *sequence.borrow_mut() = Mock::Sequence(items);
        Ok(())
    }

    fn close_mapping(
        &mut self,
        mapping: Cell,
        merge: Option<Merge<Cell>>,
        pairs: Vec<Pair<Cell>>,
        _document: DocumentIndex,
    ) -> Result<(), ParseError> {
        let pairs = pairs.into_iter().map(|p| (p.key, p.value)).collect();
        *mapping.borrow_mut() = Mock::Mapping(merge.map(|m| m.value), pairs);
        Ok(())
    }

    fn close_set(
        &mut self,
        set: Cell,
        members: Vec<(Cell, SourcePosition)>,
        _document: DocumentIndex,
    ) -> Result<(), ParseError> {
        *set.borrow_mut() = Mock::Set(members.into_iter().map(|(m, _)| m).collect());
        Ok(())
    }
}

/// The graph as text, with every node numbered on first sight so identity and cycles compare.
fn render(node: &Cell, seen: &mut HashMap<*const RefCell<Mock>, usize>, out: &mut String) {
    if let Some(id) = seen.get(&Rc::as_ptr(node)) {
        write!(out, "*{id}").unwrap();
        return;
    }
    let id = seen.len();
    seen.insert(Rc::as_ptr(node), id);
    write!(out, "&{id} ").unwrap();
    match &*node.borrow() {
        Mock::Scalar(text) => out.push_str(text),
        Mock::Sequence(items) => {
            out.push('[');
            for item in items {
                render(item, seen, out);
                out.push(',');
            }
            out.push(']');
        }
        Mock::Mapping(merge, pairs) => {
            out.push('{');
            if let Some(merge) = merge {
                out.push_str("<<: ");
                render(merge, seen, out);
            }
            for (key, value) in pairs {
                render(key, seen, out);
                out.push_str(": ");
                render(value, seen, out);
                out.push(',');
            }
            out.push('}');
        }
        Mock::Set(members) => {
            out.push_str("!!set {");
            for member in members {
                render(member, seen, out);
                out.push(',');
            }
            out.push('}');
        }
    }
}

fn rendered(documents: Result<Vec<Cell>, ParseError>) -> Result<Vec<String>, String> {
    documents
        .map(|documents| {
            documents
                .iter()
                .map(|document| {
                    let mut out = String::new();
                    render(document, &mut HashMap::new(), &mut out);
                    out
                })
                .collect()
        })
        .map_err(|error| format!("{error:?}"))
}

fn sequential(input: &str) -> Result<Vec<String>, String> {
    let normalized = NormalizedInput::new(input).map_err(|error| format!("{error:?}"))?;
    let mut stream =
        EventStream::new(&normalized, ParseLimits::default()).linking_recursive_aliases();
    rendered(load_documents(&mut MockBuilder, &mut stream))
}

fn four_workers() -> Config {
    Config::new()
        .with_sequential_threshold(0)
        .with_workers(Workers::Fixed(WorkerCount::new(4).unwrap()))
}

fn refusal(error: fast_yaml_parallel::Error) -> String {
    match error {
        fast_yaml_parallel::Error::Parse { source, .. } => format!("{source:?}"),
        other => other.to_string(),
    }
}

fn parallel(input: &str) -> Result<Vec<String>, String> {
    let tapes = parse_parallel_tapes(input, &four_workers()).map_err(refusal)?;
    rendered(load_documents(
        &mut MockBuilder,
        &mut TapeReader::new(tapes),
    ))
}

fn overlapped(input: &str, config: &Config) -> Result<Vec<String>, String> {
    let loaded = load_parallel(input, config, DirectLoad::Refused, &Inline, |mut events| {
        load_documents(&mut MockBuilder, &mut events)
    })
    .map_err(refusal)?;
    rendered(match loaded {
        ParallelLoad::Loaded(documents) => documents,
        ParallelLoad::Failed(tapes) => {
            load_documents(&mut MockBuilder, &mut TapeReader::new(tapes))
        }
        ParallelLoad::Direct => panic!("direct loads are refused"),
    })
}

fn assert_parity(input: &str) {
    let expected = sequential(input);
    assert_eq!(parallel(input), expected, "{input:?}");
    for config in [
        four_workers(),
        four_workers().with_workers(Workers::Sequential),
    ] {
        assert_eq!(overlapped(input, &config), expected, "{input:?} {config:?}");
    }
}

const DOCUMENTS: &[&str] = &[
    "&a [*a]",
    "&a {k: *a}",
    "&a [1, {back: *a}]",
    "&a {k: [*a, &b {up: *a, self: *b}]}",
    "x: &x [*x]\ny: *x",
    "[&a {x: 1}, *a]",
    "&a {<<: *a}",
    "&a {<<: [*a]}",
    "&a {k: &s [*a], m: {<<: *s}}",
    "{a: &a {k: &s [*a]}, b: {<<: *s}}",
    "&s !!set {a: *s}",
    "a: !!set {x, y}",
    "m: {<<: {a: 1}, b: 2}",
    "a: 1\nb: [",
    "a\n...\n# comment only",
    "# nothing here",
    "*missing",
];

#[test]
fn every_document_loads_like_sequentially_at_any_position() {
    for document in DOCUMENTS {
        for filler in [["b", "c", "d"], ["1", "[2]", "{3: 4}"]] {
            let mut documents = filler.to_vec();
            for position in 0..=documents.len() {
                documents.insert(position, document);
                let stream = documents.iter().fold(String::new(), |mut out, d| {
                    writeln!(out, "---\n{d}").unwrap();
                    out
                });
                assert!(documents.len() >= MIN_PARALLEL_ITEMS);
                assert_parity(&stream);
                documents.remove(position);
            }
        }
    }
}

#[test]
fn streams_without_documents_load_like_sequentially() {
    for input in [
        "", " ", "\n", "# c\n", "\u{FEFF}", "...\n", "---\n", "&a [*a]",
    ] {
        assert_parity(input);
    }
}

#[test]
fn an_unclosed_quote_before_a_document_marker_reports_the_stream_error() {
    let input = "---\na\n---\n\"\n---\nb\n---\nc\n---\nd\n";
    let error = sequential(input).unwrap_err();
    assert!(error.contains("unexpected document indicator"), "{error}");
    assert_eq!(parallel(input), Err(error));
}

#[test]
fn the_earliest_document_error_wins() {
    let result = parallel("---\n&a {<<: *a}\n---\nb\n---\nc\n---\nd\n---\n[\n");
    assert!(result.unwrap_err().contains("RecursiveAlias"));
}

fn yaml_files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() && !path.is_symlink() {
            yaml_files(&path, found);
        } else if path
            .extension()
            .is_some_and(|ext| ext == "yaml" || ext == "yml")
        {
            found.push(path);
        }
    }
}

/// Joins the files under `root` into multi-document streams and compares both loads of each.
fn assert_parity_over(root: &Path) {
    let mut files = Vec::new();
    yaml_files(root, &mut files);
    files.sort();
    let cases: Vec<String> = files
        .iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .collect();
    assert!(
        cases.len() >= MIN_PARALLEL_ITEMS,
        "no corpus in {}",
        root.display()
    );
    for group in cases.chunks(MIN_PARALLEL_ITEMS) {
        let stream = group.iter().fold(String::new(), |mut out, case| {
            write!(out, "---\n{case}\n").unwrap();
            out
        });
        assert_parity(&stream);
    }
}

#[test]
fn repository_fixture_streams_load_like_sequentially() {
    assert_parity_over(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures"));
}

#[test]
#[ignore = "needs a yaml-test-suite checkout named by YAML_TEST_SUITE_PATH"]
fn yaml_test_suite_streams_load_like_sequentially() {
    let root = std::env::var_os("YAML_TEST_SUITE_PATH").expect("YAML_TEST_SUITE_PATH is not set");
    assert_parity_over(Path::new(&root));
}

#[test]
fn a_parallel_load_is_direct_only_when_nothing_runs_in_parallel() {
    let two = "---\na: 1\n---\nb: 2\n";
    let load = |input, config: &Config| {
        load_parallel(input, config, DirectLoad::Allowed, &Inline, |_| ()).unwrap()
    };
    let sequential = Config::default().with_workers(Workers::Sequential);
    assert_matches!(load("a: 1", &Config::default()), ParallelLoad::Direct);
    assert_matches!(load(two, &sequential), ParallelLoad::Direct);
    assert_matches!(load("", &sequential), ParallelLoad::Loaded(()));
    assert_matches!(
        load(two, &Config::default().with_sequential_threshold(0)),
        ParallelLoad::Loaded(())
    );
}

/// Many batches of documents, more than one window holds, keep their order and their anchors.
#[test]
fn a_stream_longer_than_the_window_loads_like_sequentially() {
    let stream = (0..20_000).fold(String::new(), |mut out, i| {
        writeln!(out, "---\nid: &a {i}\nagain: *a\nlist: &l [*l]").unwrap();
        out
    });
    assert_parity(&stream);
    assert_parity(&format!("{stream}---\n[\n"));
    assert_parity(&format!("{stream}---\n{{[1]: 2}}\n"));
}

/// Small documents share a tape: an error inside one must surface as in a sequential load, after
/// any error of an earlier document of the same tape.
#[test]
fn an_error_inside_a_batch_of_small_documents_loads_like_sequentially() {
    let good = |count: usize| {
        (0..count).fold(String::new(), |mut out, i| {
            writeln!(out, "---\nk{i}: &a [{i}, *a]").unwrap();
            out
        })
    };
    for before in [1, 2, 200, 900] {
        for bad in ["[", "*missing", "{<<: 1}"] {
            let stream = format!("{}---\n{bad}\n{}", good(before), good(5));
            assert!(sequential(&stream).is_err(), "{bad}");
            assert_parity(&stream);
        }
        assert_parity(&format!("{}---\n{{<<: 1}}\n---\n[\n", good(before)));
    }
}

#[test]
fn a_panic_of_the_replay_passes_through_and_leaves_the_pool_usable() {
    let stream = "---\nk: [1, 2, 3]\n".repeat(20_000);
    for config in [
        four_workers(),
        four_workers().with_workers(Workers::Sequential),
    ] {
        let load = || {
            load_parallel(
                &stream,
                &config,
                DirectLoad::Refused,
                &Inline,
                |mut events| {
                    events.next();
                    panic!("replay failure");
                },
            )
            .map(|_: ParallelLoad<()>| ())
        };
        let payload = catch_unwind(AssertUnwindSafe(load)).unwrap_err();
        assert_eq!(
            payload.downcast_ref(),
            Some(&"replay failure"),
            "{config:?}"
        );
        assert_eq!(overlapped(&stream, &config), sequential(&stream));
    }
}

#[test]
fn an_empty_input_is_replayed_even_when_a_direct_load_is_allowed() {
    for config in [Config::default(), four_workers()] {
        let loaded = load_parallel("", &config, DirectLoad::Allowed, &Inline, |events| {
            events.count()
        });
        assert_matches!(loaded, Ok(ParallelLoad::Loaded(0)), "{config:?}");
    }
}

/// A stream with a document above the byte window of the pipeline, which is recorded and replayed
/// slice by slice, between small ones.
fn around_a_large_document(tail: &str) -> String {
    let large = "- [a, 1]\n".repeat(48 * 1024);
    format!("---\nfirst\n---\n{large}{tail}---\nb\n---\nc\n---\nd\n")
}

#[test]
fn a_large_document_between_small_ones_loads_like_sequentially() {
    assert_parity(&around_a_large_document(""));
}

#[test]
fn a_failure_in_a_later_slice_loads_like_sequentially() {
    for tail in ["- [\n", "- *missing\n", "- {<<: 1}\n"] {
        let stream = around_a_large_document(tail);
        assert!(sequential(&stream).is_err(), "{tail}");
        assert_parity(&stream);
    }
}

/// A slice task never blocks, so a replay may stop inside a large document and may wait for the
/// one thread that records it.
#[test]
fn a_replay_inside_a_large_document_neither_blocks_nor_is_blocked() {
    let stream = around_a_large_document("");
    let one = WorkerCount::new(1).unwrap();
    let config = Config::new()
        .with_sequential_threshold(0)
        .with_workers(Workers::Fixed(one));
    let pool = shared_pool(one).unwrap();
    let loaded = load_parallel(&stream, &config, DirectLoad::Refused, &Inline, |events| {
        events
            .inspect(|_| pool.install(|| ()))
            .take(64)
            .flatten()
            .count()
    });
    assert_matches!(loaded, Ok(ParallelLoad::Loaded(64)));
}
