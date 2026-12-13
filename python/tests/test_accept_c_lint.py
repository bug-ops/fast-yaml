"""Acceptance tests for the diagnostic cap (#804)."""

from __future__ import annotations

import pytest

from fast_yaml.lint import LintConfig, Linter, lint

NOISY = "".join(f"k{i}:   v  \n" for i in range(5000))


def test_lint_caps_diagnostics_by_default() -> None:
    assert len(lint(NOISY)) == 10_001


def test_lint_max_diagnostics_keeps_the_first_n() -> None:
    uncapped = lint(NOISY, LintConfig(max_diagnostics=100_000))
    capped = Linter(LintConfig().with_max_diagnostics(5)).lint(NOISY)
    assert len(capped) == 6
    assert [(d.code, d.span.start.offset) for d in capped[:5]] == [
        (d.code, d.span.start.offset) for d in uncapped[:5]
    ]


def test_lint_config_rejects_a_zero_cap() -> None:
    with pytest.raises(ValueError, match="max_diagnostics"):
        LintConfig(max_diagnostics=0)
