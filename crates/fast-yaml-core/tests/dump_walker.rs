//! The shared host-graph walker: collisions, depth, and cycles as anchors and aliases.

use std::assert_matches;

use fast_yaml_core::{
    DumpBudget, DumpDocument, DumpError, Emitter, EmitterConfig, Failure, HostShape, HostTracker,
    HostWalker, Layout, LimitKind, MaxDepth, MaxDumpNodes, MaxOutputBytes, Step, Value, walk_host,
};
use saphyr_parser::Parser as Events;

/// One object of a host graph; children are indexes into it, so it can hold cycles.
enum Object {
    Int(i64),
    List(Vec<usize>),
    Map(Vec<(usize, usize)>),
    Set(Vec<usize>),
}

struct Graph<'g> {
    objects: &'g [Object],
    /// How many containers were listed.
    listed: usize,
}

#[derive(Default)]
struct Open(Vec<usize>);

impl HostTracker<usize> for Open {
    type Error = DumpError;

    fn enter(&mut self, container: &usize) -> Result<Option<usize>, DumpError> {
        let found = self.0.iter().position(|open| open == container);
        if found.is_none() {
            self.0.push(*container);
        }
        Ok(found)
    }

    fn leave(&mut self) -> Result<(), DumpError> {
        self.0.pop();
        Ok(())
    }
}

impl HostWalker for Graph<'_> {
    type Item = usize;
    type Container = usize;
    type Key = usize;
    type Error = DumpError;
    type Tracker = Open;

    fn classify(
        &mut self,
        item: usize,
        _: &mut DumpBudget,
    ) -> Result<Step<usize>, Failure<DumpError>> {
        Ok(match &self.objects[item] {
            Object::Int(i) => Step::Scalar(Value::Int(*i)),
            Object::List(_) => Step::Container(HostShape::Sequence, item),
            Object::Map(_) => Step::Container(HostShape::Mapping, item),
            Object::Set(_) => Step::Container(HostShape::Set, item),
        })
    }

    fn children(
        &mut self,
        container: usize,
        budget: &mut DumpBudget,
    ) -> Result<Vec<usize>, Failure<DumpError>> {
        self.listed += 1;
        let children = match &self.objects[container] {
            Object::Int(_) => Vec::new(),
            Object::List(items) | Object::Set(items) => items.clone(),
            Object::Map(entries) => entries
                .iter()
                .flat_map(|&entry| <[usize; 2]>::from(entry))
                .collect(),
        };
        budget.charge_nodes(children.len())?;
        Ok(children)
    }

    fn tracker(&mut self) -> Result<Open, DumpError> {
        Ok(Open::default())
    }

    fn key(&self, container: &usize) -> usize {
        *container
    }

    fn dump_error(error: DumpError) -> DumpError {
        error
    }
}

fn walk(objects: &[Object]) -> Result<DumpDocument, DumpError> {
    let mut graph = Graph { objects, listed: 0 };
    walk_host(&mut graph, 0, &mut DumpBudget::default())
}

#[expect(
    clippy::disallowed_methods,
    reason = "the walker's own output, a few bytes long, is checked to scan"
)]
fn emit(document: &DumpDocument, layout: Layout) -> String {
    let config = EmitterConfig::new().with_layout(layout);
    let output = Emitter::emit_document_str(document, &config).unwrap();
    let events: Result<Vec<_>, _> = Events::new_from_str(&output).collect();
    assert!(events.is_ok(), "unparsable output {output:?}: {events:?}");
    output
}

/// `[1, <self>]`
fn self_list() -> Vec<Object> {
    vec![Object::List(vec![1, 0]), Object::Int(1)]
}

#[test]
fn acyclic_output_is_that_of_the_value_emitter() {
    let objects = [
        Object::Map(vec![(1, 2)]),
        Object::Int(1),
        Object::List(vec![1, 3]),
        Object::Set(vec![1]),
    ];
    let mut set = fast_yaml_core::Set::new();
    set.insert(Value::Int(1));
    let mut map = fast_yaml_core::Mapping::new();
    map.insert(
        Value::Int(1),
        Value::Sequence(vec![Value::Int(1), Value::Set(set)]),
    );
    for layout in [Layout::Block, Layout::Flow] {
        let config = EmitterConfig::new().with_layout(layout);
        let expected = Emitter::emit_str_with_config(&Value::Mapping(map.clone()), &config);
        assert_eq!(emit(&walk(&objects).unwrap(), layout), expected.unwrap());
    }
}

