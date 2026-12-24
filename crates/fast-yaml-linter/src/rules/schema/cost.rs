//! A static bound on what validating each value against a schema can cost.
//!
//! The validator evaluates every subschema that applies to a value, however often it was
//! reached, so a short chain of `$ref` and combinators, or a recursion that branches, costs
//! exponential time. This walks the sets of schemas that can apply to one value, whatever the
//! instance, and refuses a schema when a set or the walk grows past a limit. References are
//! resolved by the resolver the validator uses.
//!
//! Each set met is a state of an automaton, so that a document is charged by the schemas that can
//! apply at each of its paths rather than by the costliest set of the schema.
//!
//! `unevaluatedProperties` and `unevaluatedItems` validate subschemas again to learn what was
//! evaluated, and those walks nest. Every value therefore carries a count of the walks that
//! rescan it, `W`, and each state charges an affine function of it. A walk that marks what a
//! value holds costs more than the subschemas it validates: each schema it visits is one more
//! application, more as the stack of active visits grows, and reads every member name or item.
//! The rules follow the two paths of jsonschema 0.66.1 (`keywords/unevaluated_properties.rs`,
//! `unevaluated_items.rs`) and ignore its memo, which only ever removes walks.
//!
//! Listing the errors of a failing `anyOf` or `oneOf` runs `is_valid` on a branch and then lists the
//! errors of that branch, which repeats both one level down (`keywords/any_of.rs`, `one_of.rs`), so
//! that a subschema is applied once more for each failing combinator above it. A second model
//! charges that, for documents that may not match.
//!
//! Each member of a mapping is also charged for each time each subschema with `properties` looks it
//! up: by the number of names listed there, and by the bytes of long names.
//!
//! This bounds the subschemas applied, the marking visits made and the member names compared.
//! The member names that `allOf` branches combine are charged apart, in [`merges`].

mod merges;

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Arc;

use jsonschema::{Draft, Registry, Resource, Retrieve};
use referencing::Resolver;
use serde_json::{Map, Value as Json};

use super::patterns;
use super::scans::{self, Charge, LengthBound, Reads};

/// Most subschema applications to one value.
const MAX_APPLICATIONS: usize = 10_000;
/// Most applications the whole walk may look at.
const MAX_WALK: usize = 1_000_000;
/// Bytes of one literal of a schema that cost one more application: jsonschema hashes a name it
/// looks up, parses a number it compares and copies both into errors, each time.
const LITERAL_BYTES: usize = 64;
/// Most parts of an `unevaluatedProperties` that jsonschema folds in without walking them again.
const MAX_PARTS: usize = 64;
/// Names a lookup of a member name, or of a merged name, may compare it with for one unit, which a
/// unit of the scan budget takes about as long as.
pub(super) const NAMES_PER_UNIT: usize = 8;
/// Bytes of a name jsonschema compares along with its length, so that only a longer one is compared
/// whole.
pub(super) const INLINE_NAME_BYTES: usize = 16;

/// Identifies a [`State`] of a [`CostModel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct StateId(usize);

impl StateId {
    /// The state of a value no subschema applies to.
    const FREE: Self = Self(0);

    #[cfg(test)]
    pub(super) const fn new(index: usize) -> Self {
        Self(index)
    }
}

/// `slope * walks + offset`: a count that grows with the rescan walks of the value it is
/// charged on. Arithmetic saturates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Affine {
    slope: usize,
    offset: usize,
}

impl Affine {
    const ZERO: Self = Self::new(0, 0);
    const ONE: Self = Self::new(0, 1);
    /// The walks of the value itself.
    const WALKS: Self = Self::new(1, 0);
    /// Once, and once more for each walk.
    const ONCE: Self = Self::new(1, 1);

    const fn new(slope: usize, offset: usize) -> Self {
        Self { slope, offset }
    }

    const fn plus(self, other: Self) -> Self {
        Self::new(
            self.slope.saturating_add(other.slope),
            self.offset.saturating_add(other.offset),
        )
    }

    const fn times(self, factor: usize) -> Self {
        Self::new(
            self.slope.saturating_mul(factor),
            self.offset.saturating_mul(factor),
        )
    }

    /// The larger coefficient of each, at least either for every count of walks.
    fn max(self, other: Self) -> Self {
        Self::new(self.slope.max(other.slope), self.offset.max(other.offset))
    }

    const fn at(self, walks: usize) -> usize {
        self.slope.saturating_mul(walks).saturating_add(self.offset)
    }
}

/// What kind of value a charge is for: which `unevaluated*` keyword acts on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Scalar,
    Sequence,
    /// A mapping or a `!!set`, which reaches the validator as an object.
    Mapping,
}

/// The state of what a value holds, and the walks that reach it, of those of the value.
#[derive(Debug, Clone, Copy)]
pub(super) struct Transition {
    pub(super) state: StateId,
    walks: Affine,
}

impl Transition {
    const FREE: Self = Self {
        state: StateId::FREE,
        walks: Affine::ZERO,
    };

    /// The walks of what a value with `walks` holds.
    pub(super) const fn walks(self, walks: usize) -> usize {
        self.walks.at(walks)
    }
}

/// What an array or an object of a state is charged.
#[derive(Debug, Default, Clone, Copy)]
struct Charges {
    applications: Affine,
    unique: Affine,
    compared: Affine,
    /// Schemas a marking walk visits.
    visits: Affine,
    /// Units of looking up one member name, and the bytes of `properties` names it can be compared
    /// with in full.
    lookups: Affine,
    name_bytes: Affine,
}

impl Charges {
    const NONE: Self = Self {
        applications: Affine::ZERO,
        unique: Affine::ZERO,
        compared: Affine::ZERO,
        visits: Affine::ZERO,
        lookups: Affine::ZERO,
        name_bytes: Affine::ZERO,
    };

