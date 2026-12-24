//! A static bound on the memory the patterns of a confined schema take to compile and to match.
//!
//! Each `pattern` and each `patternProperties` key compiles eagerly, and the matcher keeps caches
//! for as long as the validator lives. Both are measured on the engine's own parse of the pattern,
//! after the ECMA 262 translation `jsonschema` applies, not guessed from the source text:
//!
//! - the compiled expression, from the NFA the engine builds;
//! - a dense DFA of the pattern, under [`DFA_BYTES`]. A pattern that needs a larger one, such as
//!   `[ab]*a[ab]{20}c` or an unanchored `[a-z]{3000}x`, would thrash the lazy DFA of the matcher, which then runs on a far slower
//!   path, so it is refused. Every other pattern's lazy DFA fits its cache, which also bounds the
//!   memory the matcher keeps for it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use regex_automata::dfa::{dense, onepass};
use regex_automata::nfa::thompson;
use serde_json::Value as Json;

use crate::echo::{MESSAGE_LIMIT, echo};

/// Most bytes the compiled patterns of one confined schema, the files it references included, may
/// be estimated to hold.
pub(super) const MAX_COMPILED_BYTES: usize = 512 << 20;
/// Compiled size of one pattern of a confined schema.
pub(super) const ENGINE_BYTES: usize = 1 << 20;
/// Lazy DFA cache of one pattern, four times the dense DFA a pattern may need, so that the
/// states of any search fit it.
pub(super) const CACHE_BYTES: usize = 4 * DFA_BYTES;
/// The matcher's default limit of the one-pass DFA it builds.
const ONE_PASS_BYTES: usize = 1 << 20;
/// Most bytes of the dense DFA of one pattern.
const DFA_BYTES: usize = 256 << 10;
/// The validator node of a pattern and the engine's fixed buffers.
const PATTERN_BYTES: usize = 8192;
/// The matcher holds, beside the NFA, the strategies built from it (one-pass, backtracker,
/// simulation), a fixed few KB for a small pattern. The NFA is held again by the search caches,
/// and the lazy DFA of a search holds each state of the dense one with the set of NFA states it
/// stands for, which is about as much again. Measured on the heap of whole schemas by the tests
/// of `budget_tests`.
const STRATEGY_BYTES: usize = 8192;
const NFA_COPIES: usize = 2;
const DFA_COPIES: usize = 4;

/// Least times one byte costs more when a search of a pattern with a Unicode word boundary leaves
/// the DFA: it quits on any byte outside ASCII, and the search starts again on the NFA
/// simulation, which runs at a few MB/s where a DFA runs at hundreds. Its time per byte grows
/// with the states of the NFA, so a larger NFA weighs one per state.
const NFA_SEARCH_WEIGHT: usize = 64;

/// Why a pattern is not accepted.
#[derive(Clone, Copy)]
enum Refusal {
    /// The matcher could not search it at a bounded rate.
    TooComplex,
}

/// What the validator compiles a part of a pattern into.
enum Form {
    /// A count of characters over one class, or a translation the engine does not read: no
    /// engine holds it, and a search takes a step per character.
    Counted,
    /// The text the engine is given, which the validator may have shortened.
    Engine(String),
}

/// What `jsonschema` makes of `part`, as its own `compile` does for an ECMA 262 pattern.
fn form(part: &str) -> Form {
    let Ok(translated) = jsonschema_regex::to_rust_regex(part) else {
        return Form::Counted;
    };
    match jsonschema_regex::search_form(part, &translated) {
        Some(jsonschema_regex::Search::RepeatedClass(_)) => Form::Counted,
        Some(jsonschema_regex::Search::Collapsed(collapsed)) => Form::Engine(collapsed),
        None => Form::Engine(translated.into_owned()),
    }
}

/// What one part of a pattern comes to: bytes held, and the weight of a byte it scans.
#[derive(Clone, Copy)]
struct Analysis {
    bytes: Result<usize, Refusal>,
    scan: usize,
}

impl Analysis {
    const COUNTED: Self = Self {
        bytes: Ok(PATTERN_BYTES),
        scan: 1,
    };
}

/// Most bytes of pattern text remembered; the analysis is a pure function of the text, so
/// forgetting is safe.
const MEMO_BYTES: usize = 16 << 20;

#[derive(Default)]
struct Memo {
    known: HashMap<Box<str>, Analysis>,
    key_bytes: usize,
}

fn memo() -> &'static Mutex<Memo> {
    static MEMO: LazyLock<Mutex<Memo>> = LazyLock::new(Mutex::default);
    &MEMO
}

