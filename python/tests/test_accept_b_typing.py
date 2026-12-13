"""Acceptance tests for the typed public API (#785) and typed lint rules (#786)."""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

import pytest

pytest.importorskip("mypy")

PACKAGE_ROOT = Path(__file__).resolve().parents[1]

REJECTED = {
    "misspelled-rule": 'LintConfig(rules={"line-lenght": {"max": 120}})',
    "misspelled-option": 'LintConfig(rules={"line-length": {"mxa": 120}})',
    "wrong-option-type": 'LintConfig(rules={"line-length": {"max": "120"}})',
    "schema-rule": 'LintConfig(rules={"schema": "error"})',
    "unknown-format": 'format_diagnostics([], format="yaml")',
    "unknown-rule-code": 'LintConfig().with_disabled_rule("line-lenght")',
    "loader-result-is-not-any": 'safe_load("a: 1").anything()',
}


@pytest.mark.parametrize("statement", [pytest.param(v, id=k) for k, v in REJECTED.items()])
def test_mypy_rejects(tmp_path: Path, statement: str) -> None:
    """Line 3 is a valid config that must pass; only line 4 may be reported."""
    snippet = tmp_path / "snippet.py"
    snippet.write_text(
        "from fast_yaml import safe_load\n"
        "from fast_yaml.lint import LintConfig, format_diagnostics\n"
        'LintConfig(rules={"line-length": {"max": 120}})\n'
        f"{statement}\n"
    )
    result = subprocess.run(  # noqa: S603  # fixed argv running mypy on a generated file
        [sys.executable, "-m", "mypy", "--strict", "--cache-dir", str(tmp_path), str(snippet)],
        cwd=PACKAGE_ROOT,
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode == 1, result.stdout
    assert "snippet.py:4" in result.stdout, result.stdout
    assert "snippet.py:3" not in result.stdout, result.stdout