    /// Adds the lookups of the member names by a subschema whose `properties` come to `names`.
    const fn add_lookups(&mut self, names: Names, rescan: Rescan) {
        let times = Affine::ONE.plus(rescan.walks).plus(rescan.contributing);
        self.lookups = self.lookups.plus(times.times(names.units));
        self.name_bytes = self.name_bytes.plus(times.times(names.compared_bytes));
    }

    const fn add(&mut self, weight: usize, unique: usize, compared: usize, rescan: Rescan) {
        let times = Affine::ONE.plus(rescan.walks);
        self.visits = self.visits.plus(rescan.marking);
        self.applications = self.applications.plus(times.times(weight));
        self.unique = self.unique.plus(times.times(unique));
        self.compared = self.compared.plus(times.times(compared));
    }
}

/// What a scalar of a state is charged.
#[derive(Debug, Default, Clone)]
struct ScalarCharges {
    applications: Affine,
    /// Units read of each byte of a string by the checks that read it whole.
    patterns: Affine,
    /// How many lone `minLength` or `maxLength` checks of each bound apply.
    lengths: BTreeMap<LengthBound, Affine>,
    /// Units read of each digit of a long integer.
    numbers: Affine,
    /// How many `format: regex` checks apply.
    regexes: Affine,
}

impl ScalarCharges {
    fn add(&mut self, weight: usize, reads: &Reads, rescan: Rescan) {
        let times = Affine::ONE.plus(rescan.walks);
        self.applications = self.applications.plus(times.times(weight));
        self.patterns = self.patterns.plus(times.times(reads.string));
        self.numbers = self.numbers.plus(times.times(reads.number));
        self.regexes = self.regexes.plus(times.times(reads.regex));
        if let Some(bound) = reads.length {
            let checks = self.lengths.entry(bound).or_default();
            *checks = checks.plus(times);
        }
    }
}

/// The set of subschemas that can apply to a value, and the states of what it holds.
#[derive(Debug)]
pub(super) struct State {
    cost: usize,
    /// Schemas on the longest path of in-place applicators.
    depth: usize,
    longest: usize,
    scalar: ScalarCharges,
    sequence: Charges,
    mapping: Charges,
    key_patterns: Affine,
    named: BTreeMap<Arc<str>, Transition>,
    other: Transition,
    /// Positional items first; the last one stands for every later item.
    items: Vec<Transition>,
    keys: Option<Transition>,
}

impl State {
    const FREE: Self = Self {
        cost: 1,
        depth: 0,
        longest: 0,
        scalar: ScalarCharges {
            applications: Affine::ONCE,
            patterns: Affine::ZERO,
            lengths: BTreeMap::new(),
            numbers: Affine::ZERO,
            regexes: Affine::ZERO,
        },
        sequence: Charges::NONE,
        mapping: Charges::NONE,
        key_patterns: Affine::ZERO,
        named: BTreeMap::new(),
        other: Transition::FREE,
        items: Vec::new(),
        keys: None,
    };

    /// Work of one value, at least 1, without rescans: one unit per subschema applied, plus one
    /// per error its `required` lists can raise and per node of an `enum` or `const` compared
    /// deeply. This is what listing the errors holds.
    pub(super) const fn cost(&self) -> usize {
        self.cost
    }

    /// [`Self::cost`] of a value of `kind` with every rescan walk, which is time.
    pub(super) fn applications(&self, kind: Kind, walks: usize) -> usize {
        match kind {
            Kind::Scalar => self.scalar.applications.at(walks),
            Kind::Sequence => self.sequence.applications.at(walks).max(1),
            Kind::Mapping => self.mapping.applications.at(walks).max(1),
        }
    }

    /// The schemas that the marking walks of a value of `kind` visit.
    pub(super) const fn visits(&self, kind: Kind, walks: usize) -> usize {
        match kind {
            Kind::Scalar => 0,
            Kind::Sequence => self.sequence.visits.at(walks),
            Kind::Mapping => self.mapping.visits.at(walks),
        }
    }

    /// The most schemas a marking walk of the value has on its stack at once.
    pub(super) const fn depth(&self) -> usize {
        self.depth
    }

    /// The longest `pattern` or property name of an applied subschema.
    pub(super) const fn longest(&self) -> usize {
        self.longest
    }

    /// The length bounds that [`Self::string_scans`] examines for each text. Each is of a schema
    /// that applies to the text, so a whole walk examines no more of them than it counts
    /// applications.
    pub(super) fn length_bounds(&self) -> usize {
        self.scalar.lengths.len()
    }

    /// Units read to validate `text`, its walks included.
    pub(super) fn string_scans(&self, text: &str, walks: usize) -> Charge {
        let len = text.len();
        let pairs = if self.scalar.regexes == Affine::ZERO {
            0
        } else {
            scans::regex_pairs(text)
        };
        Charge::of(walks, |walks| {
            let counted = self
                .scalar
                .lengths
                .iter()
                .filter(|(bound, _)| bound.counts(len))
                .fold(self.scalar.patterns.at(walks), |reads, (_, checks)| {
                    reads.saturating_add(checks.at(walks))
                });
            len.saturating_mul(counted)
                .saturating_add(pairs.saturating_mul(self.scalar.regexes.at(walks)))
        })
    }

    /// Units read to validate an integer of `digits` too long for 64 bits, its walks included.
    pub(super) const fn number_reads(&self, digits: usize, walks: usize) -> usize {
        digits.saturating_mul(self.scalar.numbers.at(walks))
    }

    /// Units `uniqueItems` reads of each unit of an array, and `const` and `enum` of each byte of
    /// its strings.
    pub(super) const fn sequence_reads(&self, walks: usize) -> (usize, usize) {
        (
            self.sequence.unique.at(walks),
            self.sequence.compared.at(walks),
        )
    }

