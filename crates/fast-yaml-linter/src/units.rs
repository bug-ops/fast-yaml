//! The lint unit budget of one source: a weighted count of what a lint keeps in memory.

use crate::config::MaxLintNodes;
use crate::linter::LintError;

const COMMENT_UNITS: usize = 2;

/// Units of one source: one per line, one per parser event, two per comment.
pub struct UnitBudget {
    max: MaxLintNodes,
    remaining: usize,
}

impl UnitBudget {
    /// Charges the lines of `source`, counted before anything is allocated per line.
    pub fn new(source: &str, max: MaxLintNodes) -> Result<Self, LintError> {
        let mut budget = Self {
            max,
            remaining: max.get(),
        };
        budget.charge(line_count(source))?;
        Ok(budget)
    }

    pub const fn remaining(&self) -> usize {
        self.remaining
    }

    /// Whether `events` more events would fit, without charging them.
    pub const fn check_events(&self, events: usize) -> Result<(), LintError> {
        if events > self.remaining {
            return Err(LintError::TooManyNodes { max: self.max });
        }
        Ok(())
    }

    pub fn charge_events(&mut self, events: usize) -> Result<(), LintError> {
        self.charge(events)
    }

    pub fn charge_comments(&mut self, comments: usize) -> Result<(), LintError> {
        self.charge(comments.saturating_mul(COMMENT_UNITS))
    }

    fn charge(&mut self, units: usize) -> Result<(), LintError> {
        self.remaining = self
            .remaining
            .checked_sub(units)
            .ok_or(LintError::TooManyNodes { max: self.max })?;
        Ok(())
    }
}

/// Lines of `source`, ended by `\n`, `\r\n` or a lone `\r`.
fn line_count(source: &str) -> usize {
    let mut lines = 0;
    let mut after_return = false;
    for byte in source.bytes() {
        lines += usize::from(byte == b'\r' || (byte == b'\n' && !after_return));
        after_return = byte == b'\r';
    }
    let unterminated = !source.is_empty() && !source.ends_with(['\n', '\r']);
    lines + usize::from(unterminated)
}
