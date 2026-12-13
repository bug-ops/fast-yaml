//! Standard heap allocation backend for streaming formatter.
//!
//! This module provides the default backend implementation using standard
//! Rust collections (`Vec<T>`, `String`) for context tracking and anchor storage.

use std::fmt::Write as FmtWrite;

use super::formatter::StreamingFormatter;
use super::traits::{AnchorStoreOps, ContextStackOps, FormatterBackend};
use super::{Context, Formatted};
use crate::emitter::EmitterConfig;
use crate::error::EmitResult;
use crate::input::NormalizedInput;

/// Standard heap allocation backend.
///
/// Uses `Vec<Context>` for context stack and `Vec<String>` for anchor storage.
/// This is the default allocation strategy with no special feature requirements.
pub(super) struct StdBackend<const WEAVES: bool = true> {
    context_stack: Vec<Context>,
    anchor_names: Vec<String>,
}

impl<const WEAVES: bool> StdBackend<WEAVES> {
    /// Creates a new standard backend with pre-allocated capacity.
    ///
    /// # Arguments
    ///
    /// * `context_capacity` - Initial capacity for context stack (typical: 16)
    /// * `anchor_capacity` - Initial capacity for anchor storage (typical: 1-4)
    pub fn new(context_capacity: usize, anchor_capacity: usize) -> Self {
        let mut context_stack = Vec::with_capacity(context_capacity);
        context_stack.push(Context::Root);

        Self {
            context_stack,
            anchor_names: Vec::with_capacity(anchor_capacity),
        }
    }
}

// Implementation of ContextStackOps for Vec<Context>
#[expect(clippy::use_self, reason = "vec method names match trait names")]
impl ContextStackOps for Vec<Context> {
    #[inline]
    fn push(&mut self, ctx: Context) {
        Vec::push(self, ctx);
    }

    #[inline]
    fn pop(&mut self) -> Option<Context> {
        Vec::pop(self)
    }

    #[inline]
    fn last(&self) -> Option<&Context> {
        <[Context]>::last(self)
    }

    #[inline]
    fn last_mut(&mut self) -> Option<&mut Context> {
        <[Context]>::last_mut(self)
    }
}

// Implementation of AnchorStoreOps for Vec<String>
impl AnchorStoreOps for Vec<String> {
    fn ensure_capacity(&mut self, anchor_id: usize) {
        if self.len() <= anchor_id {
            self.resize(anchor_id + 1, String::new());
        }
    }

    fn get(&self, anchor_id: usize) -> Option<&str> {
        <[String]>::get(self, anchor_id)
            .filter(|s| !s.is_empty())
            .map(String::as_str)
    }

    fn set_name(&mut self, anchor_id: usize, name: &str) {
        if self[anchor_id].is_empty() {
            self[anchor_id].push_str(name);
        }
    }

    fn set_if_empty(&mut self, anchor_id: usize) -> &str {
        if self[anchor_id].is_empty() {
            // Generate name directly into storage (single allocation)
            let _ = write!(self[anchor_id], "anchor{anchor_id}");
        }
        &self[anchor_id]
    }
}

// Implementation of FormatterBackend for StdBackend
impl<const WEAVES: bool> FormatterBackend for StdBackend<WEAVES> {
    type ContextStack = Vec<Context>;
    type AnchorStore = Vec<String>;

    const WEAVES: bool = WEAVES;

    #[inline]
    fn context_stack(&self) -> &Self::ContextStack {
        &self.context_stack
    }

    #[inline]
    fn context_stack_mut(&mut self) -> &mut Self::ContextStack {
        &mut self.context_stack
    }

    #[inline]
    fn anchor_store(&self) -> &Self::AnchorStore {
        &self.anchor_names
    }

    #[inline]
    fn anchor_store_mut(&mut self) -> &mut Self::AnchorStore {
        &mut self.anchor_names
    }
}

/// Format YAML using streaming parser events with standard heap allocation.
///
/// This function bypasses DOM construction for better performance on large files.
/// It processes parser events directly, maintaining O(1) memory complexity
/// relative to the portion of the file being processed.
///
/// # Errors
///
/// Returns `EmitError::Parse` if the parser encounters invalid YAML,
/// `EmitError::DepthLimitExceeded` or `EmitError::AnchorLimitExceeded` if the
/// document exceeds the formatter's nesting or per-document anchor limits, and
/// `EmitError::TagLimitExceeded` if `%TAG` prefix expansion exceeds the tag budget.
///
/// # Examples
///
/// ```
/// use fast_yaml_core::streaming::format_streaming;
/// use fast_yaml_core::EmitterConfig;
///
/// let yaml = "key: value\nlist:\n  - item1\n  - item2\n";
/// let config = EmitterConfig::default();
/// let formatted = format_streaming(yaml, &config).unwrap();
/// assert!(formatted.contains("key:"));
/// ```
pub fn format_streaming(input: &str, config: &EmitterConfig) -> EmitResult<String> {
    format_normalized(&NormalizedInput::new(input)?, config)
}