    /// Units `const` and `enum` read of each byte of the strings of an object.
    pub(super) const fn mapping_reads(&self, walks: usize) -> usize {
        self.mapping.compared.at(walks)
    }

    /// How many times the `patternProperties` of an applied subschema scan each key of a mapping,
    /// so that a key is charged its length once for each.
    pub(super) const fn key_patterns(&self, walks: usize) -> usize {
        self.key_patterns.at(walks)
    }

    /// What looking up each member name of a mapping costs: units, and the bytes of `properties`
    /// names that a name longer than [`INLINE_NAME_BYTES`] can be compared with in full.
    pub(super) const fn member_lookups(&self, walks: usize) -> (usize, usize) {
        (
            self.mapping.lookups.at(walks),
            self.mapping.name_bytes.at(walks),
        )
    }

    /// The state of the value under the mapping key or set member `name`.
    pub(super) fn member(&self, name: &str) -> Transition {
        self.named.get(name).copied().unwrap_or(self.other)
    }

    /// The state of the sequence item at `index`.
    pub(super) fn item(&self, index: usize) -> Transition {
        self.items
            .get(index)
            .or_else(|| self.items.last())
            .copied()
            .unwrap_or(Transition::FREE)
    }

    /// The state of the mapping keys, if `propertyNames` validates them.
    pub(super) const fn keys(&self) -> Option<Transition> {
        self.keys
    }
}

/// What validating a document can cost, and what listing the errors of one that may not match can,
/// which applies a subschema once more for each failing `anyOf` or `oneOf` above it.
#[derive(Debug)]
pub(super) struct CostModels {
    /// A validity check, and listing the errors of a valid document.
    pub(super) validity: CostModel,
    /// Listing the errors of a document once.
    pub(super) listing: CostModel,
    /// The merges of `allOf` branches, made once whatever the documents.
    pub(super) merges: merges::Merges,
}

/// Which work of the validator a walk charges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pass {
    Validity,
    Listing,
}

/// What validating the values of a document against a schema can cost, path by path.
#[derive(Debug)]
pub(super) struct CostModel {
    states: Vec<State>,
    root: StateId,
}

impl CostModel {
    /// The state of a document.
    pub(super) const fn root(&self) -> StateId {
        self.root
    }

    #[cfg(test)]
    pub(super) const fn len(&self) -> usize {
        self.states.len()
    }

    /// Drops the charge of the marking visits, which leaves that of the applications.
    #[cfg(test)]
    pub(super) fn without_visits(mut self) -> Self {
        for state in &mut self.states {
            state.sequence.visits = Affine::ZERO;
            state.mapping.visits = Affine::ZERO;
        }
        self
    }

    pub(super) fn state(&self, id: StateId) -> &State {
        static UNKNOWN: State = State::FREE;
        self.states.get(id.0).unwrap_or(&UNKNOWN)
    }
}

/// Why a schema is refused.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(super) enum Refusal {
    #[error("applying it to one value could take exponential time or too long")]
    TooComplex,
    #[error("it is too large to check")]
    TooLarge,
    #[error("'{0}' is not supported")]
    Unsupported(&'static str),
    #[error("{0}")]
    Unresolved(String),
}

/// A subschema and what its references resolve against.
#[derive(Clone)]
struct Node<'r> {
    schema: &'r Json,
    resolver: Resolver<'r>,
    draft: Draft,
}

impl<'r> Node<'r> {
    fn child(&self, schema: &'r Json) -> Result<Self, Refusal> {
        // Its own `$schema` decides how its id reads, as in the validator
        let draft = self.draft.detect(schema);
        let resolver = self
            .resolver
            .in_subresource(draft.create_resource_ref(schema))
            .map_err(unresolved)?;
        Ok(Self {
            schema,
            resolver,
            draft,
        })
    }

    fn object(&self) -> Option<&'r Map<String, Json>> {
        self.schema.as_object()
    }

    /// Identifies the subschema: the registry holds each one once.
    fn id(&self) -> usize {
        std::ptr::from_ref(self.schema).addr()
    }
}

fn unresolved(error: impl std::fmt::Display) -> Refusal {
    Refusal::Unresolved(error.to_string())
}

/// How an in-place applicator leads to a subschema, by what a rescan does with it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Edge {
    /// `allOf`: a part that a marking walk validates again.
    AllOf,
    /// `$ref`: a part that a marking walk only follows, at its own location.
    Reference,
    /// `then` and `else`: a part that a marking walk only follows.
    Followed,
    /// `dependentSchemas` and `dependencies`: a part applied on a condition, only followed.
    Dependent,
    If,
    /// `anyOf` and `oneOf`, which listing the errors applies once more when they fail.
    Branch,
    Not,
}

impl Edge {
    /// Whether it leads to a part whose condition a contribution walk checks.
    const fn is_part(self) -> bool {
        matches!(
            self,
            Self::AllOf | Self::Reference | Self::Followed | Self::Dependent
        )
    }
}

/// The subschema the `$ref` of `node` names, if it has one.
fn referenced_node<'r>(node: &Node<'r>) -> Result<Option<Node<'r>>, Refusal> {
    let Some(reference) = node
        .object()
        .and_then(|object| object.get("$ref"))
        .and_then(Json::as_str)
    else {
        return Ok(None);
    };
    let (schema, resolver, draft) = node
        .resolver
        .lookup(reference)
        .map_err(unresolved)?
        .into_inner();
    Ok(Some(Node {
        schema,
        resolver,
        draft,
    }))
}

