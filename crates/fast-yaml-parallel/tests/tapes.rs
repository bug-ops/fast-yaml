//! Differential tests: replaying `parse_parallel_tapes` must build what a sequential load builds.

use std::assert_matches;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use fast_yaml_core::events::{EventStream, ScalarStyle, Tag, TapeReader};
use fast_yaml_core::host_load::{ContainerKind, HostBuilder, Merge, Pair, load_documents};
use fast_yaml_core::{DocumentIndex, NormalizedInput, ParseError, ParseLimits, SourcePosition};
use fast_yaml_parallel::{
    Config, MIN_PARALLEL_ITEMS, ParallelPlan, WorkerCount, Workers, parse_parallel_tapes,
    plan_parallel_load,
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

impl HostBuilder for MockBuilder {
    type Node = Cell;
    type Error = ParseError;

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

    fn open(&mut self, kind: ContainerKind) -> Result<Cell, ParseError> {
        Ok(Rc::new(RefCell::new(match kind {
            ContainerKind::Sequence => Mock::Sequence(Vec::new()),
            ContainerKind::Mapping => Mock::Mapping(None, Vec::new()),
            ContainerKind::Set => Mock::Set(Vec::new()),
        })))
    }

    fn check_key(&mut self, _key: &Cell) -> Result<(), ParseError> {
        Ok(())
    }

    fn close_sequence(&mut self, sequence: &Cell, items: Vec<Cell>) -> Result<(), ParseError> {
        *sequence.borrow_mut() = Mock::Sequence(items);
        Ok(())
    }

    fn close_mapping(
        &mut self,
        mapping: &Cell,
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
        set: &Cell,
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

fn parallel(input: &str) -> Result<Vec<String>, String> {
    let config = Config::new()
        .with_sequential_threshold(0)
        .with_workers(Workers::Fixed(WorkerCount::new(4).unwrap()));
    let tapes = parse_parallel_tapes(input, &config).map_err(|error| match error {
        fast_yaml_parallel::Error::Parse { source, .. } => format!("{source:?}"),
        other => other.to_string(),
    })?;
    rendered(load_documents(
        &mut MockBuilder,
        &mut TapeReader::new(tapes),
    ))
}

fn assert_parity(input: &str) {
    assert_eq!(parallel(input), sequential(input), "{input:?}");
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
    let plan = |input, config: &Config| plan_parallel_load(input, config).unwrap();
    let sequential = Config::default().with_workers(Workers::Sequential);
    assert_matches!(plan("a: 1", &Config::default()), ParallelPlan::Direct);
    assert_matches!(plan(two, &sequential), ParallelPlan::Direct);
    assert_matches!(plan("", &sequential), ParallelPlan::Tapes(_));
    assert_matches!(
        plan(two, &Config::default().with_sequential_threshold(0)),
        ParallelPlan::Tapes(_)
    );
}
