//! Holdout tests of `HostBuilder::release_merge_source` (#970).

#![expect(
    clippy::literal_string_with_formatting_args,
    reason = "rendered YAML mappings look like format arguments"
)]

use fast_yaml_core::events::{EventStream, ScalarStyle, Tag};
use fast_yaml_core::host_load::{HostBuilder, Merge, Pair, load_documents};
use fast_yaml_core::{DocumentIndex, NormalizedInput, ParseError, ParseLimits, SourcePosition};

enum Node {
    Scalar(String),
    Sequence(Vec<usize>),
    Mapping(Option<usize>, Vec<(usize, usize)>),
    Set(Vec<usize>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Closed(usize),
    Released(usize),
}

#[derive(Default)]
struct Recorder {
    nodes: Vec<Node>,
    steps: Vec<Step>,
}

impl Recorder {
    fn push(&mut self, node: Node) -> usize {
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    fn open(&mut self) -> (usize, usize) {
        let id = self.push(Node::Scalar(String::new()));
        (id, id)
    }

    fn close(&mut self, id: usize, node: Node) {
        self.nodes[id] = node;
        self.steps.push(Step::Closed(id));
    }

    fn render(&self, id: usize) -> String {
        let list = |ids: &[usize]| {
            ids.iter()
                .map(|&id| self.render(id))
                .collect::<Vec<_>>()
                .join(",")
        };
        match &self.nodes[id] {
            Node::Scalar(value) => value.clone(),
            Node::Sequence(items) => format!("[{}]", list(items)),
            Node::Set(members) => format!("<{}>", list(members)),
            Node::Mapping(merge, pairs) => {
                let merge = merge.map(|id| format!("<<{}", self.render(id)));
                let pairs = pairs
                    .iter()
                    .map(|&(key, value)| format!("{}:{}", self.render(key), self.render(value)));
                let entries: Vec<String> = merge.into_iter().chain(pairs).collect();
                format!("{{{}}}", entries.join(","))
            }
        }
    }
}

impl HostBuilder for Recorder {
    type Node = usize;
    type Error = ParseError;
    type OpenSequence = usize;
    type OpenMapping = usize;
    type OpenSet = usize;

    fn share(&mut self, node: &usize) -> usize {
        *node
    }

    fn null(&mut self) -> Result<usize, ParseError> {
        Ok(self.push(Node::Scalar("~".to_owned())))
    }

    fn scalar(
        &mut self,
        value: &str,
        _: ScalarStyle,
        _: Option<&Tag<'_>>,
    ) -> Result<usize, ParseError> {
        Ok(self.push(Node::Scalar(value.to_owned())))
    }

    fn open_sequence(&mut self) -> Result<(usize, usize), ParseError> {
        Ok(self.open())
    }

    fn open_mapping(&mut self) -> Result<(usize, usize), ParseError> {
        Ok(self.open())
    }

    fn open_set(&mut self) -> Result<(usize, usize), ParseError> {
        Ok(self.open())
    }

    fn check_key(&mut self, _: &usize) -> Result<(), ParseError> {
        Ok(())
    }

    fn close_sequence(&mut self, sequence: usize, items: Vec<usize>) -> Result<(), ParseError> {
        self.close(sequence, Node::Sequence(items));
        Ok(())
    }

    fn close_mapping(
        &mut self,
        mapping: usize,
        merge: Option<Merge<usize>>,
        pairs: Vec<Pair<usize>>,
        _: DocumentIndex,
    ) -> Result<(), ParseError> {
        let pairs = pairs
            .into_iter()
            .map(|pair| (pair.key, pair.value))
            .collect();
        self.close(
            mapping,
            Node::Mapping(merge.map(|merge| merge.value), pairs),
        );
        Ok(())
    }

    fn close_set(
        &mut self,
        set: usize,
        members: Vec<(usize, SourcePosition)>,
        _: DocumentIndex,
    ) -> Result<(), ParseError> {
        let members = members.into_iter().map(|(member, _)| member).collect();
        self.close(set, Node::Set(members));
        Ok(())
    }

    fn release_merge_source(&mut self, node: &usize) {
        self.steps.push(Step::Released(*node));
    }
}

/// The containers released while loading `input`, in order. Each release must directly follow
/// the close of its container, and no container is released twice.
#[track_caller]
fn released(input: &str) -> Vec<String> {
    let normalized = NormalizedInput::new(input).unwrap();
    let mut source = EventStream::new(&normalized, ParseLimits::default());
    let mut recorder = Recorder::default();
    load_documents(&mut recorder, &mut source).unwrap();
    let mut seen = Vec::new();
    for (at, &step) in recorder.steps.iter().enumerate() {
        if let Step::Released(id) = step {
            assert_eq!(recorder.steps[at - 1], Step::Closed(id), "{input}");
            assert!(!seen.contains(&id), "released twice: {input}");
            seen.push(id);
        }
    }
    seen.into_iter().map(|id| recorder.render(id)).collect()
}

#[test]
fn release_merge_source_skips_the_source_of_an_alias_merge() {
    assert_eq!(
        released("[&m {a: 1}, {<<: *m}]"),
        ["{<<{a:1}}", "[{a:1},{<<{a:1}}]"]
    );
}

#[test]
fn release_merge_source_skips_an_anchored_sequence_merged_by_alias() {
    assert_eq!(
        released("[&s [{a: 1}], {<<: *s}]"),
        ["{<<[{a:1}]}", "[[{a:1}],{<<[{a:1}]}]"]
    );
}

#[test]
fn release_merge_source_covers_a_value_inside_a_merge_sequence_item() {
    assert_eq!(released("{<<: [{a: [1]}]}"), ["[1]", "{<<[{a:[1]}]}"]);
}

#[test]
fn release_merge_source_covers_nested_sequences() {
    assert_eq!(released("[[[1]]]"), ["[1]", "[[1]]", "[[[1]]]"]);
}

#[test]
fn release_merge_source_covers_every_document() {
    assert_eq!(released("a: 1\n---\n[2]\n"), ["{a:1}", "[2]"]);
}