/// Calls `visit` with every subschema that applies to what a value of `node` holds.
fn for_each_held<'r>(node: &Node<'r>, mut visit: impl FnMut(Node<'r>)) -> Result<(), Refusal> {
    let Some(object) = node.object() else {
        return Ok(());
    };
    let maps = ["properties", "patternProperties"]
        .into_iter()
        .filter_map(|keyword| object.get(keyword)?.as_object())
        .flat_map(Map::values);
    let lists = ["prefixItems", "items"]
        .into_iter()
        .filter_map(|keyword| object.get(keyword)?.as_array())
        .flatten();
    let single = [
        "items",
        "additionalItems",
        "additionalProperties",
        "unevaluatedProperties",
        "unevaluatedItems",
        "contains",
        "propertyNames",
    ]
    .into_iter()
    .filter_map(|keyword| object.get(keyword))
    .filter(|schema| !schema.is_array());
    for schema in maps.chain(lists).chain(single) {
        visit(node.child(schema)?);
    }
    Ok(())
}

/// Calls `visit` with every subschema that applies to the same value as `node`.
fn for_each_in_place<'r>(
    node: &Node<'r>,
    mut visit: impl FnMut(Node<'r>, Edge) -> Result<(), Refusal>,
) -> Result<(), Refusal> {
    let Some(object) = node.object() else {
        return Ok(());
    };
    if let Some(target) = referenced_node(node)? {
        visit(target, Edge::Reference)?;
    }
    let lists = [
        ("allOf", Edge::AllOf),
        ("anyOf", Edge::Branch),
        ("oneOf", Edge::Branch),
    ]
    .into_iter()
    .flat_map(|(keyword, edge)| {
        let listed = object.get(keyword).and_then(Json::as_array);
        listed
            .into_iter()
            .flatten()
            .map(move |schema| (schema, edge))
    });
    let single = [
        ("not", Edge::Not),
        ("if", Edge::If),
        ("then", Edge::Followed),
        ("else", Edge::Followed),
    ]
    .into_iter()
    .filter_map(|(keyword, edge)| Some((object.get(keyword)?, edge)));
    // Without an `if` the validator ignores `then` and `else`
    let single = single.filter(|(_, edge)| *edge != Edge::Followed || object.contains_key("if"));
    let maps = ["dependentSchemas", "dependencies"]
        .into_iter()
        .filter_map(|keyword| object.get(keyword)?.as_object())
        .flat_map(Map::values)
        .filter(|value| !value.is_array())
        .map(|schema| (schema, Edge::Dependent));
    for (schema, edge) in lists.chain(single).chain(maps) {
        visit(node.child(schema)?, edge)?;
    }
    Ok(())
}

/// A step of the depth-first scan of a closure.
enum ClosureStep<'r> {
    Enter(Node<'r>),
    Leave(usize),
}

/// What the in-place closure of a subschema holds, which decides how jsonschema rescans it.
#[derive(Debug, Clone, Copy, Default)]
struct Closure {
    /// Another `unevaluatedProperties`: a marking walk.
    nested: bool,
    /// An `anyOf` or `oneOf`, or a cycle: a marking walk or contributions.
    branches: bool,
    /// The parts a contribution walk would make.
    parts: usize,
    /// The parts whose condition is checked on each verdict: `if` and dependent schemas.
    conditions: usize,
}

/// How jsonschema finds what `unevaluatedProperties` or `unevaluatedItems` of a schema covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// The schema has no such keyword for the value.
    Plain,
    /// Precomputed contributions: only the conditions of the parts run again.
    Flat,
    /// Branches or more than [`MAX_PARTS`] parts, so either path may be taken: both are charged.
    Both,
    /// A walk that validates the applicators again and marks what they cover.
    Marking,
}

impl Mode {
    const fn marks(self) -> bool {
        matches!(self, Self::Both | Self::Marking)
    }

    const fn contributes(self) -> bool {
        matches!(self, Self::Flat | Self::Both)
    }
}

/// The rescans of one applied subschema, for values of one kind.
#[derive(Debug, Clone, Copy, Default)]
struct Rescan {
    /// How often the value is walked again.
    walks: Affine,
    /// The marking walks of the schema and those above it on the same value (`K`).
    marking: Affine,
    /// The contribution walks of the schema and those above it on the same value, which look up
    /// the member names in every part.
    contributing: Affine,
}

impl Rescan {
    /// The rescans of a state's own schemas, at the walks of the value.
    const ROOT: Self = Self {
        walks: Affine::WALKS,
        marking: Affine::ZERO,
        contributing: Affine::ZERO,
    };

    /// Whether it lies in the closure of a contribution walk, on the same value.
    const fn contributed(self) -> bool {
        self.contributing.offset > 0
    }

    /// With the walks of a schema that `mode` judges added to those passed on to it.
    const fn own(mut self, mode: Mode) -> Self {
        if mode.marks() {
            self.marking = self.marking.plus(Affine::ONE.plus(self.walks));
        }
        if mode.contributes() {
            self.contributing = self.contributing.plus(Affine::ONE.plus(self.walks));
        }
        self
    }

    /// The rescans of the subschema that `edge` leads to. `parts` is one more than the
    /// conditions below it, for a part of a contribution walk, and `verdicts` the conditions
    /// that an `if` of such a closure evaluates.
    const fn below(
        self,
        pass: Pass,
        mode: Mode,
        edge: Edge,
        parts: usize,
        verdicts: usize,
    ) -> Self {
        let mut walks = match edge {
            // A marking walk does not validate these again, but may check once below the keyword
            Edge::Reference | Edge::Followed | Edge::Dependent if mode.marks() => {
                self.walks.plus(Affine::ONE)
            }
            Edge::Reference | Edge::Followed | Edge::Dependent => self.walks,
            Edge::AllOf | Edge::If | Edge::Branch | Edge::Not => self.walks.plus(self.marking),
        };
        if matches!(pass, Pass::Listing) && matches!(edge, Edge::Branch) {
            walks = walks.plus(Affine::ONE);
        }
        if mode.contributes() && edge.is_part() {
            walks = walks.plus(Affine::new(0, parts));
        }
        if self.contributed() && matches!(edge, Edge::If) {
            walks = walks.plus(Affine::ONE.plus(self.walks).times(verdicts));
        }
        Self { walks, ..self }
    }
}