/// The [`Analysis`] of `part`, built once however often it is asked for: the loader charges the
/// bytes of a pattern and the cost model its scan weight, from the same engine parse.
fn analyze(part: &str) -> Analysis {
    if let Some(known) = memo()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .known
        .get(part)
    {
        return *known;
    }
    let analysis = analyze_uncached(part);
    let mut memo = memo().lock().unwrap_or_else(PoisonError::into_inner);
    if memo.key_bytes.saturating_add(part.len()) > MEMO_BYTES {
        memo.known.clear();
        memo.key_bytes = 0;
    }
    if part.len() <= MEMO_BYTES && memo.known.insert(part.into(), analysis).is_none() {
        memo.key_bytes += part.len();
    }
    analysis
}

fn analyze_uncached(part: &str) -> Analysis {
    let Form::Engine(text) = form(part) else {
        return Analysis::COUNTED;
    };
    let config = thompson::Config::new().nfa_size_limit(Some(ENGINE_BYTES));
    let Ok(nfa) = thompson::Compiler::new().configure(config).build(&text) else {
        return Analysis::COUNTED;
    };
    // The DFA quits on any byte outside ASCII at a Unicode word boundary, and the search then
    // runs on the NFA simulation
    let word_boundary = nfa.look_set_any().contains_word_unicode();
    let scan = if word_boundary {
        NFA_SEARCH_WEIGHT.max(nfa.states().len())
    } else {
        1
    };
    let config = dense::Config::new()
        .unicode_word_boundary(true)
        .dfa_size_limit(Some(DFA_BYTES))
        .determinize_size_limit(Some(DFA_BYTES));
    // A pattern anchored at a Unicode word boundary is also searched by a one-pass DFA, which the
    // dense one, quitting outside ASCII, says nothing about
    let one_pass = if word_boundary {
        let config = onepass::Config::new().size_limit(Some(ONE_PASS_BYTES));
        let built = onepass::Builder::new()
            .configure(config)
            .build_from_nfa(nfa.clone());
        built.map_or(0, |dfa| dfa.memory_usage())
    } else {
        0
    };
    let bytes = dense::Builder::new()
        .configure(config)
        .build_from_nfa(&nfa)
        .map_err(|_| Refusal::TooComplex)
        .map(|dfa| {
            PATTERN_BYTES
                .saturating_add(STRATEGY_BYTES)
                .saturating_add(NFA_COPIES.saturating_mul(nfa.memory_usage()))
                .saturating_add(DFA_COPIES.saturating_mul(dfa.memory_usage()))
                .saturating_add(one_pass)
        });
    Analysis { bytes, scan }
}

/// Estimated bytes the compiled `part` and its searches hold. A part that the engine does not
/// build is one the validator will not either, so it costs what the validator node does.
fn part_bytes(part: &str) -> Result<usize, Refusal> {
    analyze(part).bytes
}

/// Estimated bytes the compiled `pattern` and its searches hold, or why it is refused.
///
/// A pattern of the shape `^(?=X)Y` is compiled by the validator in parts, as here.
fn pattern_bytes(pattern: &str) -> Result<usize, Refusal> {
    jsonschema_regex::split_leading_lookaheads(pattern).map_or_else(
        || part_bytes(pattern),
        |parts| {
            parts.iter().try_fold(0_usize, |sum, part| {
                part_bytes(part).map(|bytes| sum.saturating_add(bytes))
            })
        },
    )
}

/// How many times one byte of a string is charged for a scan by `pattern`: the sum over the parts
/// the validator makes of it, each by the speed of its search. A pattern that [`PatternBudget`]
/// refuses is charged as a single scan.
pub(super) fn scan_weight(pattern: &str) -> usize {
    let part = |part: &str| analyze(part).scan;
    jsonschema_regex::split_leading_lookaheads(pattern).map_or_else(
        || part(pattern),
        |parts| parts.iter().map(|p| part(p)).fold(0, usize::saturating_add),
    )
}

/// Every `pattern` and `patternProperties` key held anywhere in `schema`, which errs on the side
/// of counting a value that only looks like one.
fn sources(schema: &Json) -> Vec<&str> {
    let mut pending = vec![schema];
    let mut sources = Vec::new();
    while let Some(value) = pending.pop() {
        match value {
            Json::Array(items) => pending.extend(items),
            Json::Object(members) => {
                for (keyword, value) in members {
                    match (keyword.as_str(), value) {
                        ("pattern", Json::String(source)) => sources.push(source.as_str()),
                        ("patternProperties", Json::Object(patterns)) => {
                            sources.extend(patterns.keys().map(String::as_str));
                        }
                        _ => {}
                    }
                    pending.push(value);
                }
            }
            _ => {}
        }
    }
    sources
}

