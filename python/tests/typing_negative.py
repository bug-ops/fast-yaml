"""
Code that mypy must reject, never executed.

Every line carries the ignore of the error it must raise; ``warn_unused_ignores`` turns a
line that stops failing into an error of the ``lint:python`` task.
"""

from __future__ import annotations

from fast_yaml.lint import LintConfig, format_diagnostics

LintConfig(rules={"line-lenght": {"max": 120}})  # type: ignore[arg-type]
LintConfig(rules={"line-length": {"mxa": 120}})  # type: ignore[arg-type]
LintConfig(rules={"line-length": {"max": "120"}})  # type: ignore[arg-type]
LintConfig(rules={"schema": "error"})  # type: ignore[arg-type]
LintConfig().with_disabled_rule("line-lenght")  # type: ignore[arg-type]
format_diagnostics([], format="yaml")  # type: ignore[arg-type]