/// [`format_streaming`] for an input that is already normalized.
pub fn format_normalized(
    input: &NormalizedInput<'_>,
    config: &EmitterConfig,
) -> EmitResult<String> {
    super::settle(input.as_str(), |text| {
        format_pass(&NormalizedInput::new(text)?, config)
    })
}

/// One formatting pass over `input`.
fn format_pass(input: &NormalizedInput<'_>, config: &EmitterConfig) -> EmitResult<Formatted> {
    let parser = input.scanner(config.parse_limits.max_scan_ahead);
    let input = input.as_str();

    // Output is typically 10-20% larger than input due to formatting
    let output_capacity = input.len() + (input.len() / 5);

    // Pre-allocate for typical nesting depth (16 levels handles 99% of cases)
    let context_capacity = 16;

    // Pre-allocate for a reasonable number of anchors (~4 anchors per KB)
    let anchor_capacity = input.len().min(1024) / 256;

    let backend = StdBackend::<true>::new(context_capacity, anchor_capacity.max(1));
    let mut formatter = StreamingFormatter::new(config, output_capacity, backend, input);

    let mut guard = super::format_guard(config.parse_limits);
    let mut merge_keys = crate::merge_check::MergeKeyValidator::default();
    for result in parser {
        let (event, span) = result?;
        guard
            .observe(&event, span)
            .map_err(super::tag_budget_error)?;
        merge_keys.observe(&event, span)?;
        formatter.format_event(event, span)?;
    }

    formatter.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_std_backend_creation() {
        let backend = StdBackend::<true>::new(16, 4);
        assert_eq!(backend.context_stack.len(), 1);
        assert_eq!(backend.context_stack[0], Context::Root);
        assert_eq!(backend.anchor_names.len(), 0);
    }

    #[test]
    fn test_context_stack_ops() {
        let mut stack = vec![Context::Root];

        // Test push
        stack.push(Context::Sequence);
        assert_eq!(stack.len(), 2);

        // Test last
        assert_eq!(stack.last(), Some(&Context::Sequence));

        // Test last_mut
        if let Some(last) = stack.last_mut() {
            *last = Context::MappingKey;
        }
        assert_eq!(stack.last(), Some(&Context::MappingKey));

        // Test pop
        assert_eq!(stack.pop(), Some(Context::MappingKey));
        assert_eq!(stack.len(), 1);
    }

    #[test]
    fn test_anchor_store_ops() {
        let mut store: Vec<String> = Vec::new();

        // Test ensure_capacity
        store.ensure_capacity(5);
        assert!(store.len() >= 6);

        // Test set_if_empty
        let name = store.set_if_empty(3);
        assert_eq!(name, "anchor3");

        // Test get
        assert_eq!(store.get(3), Some("anchor3"));
        assert_eq!(store.get(2), None); // Empty string
        assert_eq!(store.get(100), None); // Out of bounds

        // Test is_empty (from trait)
        assert!(store.get(2).is_none_or(str::is_empty));
        assert!(!store.get(3).is_none_or(str::is_empty));
        assert!(store.get(100).is_none_or(str::is_empty));
    }

    #[test]
    fn test_set_if_empty_idempotent() {
        let mut store: Vec<String> = Vec::new();
        store.ensure_capacity(5);

        // First call generates name
        let name1 = store.set_if_empty(2).to_string();
        assert_eq!(name1, "anchor2");

        // Second call returns same name
        let name2 = store.set_if_empty(2);
        assert_eq!(name2, "anchor2");
        assert_eq!(name1, name2);
    }

    #[test]
    fn test_formatter_backend_accessors() {
        let mut backend = StdBackend::<true>::new(16, 4);

        // Test context_stack accessors
        assert_eq!(backend.context_stack().len(), 1);
        backend.context_stack_mut().push(Context::Sequence);
        assert_eq!(backend.context_stack().len(), 2);

        // Test anchor_store accessors
        assert_eq!(backend.anchor_store().len(), 0);
        backend.anchor_store_mut().ensure_capacity(3);
        assert!(backend.anchor_store().len() >= 4);
    }

    #[test]
    fn test_format_streaming_strips_bom() {
        let out = format_streaming("\u{FEFF}# c\na: 1\n", &EmitterConfig::default()).unwrap();
        assert!(!out.contains('\u{FEFF}'));
        assert!(out.contains("a: 1"));
    }
}