/// What applying `schema` to one value costs beyond its subschemas.
fn weight(schema: &Json) -> usize {
    let Some(object) = schema.as_object() else {
        return 1;
    };
    let names = |value: &Json| value.as_array().map_or(0, Vec::len);
    let required = object.get("required").map_or(0, names);
    // jsonschema walks every entry at each application, one with an empty list too
    let dependent: usize = ["dependentRequired", "dependencies"]
        .into_iter()
        .filter_map(|keyword| object.get(keyword)?.as_object())
        .flat_map(Map::values)
        .filter_map(Json::as_array)
        .map(|listed| listed.len().saturating_add(1))
        .sum();
    // An `enum` of strings only is looked up, not scanned
    let options = object
        .get("enum")
        .filter(|options| {
            options
                .as_array()
                .is_some_and(|options| !options.iter().all(Json::is_string))
        })
        .map_or(0, nodes);
    let expected = object
        .get("const")
        .filter(|expected| !expected.is_string())
        .map_or(0, nodes);
    let literals = long_literals(object);
    [required, dependent, options, expected, literals]
        .into_iter()
        .fold(1, usize::saturating_add)
}

/// The applications the long names and numbers of `object` cost on each application of it, one
/// for every [`LITERAL_BYTES`] of each.
fn long_literals(object: &Map<String, Json>) -> usize {
    let name = |name: &String| name.len() / LITERAL_BYTES;
    let number = |value: &Json| match value {
        Json::Number(number) => number.as_str().len() / LITERAL_BYTES,
        _ => 0,
    };
    let mut units = 0_usize;
    for keyword in [
        "properties",
        "dependentRequired",
        "dependentSchemas",
        "dependencies",
    ] {
        let Some(map) = object.get(keyword).and_then(Json::as_object) else {
            continue;
        };
        for (key, value) in map {
            units = units.saturating_add(name(key));
            if keyword != "properties" {
                let listed = value.as_array().into_iter().flatten();
                let listed = listed.filter_map(Json::as_str);
                units = listed.fold(units, |units, listed| {
                    units.saturating_add(listed.len() / LITERAL_BYTES)
                });
            }
        }
    }
    let required = object.get("required").and_then(Json::as_array);
    for required in required.into_iter().flatten().filter_map(Json::as_str) {
        units = units.saturating_add(required.len() / LITERAL_BYTES);
    }
    for keyword in [
        "minimum",
        "maximum",
        "exclusiveMinimum",
        "exclusiveMaximum",
        "multipleOf",
    ] {
        units = units.saturating_add(object.get(keyword).map_or(0, number));
    }
    let mut compared: Vec<&Json> = object
        .get("const")
        .into_iter()
        .chain(object.get("enum"))
        .collect();
    while let Some(value) = compared.pop() {
        match value {
            Json::Array(items) => compared.extend(items),
            Json::Object(members) => {
                for (key, value) in members {
                    units = units.saturating_add(name(key));
                    compared.push(value);
                }
            }
            value => units = units.saturating_add(number(value)),
        }
    }
    units
}

/// The longest text of `schema` that a validation error copies: its `pattern` and the names of
/// its properties.
fn longest_string(schema: &Json) -> usize {
    let Some(object) = schema.as_object() else {
        return 0;
    };
    let pattern = object.get("pattern").and_then(Json::as_str);
    let required = object
        .get("required")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .filter_map(Json::as_str);
    let names = [
        "properties",
        "patternProperties",
        "dependentRequired",
        "dependencies",
    ]
    .into_iter()
    .filter_map(|keyword| object.get(keyword)?.as_object())
    .flat_map(Map::keys)
    .map(String::as_str);
    pattern
        .into_iter()
        .chain(required)
        .chain(names)
        .map(str::len)
        .max()
        .unwrap_or_default()
}

/// How many scans of each key of a mapping the `patternProperties` of `object` come to, each
/// weighted by [`patterns::scan_weight`].
///
/// A key is scanned again by `additionalProperties` and `unevaluatedProperties`, which test it
/// against every `patternProperties` pattern to learn whether it is covered.
fn key_scans(object: &Map<String, Json>) -> usize {
    let listed = object
        .get("patternProperties")
        .and_then(Json::as_object)
        .into_iter()
        .flat_map(Map::keys)
        .map(|source| patterns::scan_weight(source))
        .fold(0, usize::saturating_add);
    let rescans = ["additionalProperties", "unevaluatedProperties"]
        .into_iter()
        .filter(|keyword| object.contains_key(*keyword))
        .count();
    listed.saturating_mul(1 + rescans)
}

/// The values held by `value`, itself included.
fn nodes(value: &Json) -> usize {
    let mut pending = vec![value];
    let mut count = 0;
    while let Some(value) = pending.pop() {
        count += 1;
        match value {
            Json::Array(items) => pending.extend(items),
            Json::Object(members) => pending.extend(members.values()),
            _ => {}
        }
    }
    count
}

/// A subschema applied to a value, and how often each kind of value rescans it.
struct Rescanned<'r> {
    node: Node<'r>,
    scalar: Rescan,
    sequence: Rescan,
    mapping: Rescan,
}

/// The schemas that apply to one value, with what they cost.
#[derive(Default)]
struct Applied<'r> {
    entries: Vec<Rescanned<'r>>,
    cost: usize,
    depth: usize,
    longest: usize,
    scalar: ScalarCharges,
    sequence: Charges,
    mapping: Charges,
    key_patterns: Affine,
}