#[test]
fn a_back_edge_becomes_an_anchor_and_an_alias() {
    let document = walk(&self_list()).unwrap();
    assert_eq!(
        emit(&document, Layout::Block),
        "&anchor1\n- 1\n- *anchor1\n"
    );
    assert_eq!(emit(&document, Layout::Flow), "&anchor1 [1, *anchor1]\n");
    assert!(document.estimated_yaml_len() > 0);
}

#[test]
fn nested_and_mutual_cycles_survive_sorting() {
    // {2: [<root>], 1: <root>}
    let objects = [
        Object::Map(vec![(1, 2), (3, 0)]),
        Object::Int(2),
        Object::List(vec![0]),
        Object::Int(1),
    ];
    let mut document = walk(&objects).unwrap();
    document.sort_keys();
    for layout in [Layout::Block, Layout::Flow] {
        let output = emit(&document, layout);
        assert_eq!(output.matches("*anchor1").count(), 2, "{output}");
        assert!(output.find('1') < output.find('2'), "{output}");
    }
}

#[test]
fn a_cycle_through_a_key_or_member_is_refused() {
    // a list holding itself, used as a mapping key, then as a set member
    let cases = [
        [
            Object::Map(vec![(1, 2)]),
            Object::List(vec![1]),
            Object::Int(1),
        ],
        [Object::Set(vec![1]), Object::List(vec![1]), Object::Int(1)],
        [Object::Map(vec![(0, 2)]), Object::Int(0), Object::Int(1)],
    ];
    for objects in cases {
        assert_eq!(walk(&objects).unwrap_err(), DumpError::CyclicKey);
    }
}

#[test]
fn equal_keys_and_members_are_refused() {
    let keys = [
        Object::Map(vec![(1, 1), (2, 1)]),
        Object::Int(1),
        Object::Int(1),
    ];
    assert_eq!(walk(&keys).unwrap_err(), DumpError::DuplicateKey);
    let members = [Object::Set(vec![1, 2]), Object::Int(1), Object::Int(1)];
    assert_eq!(walk(&members).unwrap_err(), DumpError::DuplicateSetMember);
}

fn nested(depth: usize) -> Vec<Object> {
    let mut objects: Vec<Object> = (1..=depth).map(|next| Object::List(vec![next])).collect();
    objects.push(Object::Int(1));
    objects
}

#[test]
fn depth_is_bounded_at_the_default() {
    let max = MaxDepth::DEFAULT.get();
    assert!(walk(&nested(max)).is_ok());
    assert_eq!(
        walk(&nested(max + 1)).unwrap_err(),
        DumpError::Limit(LimitKind::Depth(MaxDepth::DEFAULT))
    );
}

/// A limit without a repeated container is reported from the one and only pass, so a host
/// source that yields its items once cannot come back empty.
#[test]
fn a_deep_acyclic_graph_is_listed_once() {
    let objects = nested(MaxDepth::DEFAULT.get() + 10);
    let mut graph = Graph {
        objects: &objects,
        listed: 0,
    };
    let result: Result<_, DumpError> = walk_host(&mut graph, 0, &mut DumpBudget::default());
    assert_matches!(result, Err(DumpError::Limit(LimitKind::Depth(_))));
    assert_eq!(graph.listed, MaxDepth::DEFAULT.get());
}

/// What was walked while going round the cycle is not charged.
#[test]
fn a_cut_cycle_is_charged_once() {
    let mut budget = DumpBudget::default();
    let mut graph = Graph {
        objects: &self_list(),
        listed: 0,
    };
    walk_host(&mut graph, 0, &mut budget).unwrap();
    let mut expected = DumpBudget::default();
    expected.charge_nodes(2).unwrap();
    assert_eq!(format!("{budget:?}"), format!("{expected:?}"));
}

/// The node budget of a wide cycle runs out before the depth does.
#[test]
fn a_cycle_that_exhausts_the_node_budget_is_still_cut() {
    let mut children = vec![1; 100_000];
    children.push(0);
    let objects = [Object::List(children), Object::Int(1)];
    let mut budget = DumpBudget::new(MaxOutputBytes::DEFAULT, MaxDumpNodes::new(300_000));
    let mut graph = Graph {
        objects: &objects,
        listed: 0,
    };
    let document = walk_host(&mut graph, 0, &mut budget).unwrap();
    assert!(emit(&document, Layout::Flow).starts_with("&anchor1 [1, "));
}
