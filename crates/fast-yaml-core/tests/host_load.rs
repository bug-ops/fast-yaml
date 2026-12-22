//! Direct tests of the contract between [`load_documents`] and a [`HostBuilder`].

use std::assert_matches;

use fast_yaml_core::events::{EventStream, ScalarStyle, Tag};
use fast_yaml_core::host_load::{HostBuilder, Merge, Pair, load_documents};
use fast_yaml_core::{DocumentIndex, NormalizedInput, ParseError, ParseLimits, SourcePosition};

#[derive(Debug, PartialEq, Eq)]
enum Node {
    Null,
    Scalar(String),
    Sequence(Vec<usize>),
    Mapping {
        merge: Option<usize>,
        pairs: Vec<(usize, usize)>,
    },
    Set(Vec<usize>),
    Open,
}

#[derive(Debug)]
enum Failure {
    Parse(ParseError),
    CollectionKey,
}

impl From<ParseError> for Failure {
    fn from(error: ParseError) -> Self {
        Self::Parse(error)
    }
}

/// An arena host: handles are indices, so a shared handle is the same index.
#[derive(Debug, Default)]
struct Arena(Vec<Node>);

impl Arena {
    fn push(&mut self, node: Node) -> usize {
        self.0.push(node);
        self.0.len() - 1
    }

    fn open(&mut self) -> (usize, usize) {
        let id = self.push(Node::Open);
        (id, id)
    }
}

impl HostBuilder for Arena {
    type Node = usize;
    type Error = Failure;
    type OpenSequence = usize;
    type OpenMapping = usize;
    type OpenSet = usize;

    fn share(&mut self, node: &usize) -> usize {
        *node
    }

    fn null(&mut self) -> Result<usize, Failure> {
        Ok(self.push(Node::Null))
    }

    fn scalar(
        &mut self,
        value: &str,
        _: ScalarStyle,
        _: Option<&Tag<'_>>,
    ) -> Result<usize, Failure> {
        Ok(self.push(Node::Scalar(value.to_owned())))
    }

    fn open_sequence(&mut self) -> Result<(usize, usize), Failure> {
        Ok(self.open())
    }

    fn open_mapping(&mut self) -> Result<(usize, usize), Failure> {
        Ok(self.open())
    }

    fn open_set(&mut self) -> Result<(usize, usize), Failure> {
        Ok(self.open())
    }

    fn check_key(&mut self, key: &usize) -> Result<(), Failure> {
        match self.0[*key] {
            Node::Null | Node::Scalar(_) => Ok(()),
            _ => Err(Failure::CollectionKey),
        }
    }

    fn close_sequence(&mut self, sequence: usize, items: Vec<usize>) -> Result<(), Failure> {
        self.0[sequence] = Node::Sequence(items);
        Ok(())
    }

    fn close_mapping(
        &mut self,
        mapping: usize,
        merge: Option<Merge<usize>>,
        pairs: Vec<Pair<usize>>,
        _: DocumentIndex,
    ) -> Result<(), Failure> {
        self.0[mapping] = Node::Mapping {
            merge: merge.map(|merge| merge.value),
            pairs: pairs
                .into_iter()
                .map(|pair| (pair.key, pair.value))
                .collect(),
        };
        Ok(())
    }

    fn close_set(
        &mut self,
        set: usize,
        members: Vec<(usize, SourcePosition)>,
        _: DocumentIndex,
    ) -> Result<(), Failure> {
        self.0[set] = Node::Set(members.into_iter().map(|(member, _)| member).collect());
        Ok(())
    }
}

fn load(input: &str) -> Result<(Arena, Vec<usize>), Failure> {
    let normalized = NormalizedInput::new(input)?;
    let mut source =
        EventStream::new(&normalized, ParseLimits::default()).linking_recursive_aliases();
    let mut arena = Arena::default();
    let roots = load_documents(&mut arena, &mut source)?;
    Ok((arena, roots))
}

fn items(arena: &Arena, id: usize) -> &[usize] {
    match &arena.0[id] {
        Node::Sequence(items) => items,
        other => panic!("not a sequence: {other:?}"),
    }
}

#[test]
fn an_alias_is_the_handle_of_its_anchor() {
    let (arena, roots) = load("[&a x, *a, &b [1], *b]").unwrap();
    let items = items(&arena, roots[0]);
    assert_eq!(items[0], items[1]);
    assert_eq!(items[2], items[3]);
}

#[test]
fn a_recursive_alias_closes_a_cycle() {
    let (arena, roots) = load("&a [*a]").unwrap();
    assert_eq!(items(&arena, roots[0]), [roots[0]]);
}

#[test]
fn the_merge_value_is_passed_apart_from_the_pairs() {
    let (arena, roots) = load("{k: v, <<: {b: 2}}").unwrap();
    let Node::Mapping {
        merge: Some(merge),
        pairs,
    } = &arena.0[roots[0]]
    else {
        panic!("not a merging mapping");
    };
    assert_eq!(pairs.len(), 1);
    assert_eq!(arena.0[pairs[0].0], Node::Scalar("k".to_owned()));
    let Node::Mapping { pairs, .. } = &arena.0[*merge] else {
        panic!("not a mapping");
    };
    assert_eq!(arena.0[pairs[0].0], Node::Scalar("b".to_owned()));
}

#[test]
fn a_set_tag_opens_a_set() {
    let (arena, roots) = load("!!set {x, y}").unwrap();
    assert_matches!(&arena.0[roots[0]], Node::Set(members) if members.len() == 2);
}

#[test]
fn every_document_has_a_root_and_anchors_do_not_cross_them() {
    let (arena, roots) = load("---\n---\nb\n").unwrap();
    assert_eq!(roots.len(), 2);
    assert_eq!(arena.0[roots[1]], Node::Scalar("b".to_owned()));
    assert_matches!(load("&a x\n---\n*a\n"), Err(Failure::Parse(_)));
}

#[test]
fn a_stream_without_documents_loads_none() {
    for input in ["", "# c\n"] {
        assert_eq!(load(input).unwrap().1.len(), 0, "{input:?}");
    }
}

#[test]
fn a_builder_failure_stops_the_load_before_a_later_syntax_error() {
    assert_matches!(load("{[1]: 2}\n---\n["), Err(Failure::CollectionKey));
}

#[test]
fn a_syntax_error_is_the_builder_error() {
    assert_matches!(load("a: ["), Err(Failure::Parse(ParseError::Syntax(_))));
}