/// What one subschema adds to the cost of a value, worked out once.
#[derive(Clone, Copy)]
struct Facts {
    weight: usize,
    longest: usize,
    reads: Reads,
    key_patterns: usize,
    /// The weight on a mapping: jsonschema loops over every `patternProperties` pattern of one
    /// without members too. Time only: an error holds nothing of those loops.
    mapping_weight: usize,
    names: Names,
}

/// What looking up a member name among the `properties` of a subschema costs.
#[derive(Clone, Copy, Default)]
struct Names {
    /// Units of one lookup, none without `properties`.
    units: usize,
    /// The bytes of names a long member name can be compared with in full.
    compared_bytes: usize,
}

impl Names {
    fn of(properties: &Map<String, Json>) -> Self {
        if properties.is_empty() {
            return Self::default();
        }
        // Names that agree in length and both ends are compared whole, so the largest such group
        let mut groups: HashMap<(usize, &[u8], &[u8]), usize> = HashMap::new();
        for name in properties.keys().map(String::as_bytes) {
            let (Some(rest @ 1..), Some(head), Some(tail)) = (
                name.len().checked_sub(INLINE_NAME_BYTES),
                name.first_chunk::<8>(),
                name.last_chunk::<8>(),
            ) else {
                continue;
            };
            let bytes = groups.entry((name.len(), head, tail)).or_default();
            *bytes = bytes.saturating_add(rest);
        }
        Self {
            units: 1 + properties.len() / NAMES_PER_UNIT,
            compared_bytes: groups.into_values().max().unwrap_or_default(),
        }
    }
}

impl Facts {
    fn of(schema: &Json) -> Self {
        let object = schema.as_object();
        let weight = weight(schema);
        let patterns = object.and_then(|object| object.get("patternProperties")?.as_object());
        Self {
            weight,
            longest: longest_string(schema),
            reads: object.map_or_else(Reads::default, Reads::of),
            key_patterns: object.map_or(0, key_scans),
            mapping_weight: weight.saturating_add(patterns.map_or(0, Map::len)),
            names: object
                .and_then(|object| object.get("properties")?.as_object())
                .map_or_else(Names::default, Names::of),
        }
    }
}

/// The states of what an object holds.
struct Members {
    named: BTreeMap<Arc<str>, Transition>,
    other: Transition,
    keys: Option<Transition>,
}

/// Schemas that apply to what a value holds, each with the walks it passes on.
type Set<'r> = Vec<(Node<'r>, Affine)>;

/// The walk over the sets of schemas that apply to one value.
struct Walk<'r> {
    pass: Pass,
    seen: HashMap<Vec<usize>, StateId>,
    queue: VecDeque<(StateId, Vec<Node<'r>>)>,
    states: Vec<State>,
    spent: usize,
    /// Property names, shared by the states that name them.
    names: HashMap<&'r str, Arc<str>>,
    /// [`Facts`] of each subschema applied so far.
    facts: HashMap<usize, Facts>,
    /// [`Closure`] of each subschema scanned so far.
    closures: HashMap<usize, Closure>,
}

impl<'r> Walk<'r> {
    fn new(pass: Pass) -> Self {
        Self {
            pass,
            seen: HashMap::new(),
            queue: VecDeque::new(),
            states: vec![State::FREE],
            spent: 0,
            names: HashMap::new(),
            facts: HashMap::new(),
            closures: HashMap::new(),
        }
    }

    const fn charge(&mut self, amount: usize) -> Result<(), Refusal> {
        self.spent = self.spent.saturating_add(amount);
        if self.spent > MAX_WALK {
            return Err(Refusal::TooComplex);
        }
        Ok(())
    }

    /// The states reachable from `root`, the schema of a document.
    fn model(mut self, root: Node<'r>) -> Result<CostModel, Refusal> {
        let root = self.visit(vec![(root, Affine::ZERO)])?.state;
        while let Some((id, set)) = self.queue.pop_front() {
            let applied = self.applied(set)?;
            let members = self.members(&applied.entries)?;
            let items = self.items(&applied.entries)?;
            if let Some(state) = self.states.get_mut(id.0) {
                *state = State {
                    cost: applied.cost,
                    depth: applied.depth,
                    longest: applied.longest,
                    scalar: applied.scalar,
                    sequence: applied.sequence,
                    mapping: applied.mapping,
                    key_patterns: applied.key_patterns,
                    named: members.named,
                    other: members.other,
                    items,
                    keys: members.keys,
                };
            }
        }
        Ok(CostModel {
            states: self.states,
            root,
        })
    }

    /// The state of the values the schemas of `set` apply to, at the most walks any passes on.
    fn visit(&mut self, set: Set<'r>) -> Result<Transition, Refusal> {
        if set.is_empty() {
            return Ok(Transition::FREE);
        }
        self.charge(set.len())?;
        let walks = set
            .iter()
            .fold(Affine::ZERO, |most, &(_, walks)| most.max(walks));
        let mut key: Vec<usize> = set.iter().map(|(node, _)| node.id()).collect();
        key.sort_unstable();
        let state = match self.seen.entry(key) {
            Entry::Occupied(seen) => *seen.get(),
            Entry::Vacant(entry) => {
                let id = StateId(self.states.len());
                self.states.push(State::FREE);
                self.queue
                    .push_back((id, set.into_iter().map(|(node, _)| node).collect()));
                *entry.insert(id)
            }
        };
        Ok(Transition { state, walks })
    }

