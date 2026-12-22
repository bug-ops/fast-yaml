//! Acceptance test: a `HostBuilder` opens and closes containers through per-kind tokens (#869).

use std::assert_matches;

use fast_yaml_core::events::{EventStream, ScalarStyle, Tag};
use fast_yaml_core::host_load::{HostBuilder, Merge, Pair, load_documents};
use fast_yaml_core::{DocumentIndex, NormalizedInput, ParseError, ParseLimits, SourcePosition};

#[derive(Debug, PartialEq, Eq)]
enum Node {
    Open,
    Scalar(String),
    Sequence(Vec<usize>),
    Mapping(Vec<(usize, usize)>),
    Set(Vec<usize>),
}

#[derive(Debug)]
struct Failure;

impl From<ParseError> for Failure {
    fn from(_: ParseError) -> Self {
        Self
    }
}

// Neither `Clone` nor `Copy`: a token closes its container once.
struct Sequence(usize);
struct Mapping {
    id: usize,
    checked: usize,
}
struct Set(usize);

#[derive(Default)]
struct Arena {
    nodes: Vec<Node>,
    checked_at_close: Vec<usize>,
}

impl Arena {
    fn push(&mut self, node: Node) -> usize {
        self.nodes.push(node);
        self.nodes.len() - 1
    }
}

impl HostBuilder for Arena {
    type Node = usize;
    type Error = Failure;
    type OpenSequence = Sequence;
    type OpenMapping = Mapping;
    type OpenSet = Set;

    fn share(&mut self, node: &usize) -> usize {
        *node
    }

    fn null(&mut self) -> Result<usize, Failure> {
        Ok(self.push(Node::Scalar("null".to_owned())))
    }

    fn scalar(
        &mut self,
        value: &str,
        _: ScalarStyle,
        _: Option<&Tag<'_>>,
    ) -> Result<usize, Failure> {
        Ok(self.push(Node::Scalar(value.to_owned())))
    }

    fn open_sequence(&mut self) -> Result<(usize, Sequence), Failure> {
        let id = self.push(Node::Open);
        Ok((id, Sequence(id)))
    }

    fn open_mapping(&mut self) -> Result<(usize, Mapping), Failure> {
        let id = self.push(Node::Open);
        Ok((id, Mapping { id, checked: 0 }))
    }

    fn open_set(&mut self) -> Result<(usize, Set), Failure> {
        let id = self.push(Node::Open);
        Ok((id, Set(id)))
    }

    fn check_key(&mut self, _: &usize) -> Result<(), Failure> {
        Ok(())
    }

    fn check_mapping_pair(
        &mut self,
        mapping: &mut Mapping,
        _: &usize,
        _: SourcePosition,
        _: DocumentIndex,
    ) -> Result<(), Failure> {
        mapping.checked += 1;
        Ok(())
    }

    fn close_sequence(&mut self, open: Sequence, items: Vec<usize>) -> Result<(), Failure> {
        self.nodes[open.0] = Node::Sequence(items);
        Ok(())
    }

    fn close_mapping(
        &mut self,
        open: Mapping,
        _: Option<Merge<usize>>,
        pairs: Vec<Pair<usize>>,
        _: DocumentIndex,
    ) -> Result<(), Failure> {
        self.checked_at_close.push(open.checked);
        self.nodes[open.id] = Node::Mapping(pairs.into_iter().map(|p| (p.key, p.value)).collect());
        Ok(())
    }

    fn close_set(
        &mut self,
        open: Set,
        members: Vec<(usize, SourcePosition)>,
        _: DocumentIndex,
    ) -> Result<(), Failure> {
        self.nodes[open.0] = Node::Set(members.into_iter().map(|(m, _)| m).collect());
        Ok(())
    }
}

#[test]
fn test_load_documents_closes_each_kind_with_its_own_token() {
    let input = NormalizedInput::new("&m {a: [x], b: !!set {y}, c: *m}").unwrap();
    let mut source = EventStream::new(&input, ParseLimits::default()).linking_recursive_aliases();
    let mut arena = Arena::default();

    let roots = load_documents(&mut arena, &mut source).unwrap();

    let Node::Mapping(pairs) = &arena.nodes[roots[0]] else {
        panic!("root is a mapping: {:?}", arena.nodes[roots[0]]);
    };
    let values: Vec<usize> = pairs.iter().map(|&(_, value)| value).collect();
    assert_matches!(&arena.nodes[values[0]], Node::Sequence(items) if items.len() == 1);
    assert_matches!(&arena.nodes[values[1]], Node::Set(members) if members.len() == 1);
    assert_eq!(values[2], roots[0], "the alias shares the open mapping");
    assert_eq!(arena.checked_at_close, [3]);
    assert!(
        !arena.nodes.contains(&Node::Open),
        "every container was closed"
    );
}