/// The patterns charged so far to one schema and the files it references, shared by the loads.
#[derive(Debug, Clone)]
pub(super) struct PatternBudget {
    limit: usize,
    spent: Arc<AtomicUsize>,
    refused: Arc<Mutex<Option<String>>>,
}

impl Default for PatternBudget {
    fn default() -> Self {
        Self::with_limit(MAX_COMPILED_BYTES)
    }
}

impl PatternBudget {
    /// A budget of `limit` estimated bytes; the loader's is [`MAX_COMPILED_BYTES`].
    pub(super) fn with_limit(limit: usize) -> Self {
        Self {
            limit,
            spent: Arc::default(),
            refused: Arc::default(),
        }
    }

    /// A budget of the same limit with nothing spent.
    pub(super) fn fresh(&self) -> Self {
        Self::with_limit(self.limit)
    }

    /// Charges the patterns of `schema`, stopping at the first the budget cannot take, and
    /// returns their bytes, to [`Self::spend`] again for another copy of it.
    ///
    /// # Errors
    ///
    /// Returns what is refused, and keeps it for [`Self::refusal`].
    pub(super) fn charge(&self, schema: &Json) -> Result<usize, String> {
        let mut known: HashMap<&str, usize> = HashMap::new();
        let mut total = 0_usize;
        for source in sources(schema) {
            let bytes = match known.get(source) {
                Some(&bytes) => bytes,
                None => match pattern_bytes(source) {
                    Ok(bytes) => *known.entry(source).or_insert(bytes),
                    Err(Refusal::TooComplex) => {
                        return Err(self.refuse(format!(
                            "pattern '{}' cannot be searched at a bounded rate: its state machine needs \
                             more than {DFA_BYTES} bytes or cannot be built",
                            echo(source, MESSAGE_LIMIT)
                        )));
                    }
                },
            };
            self.spend(bytes)?;
            total = total.saturating_add(bytes);
        }
        Ok(total)
    }