    /// The [`Closure`] of `node`, scanned once, at most [`MAX_APPLICATIONS`] schemas of it.
    fn closure(&mut self, node: &Node<'r>) -> Result<Closure, Refusal> {
        if let Some(&closure) = self.closures.get(&node.id()) {
            return Ok(closure);
        }
        let mut closure = Closure::default();
        let mut steps = vec![ClosureStep::Enter(node.clone())];
        let mut path = HashSet::new();
        let mut visited = 1;
        self.charge(1)?;
        while let Some(step) = steps.pop() {
            let current = match step {
                ClosureStep::Enter(current) => current,
                ClosureStep::Leave(id) => {
                    path.remove(&id);
                    continue;
                }
            };
            let Some(object) = current.object() else {
                continue;
            };
            let id = current.id();
            closure.branches |= object.contains_key("anyOf") || object.contains_key("oneOf");
            closure.nested |= id != node.id() && object.contains_key("unevaluatedProperties");
            if !path.insert(id) {
                closure.branches = true;
                continue;
            }
            steps.push(ClosureStep::Leave(id));
            for_each_in_place(&current, |child, edge| {
                match edge {
                    Edge::AllOf | Edge::Reference | Edge::Followed => closure.parts += 1,
                    Edge::Dependent => {
                        closure.parts += 1;
                        closure.conditions += 1;
                    }
                    Edge::If => {
                        closure.parts += 2;
                        closure.conditions += 2;
                    }
                    Edge::Branch | Edge::Not => {}
                }
                visited += 1;
                if visited > MAX_APPLICATIONS {
                    return Err(Refusal::TooComplex);
                }
                self.charge(1)?;
                steps.push(ClosureStep::Enter(child));
                Ok(())
            })?;
        }
        self.closures.insert(node.id(), closure);
        Ok(closure)
    }

    /// How `unevaluatedProperties` of `node` is evaluated.
    fn mapping_mode(&mut self, node: &Node<'r>) -> Result<Mode, Refusal> {
        if !node
            .object()
            .is_some_and(|object| object.contains_key("unevaluatedProperties"))
        {
            return Ok(Mode::Plain);
        }
        let closure = self.closure(node)?;
        Ok(if closure.nested {
            Mode::Marking
        } else if closure.branches || closure.parts > MAX_PARTS {
            Mode::Both
        } else {
            Mode::Flat
        })
    }

    /// The conditions an `if` of `node` in a contribution closure evaluates, its own included.
    fn verdict_parts(&mut self, node: &Node<'r>) -> Result<usize, Refusal> {
        let mut parts = 2_usize;
        for keyword in ["then", "else"] {
            if let Some(schema) = node.object().and_then(|object| object.get(keyword)) {
                let branch = node.child(schema)?;
                parts = parts.saturating_add(self.closure(&branch)?.conditions);
            }
        }
        Ok(parts)
    }

