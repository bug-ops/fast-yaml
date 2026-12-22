"""
YAML linting with rich diagnostics.

This module provides comprehensive YAML validation with detailed error
reporting, source context, and suggested fixes.

Example:
    >>> import fast_yaml.lint as yaml_lint
    >>> diagnostics = yaml_lint.lint("key: value\\nkey: duplicate")
    >>> for d in diagnostics:
    ...     print(f"{d.severity.as_str()}: {d.message}")
    error: duplicate key 'key' found
"""

from __future__ import annotations

import os  # noqa: TC003  # resolved at runtime by typing.get_type_hints
from typing import Literal

from ._core import lint as _lint_module
from ._types import RuleName, RulesConfig, SeverityName

# Re-export from the submodule
ContextLine = _lint_module.ContextLine
Diagnostic = _lint_module.Diagnostic
DiagnosticContext = _lint_module.DiagnosticContext
JsonFormatter = _lint_module.JsonFormatter
LintConfig = _lint_module.LintConfig
Linter = _lint_module.Linter
Location = _lint_module.Location
Severity = _lint_module.Severity
Span = _lint_module.Span
Suggestion = _lint_module.Suggestion
TextFormatter = _lint_module.TextFormatter
_format_diagnostics = _lint_module.format_diagnostics
_lint = _lint_module.lint

__all__ = [
    "ContextLine",
    "Diagnostic",
    "DiagnosticContext",
    "JsonFormatter",
    "LintConfig",
    "Linter",
    "Location",
    "RuleName",
    "RulesConfig",
    "Severity",
    "SeverityName",
    "Span",
    "Suggestion",
    "TextFormatter",
    "format_diagnostics",
    "lint",
]


def lint(
    source: str,
    config: LintConfig | None = None,
    *,
    path: str | os.PathLike[str] | None = None,
) -> list[Diagnostic]:
    """
    Lint YAML source code.

    Validates YAML syntax, structure, and style according to configurable
    rules. Returns a list of diagnostics with precise locations and context.

    Args:
        source: YAML source code as string
        config: Optional linter configuration
        path: Path of the file the source comes from. Rules whose ``ignore``
            patterns match it are skipped; omit it for standard input

    Returns:
        List of diagnostics sorted by location

    Raises:
        ValueError: If YAML is completely unparseable, the source exceeds
            the configured ``max_input_bytes`` (default 100 MiB), or the
            directory of ``path`` does not exist

    Example:
        >>> import fast_yaml.lint as yaml_lint
        >>> source = "key: value\\nkey: duplicate"
        >>> diagnostics = yaml_lint.lint(source)
        >>> for d in diagnostics:
        ...     print(f"{d.severity.as_str()}: {d.message}")
        error: duplicate key 'key' found
    """
    return _lint(source, config, path=path)


def format_diagnostics(
    diagnostics: list[Diagnostic],
    format: Literal["text", "json"] = "text",
    *,
    use_colors: bool = True,
) -> str:
    """
    Format diagnostics to string.

    Args:
        diagnostics: List of diagnostics to format
        format: Output format ("text" or "json")
        use_colors: Use ANSI colors for text format

    Returns:
        Formatted diagnostic output

    Example:
        >>> output = format_diagnostics(diagnostics, format="text")
        >>> print(output)
        Error: duplicate key 'key' found
          --> input.yaml:2:1
           |
         1 | key: value
         2 | key: duplicate
           | ^^^ duplicate key
    """
    return _format_diagnostics(diagnostics, format, use_colors=use_colors)