    /// Takes `bytes` of compiled patterns out of the budget.
    ///
    /// # Errors
    ///
    /// Returns what is refused, and keeps it for [`Self::refusal`].
    pub(super) fn spend(&self, bytes: usize) -> Result<(), String> {
        let before = self
            .spent
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |spent| {
                Some(spent.saturating_add(bytes))
            })
            .unwrap_or(usize::MAX);
        if before.saturating_add(bytes) > self.limit {
            return Err(self.refuse(format!(
                "its patterns would need more than {} bytes to compile and match",
                self.limit
            )));
        }
        Ok(())
    }

    fn refuse(&self, reason: String) -> String {
        self.refused
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_with(|| reason.clone());
        reason
    }

    /// What a charge refused first, if any.
    pub(super) fn refusal(&self) -> Option<String> {
        self.refused
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(pattern: &str) -> usize {
        pattern_bytes(pattern).unwrap_or_else(|_| panic!("{pattern} is refused"))
    }

    #[test]
    fn a_pattern_is_measured_by_the_engines_own_parse() {
        // A Rust class would end at the first `]`
        assert_eq!(bytes("^[[][a-z]{200}0$"), bytes("^[x][a-z]{200}0$"));
        assert!(bytes("^[[][a-z]{200}0$") > bytes("^abc$") + 5_000);
        assert!(pattern_bytes("[[][a-z]{3000}0").is_err());
        assert!(bytes("^[a-z]{3000}0$") > 10 * bytes("^abc$"));
        assert!(bytes("(?i)^abc{200}0$") > bytes("^abc{200}0$"));
        assert!(bytes("^(?=a)[a-z]{3000}x$") > bytes("^[a-z]{3000}x$"));
        // A pattern the engine does not build costs the validator node alone
        assert_eq!(bytes("(unclosed"), PATTERN_BYTES);
    }

    #[test]
    fn a_pattern_without_a_bounded_state_machine_is_refused() {
        for pattern in [
            "[ab]*a[ab]{20}c",
            "[a-z]{3000}x",
            "(a{100}){100}",
            r"[ab]*a[ab]{20}c\b",
            r"\B[ab]*a[ab]{20}c",
            "(?m)^[ab]*a[ab]{20}c$",
        ] {
            assert!(pattern_bytes(pattern).is_err(), "{pattern}");
        }
        assert!(pattern_bytes("^[ab]*a[ab]{3}c$").is_ok());
    }

    #[test]
    fn the_patterns_of_real_schemas_are_accepted() {
        for pattern in [
            "^.{1,255}$",
            "^.{1,256}$",
            r"^\S{1,255}$",
            "^.{0,1024}$",
            "^[^/]{1,1024}$",
            r"^\p{L}+$",
            r"^[\p{L} ]+$",
            r"^\p{Lu}\w*$",
            r"^[\w.-]+@[\w.-]+$",
            r"^\d{4}-\d{2}-\d{2}$",
            r"^[^\s]+$",
            r".*foo",
            r"\bfoo\b",
            r"^\w+\b$",
            r"^[\p{L}]+\b",
            r"(?-u:\b)a",
            r"(?m)^a$",
            r"\Aab\z",
            "^(?=.*[a-z])(?=.*\\d)[a-zA-Z\\d]{8,}$",
        ] {
            assert!(bytes(pattern) < 2 << 20, "{pattern}");
        }
    }

    #[test]
    fn a_search_that_can_leave_the_dfa_is_charged_for_the_nfa() {
        for pattern in [r"\bfoo\b", r"^\w+\b$", r"\Bx\B", r"(?i)\bfoo\b"] {
            assert!(pattern_bytes(pattern).is_ok(), "{pattern}");
            assert_eq!(scan_weight(pattern), NFA_SEARCH_WEIGHT, "{pattern}");
        }
        assert_eq!(scan_weight(r"(?-u:\b)foo"), 1);
        assert_eq!(scan_weight("^[a-z]+$"), 1);
        // Each part of `^(?=X)Y` scans the string
        assert_eq!(scan_weight("^(?=[a-z])(?=.*b)[a-z]+$"), 3);
    }

    #[test]
    fn the_weight_of_a_word_boundary_grows_with_the_states() {
        assert!(pattern_bytes(r"^[\p{L}]+\b").is_ok());
        assert!(scan_weight(r"^[\p{L}]+\b") > NFA_SEARCH_WEIGHT);
        let weights: Vec<usize> = [1, 8, 16, 32, 64]
            .into_iter()
            .map(|most| scan_weight(&format!(r"\b(?:a |b ){{1,{most}}}0")))
            .collect();
        assert!(weights.is_sorted(), "{weights:?}");
        assert!(weights[4] > weights[0], "{weights:?}");

        // Accepted whatever the size of its NFA, and charged a unit per state
        let large = r"\b(?:a |b ){1,200}0|Q0";
        assert!(pattern_bytes(large).is_ok());
        let Form::Engine(text) = form(large) else {
            panic!("{large} is not searched by the engine");
        };
        let states = thompson::Compiler::new()
            .build(&text)
            .unwrap()
            .states()
            .len();
        assert!(states > NFA_SEARCH_WEIGHT);
        assert!(scan_weight(large) >= states);
    }

    #[test]
    fn a_length_pattern_is_accepted_whatever_the_length() {
        for class in [".", r"\S", "[^/]", r"\w", r"\p{L}"] {
            for length in [1, 50, 200, 255, 256, 300, 1000, 1024, 5000, 100_000] {
                for pattern in [
                    format!("^{class}{{1,{length}}}$"),
                    format!("^{class}{{0,{length}}}$"),
                    format!("^{class}{{{length}}}$"),
                ] {
                    assert!(pattern_bytes(&pattern).is_ok(), "{pattern}");
                    assert_eq!(scan_weight(&pattern), 1, "{pattern}");
                }
            }
        }
    }

    #[test]
    fn the_budget_is_shared_by_every_charge() {
        let budget = PatternBudget::default();
        let one = serde_json::json!({"pattern": "^a$"});
        assert!(budget.charge(&one).is_ok());
        assert_eq!(budget.refusal(), None);
        let heavy: serde_json::Map<String, Json> = (0..2_000)
            .map(|i| (format!("^[a-z]{{3000}}{i}$"), serde_json::json!({})))
            .collect();
        let reason = budget
            .charge(&serde_json::json!({"patternProperties": heavy}))
            .unwrap_err();
        assert!(reason.contains("to compile"), "{reason}");
        assert_eq!(budget.refusal(), Some(reason));
        assert!(budget.charge(&one).is_err());
    }

    #[test]
    fn a_pattern_is_found_wherever_it_is_held() {
        let schema = serde_json::json!({
            "properties": {"a": {"pattern": "x"}, "pattern": {"type": "string"}},
            "allOf": [{"patternProperties": {"y": {}, "z": {}}}],
            "enum": [{"pattern": "w"}]
        });
        let mut found = sources(&schema);
        found.sort_unstable();
        assert_eq!(found, ["w", "x", "y", "z"]);
    }
}