    /// Every schema object applied to a value that `set` applies to, the in-place ones included.
    fn applied(&mut self, set: Vec<Node<'r>>) -> Result<Applied<'r>, Refusal> {
        // Each with its place on the path of in-place applicators
        let mut pending: Vec<(usize, Rescanned<'r>)> = set
            .into_iter()
            .map(|node| {
                let root = Rescanned {
                    node,
                    scalar: Rescan::ROOT,
                    sequence: Rescan::ROOT,
                    mapping: Rescan::ROOT,
                };
                (1, root)
            })
            .collect();
        let pass = self.pass;
        let mut applied = Applied::default();
        let mut count = 0;
        while let Some((depth, entry)) = pending.pop() {
            count += 1;
            applied.depth = applied.depth.max(depth);
            let node = entry.node;
            let facts = *self
                .facts
                .entry(node.id())
                .or_insert_with(|| Facts::of(node.schema));
            self.charge(1)?;
            if let Some(object) = node.object() {
                for keyword in ["$dynamicRef", "$recursiveRef"] {
                    if object.contains_key(keyword) {
                        return Err(Refusal::Unsupported(keyword));
                    }
                }
            }
            let mapping_mode = self.mapping_mode(&node)?;
            let sequence_mode = match node.object() {
                Some(object) if object.contains_key("unevaluatedItems") => Mode::Marking,
                _ => Mode::Plain,
            };
            let mapping = entry.mapping.own(mapping_mode);
            let sequence = entry.sequence.own(sequence_mode);
            applied.cost = applied.cost.saturating_add(facts.weight);
            applied.longest = applied.longest.max(facts.longest);
            applied.scalar.add(facts.weight, &facts.reads, entry.scalar);
            applied.mapping.add_lookups(facts.names, mapping);
            applied
                .mapping
                .add(facts.mapping_weight, 0, facts.reads.mapping, mapping);
            applied.sequence.add(
                facts.weight,
                facts.reads.unique,
                facts.reads.sequence,
                sequence,
            );
            let keys = Affine::ONE.plus(mapping.walks).plus(mapping.marking);
            applied.key_patterns = applied.key_patterns.plus(keys.times(facts.key_patterns));
            let verdicts = if mapping.contributed()
                && node
                    .object()
                    .is_some_and(|object| object.contains_key("if"))
            {
                self.verdict_parts(&node)?
            } else {
                0
            };
            for_each_in_place(&node, |child, edge| {
                if count + pending.len() >= MAX_APPLICATIONS {
                    return Err(Refusal::TooComplex);
                }
                let parts = if mapping_mode.contributes() && edge.is_part() {
                    1 + self.closure(&child)?.conditions
                } else {
                    0
                };
                let below = Rescanned {
                    mapping: mapping.below(pass, mapping_mode, edge, parts, verdicts),
                    scalar: entry.scalar.below(pass, Mode::Plain, edge, 0, 0),
                    sequence: sequence.below(pass, sequence_mode, edge, 0, 0),
                    node: child,
                };
                pending.push((depth + 1, below));
                Ok(())
            })?;
            if node.object().is_some() {
                applied.entries.push(Rescanned {
                    node,
                    scalar: entry.scalar,
                    sequence,
                    mapping,
                });
            }
        }
        applied.cost = applied.cost.max(1);
        let scalar = &mut applied.scalar.applications;
        *scalar = scalar.max(Affine::ONCE);
        Ok(applied)
    }

    /// Queues what applies to the members of an object the schemas of `applied` apply to.
    fn members(&mut self, applied: &[Rescanned<'r>]) -> Result<Members, Refusal> {
        let mut named: BTreeMap<&str, Set<'r>> = BTreeMap::new();
        let mut defaults = Vec::new();
        // Apply to members whatever their names; `patternProperties` is assumed to match all
        let mut any = Vec::new();
        let mut other = Vec::new();
        let mut keys = Vec::new();
        for Rescanned { node, mapping, .. } in applied {
            let Some(object) = node.object() else {
                continue;
            };
            let walks = mapping.walks;
            if let Some(properties) = object.get("properties").and_then(Json::as_object) {
                for (name, schema) in properties {
                    self.charge(1)?;
                    named
                        .entry(name)
                        .or_default()
                        .push((node.child(schema)?, walks));
                }
            }
            if let Some(patterns) = object.get("patternProperties").and_then(Json::as_object) {
                for schema in patterns.values() {
                    any.push((node.child(schema)?, walks));
                }
            }
            if let Some(schema) = object.get("unevaluatedProperties") {
                any.push((node.child(schema)?, walks.plus(mapping.marking)));
            }
            if let Some(schema) = object.get("additionalProperties") {
                let additional = (node.child(schema)?, walks);
                other.push(additional.clone());
                defaults.push((object.get("properties"), additional));
            }
            if let Some(schema) = object.get("propertyNames") {
                keys.push((node.child(schema)?, walks));
            }
        }
        for (properties, additional) in &defaults {
            self.charge(named.len())?;
            for (name, set) in &mut named {
                if properties.and_then(|p| p.get(*name)).is_none() {
                    set.push(additional.clone());
                }
            }
        }
        let keys = if keys.is_empty() {
            None
        } else {
            Some(self.visit(keys)?)
        };
        let mut states = BTreeMap::new();
        for (name, mut set) in named {
            set.extend(any.iter().cloned());
            let state = self.visit(set)?;
            let name = self.names.entry(name).or_insert_with(|| name.into());
            states.insert(Arc::clone(name), state);
        }
        other.extend(any);
        Ok(Members {
            named: states,
            other: self.visit(other)?,
            keys,
        })
    }

    /// Queues what applies to the items of an array the schemas of `applied` apply to.
    fn items(&mut self, applied: &[Rescanned<'r>]) -> Result<Vec<Transition>, Refusal> {
        let mut tuples = Vec::new();
        let mut any = Vec::new();
        for Rescanned { node, sequence, .. } in applied {
            let Some(object) = node.object() else {
                continue;
            };
            let walks = sequence.walks;
            let child = |schema| Ok::<_, Refusal>((node.child(schema)?, walks));
            let items = object.get("items");
            // `prefixItems`, or the older `items` array with `additionalItems`
            let (prefix, rest) = items.and_then(Json::as_array).map_or_else(
                || (object.get("prefixItems").and_then(Json::as_array), items),
                |prefix| (Some(prefix), object.get("additionalItems")),
            );
            let rest = rest.map(child).transpose()?;
            let prefix = prefix
                .into_iter()
                .flatten()
                .map(child)
                .collect::<Result<Vec<_>, _>>()?;
            tuples.push((prefix, rest));
            for keyword in ["contains", "unevaluatedItems"] {
                if let Some(schema) = object.get(keyword) {
                    any.push((node.child(schema)?, walks.plus(sequence.marking)));
                }
            }
        }
        let longest = tuples
            .iter()
            .map(|(p, _)| p.len())
            .max()
            .unwrap_or_default();
        let mut states = Vec::new();
        // One past the longest tuple stands for every later item
        for index in 0..=longest {
            self.charge(tuples.len())?;
            let mut set: Set<'r> = tuples
                .iter()
                .filter_map(|(prefix, rest)| prefix.get(index).or(rest.as_ref()))
                .cloned()
                .collect();
            set.extend(any.iter().cloned());
            states.push(self.visit(set)?);
        }
        Ok(states)
    }
}

/// Refuses `schema`, the document at `uri`, if validating one value against it can cost too much,
/// and reports the cost of each state otherwise, with the files it walked. The files of `known`
/// are registered ahead, as for the validator; the others are read through `retriever`.
pub(super) fn check(
    schema: &Json,
    uri: &str,
    retriever: impl Retrieve + 'static,
    known: &[(String, Resource)],
) -> Result<(CostModels, Registry<'static>), Refusal> {
    let draft = Draft::default().detect(schema);
    let mut builder = Registry::new()
        .draft(draft)
        .retriever(std::sync::Arc::new(retriever) as std::sync::Arc<dyn Retrieve>)
        .add(uri, draft.create_resource(schema.clone()))
        .map_err(unresolved)?
        .skip_ignored_conditionals();
    for (served, resource) in known {
        builder = builder.add(served, resource.clone()).map_err(unresolved)?;
    }
    let registry = builder.prepare().map_err(unresolved)?;
    let base = referencing::uri::from_str(uri).map_err(unresolved)?;
    let (schema, resolver, draft) = registry
        .resolver(base)
        .lookup("")
        .map_err(unresolved)?
        .into_inner();
    let root = Node {
        schema,
        resolver,
        draft,
    };
    let models = CostModels {
        validity: Walk::new(Pass::Validity).model(root.clone())?,
        listing: Walk::new(Pass::Listing).model(root.clone())?,
        merges: merges::of(root)?,
    };
    Ok((models, registry))
}
