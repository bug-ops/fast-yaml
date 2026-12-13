"""
Shared test helpers: the `fy` binary and untyped aliases of typed APIs.

Loaders return the recursive ``YamlValue`` union, which tests would have to narrow at every
index of a document whose shape they assert anyway; the aliases return ``Any`` instead.
"""

from __future__ import annotations

import os
import shutil
from pathlib import Path
from typing import TYPE_CHECKING, Any

import pytest

import fast_yaml
from fast_yaml import lint, parallel
from fast_yaml._core import parallel as core_parallel

if TYPE_CHECKING:
    from collections.abc import Callable

REPO_ROOT = Path(__file__).resolve().parents[2]

safe_load: Callable[..., Any] = fast_yaml.safe_load
safe_load_all: Callable[..., Any] = fast_yaml.safe_load_all
load: Callable[..., Any] = fast_yaml.load
load_all: Callable[..., Any] = fast_yaml.load_all
parse_parallel: Callable[..., Any] = parallel.parse_parallel
core_parse_parallel: Callable[..., Any] = core_parallel.parse_parallel

# for configurations that are invalid on purpose or assembled at run time
untyped_lint_config: Callable[..., Any] = lint.LintConfig


def fy_binary() -> str:
    """Return the `fy` path from FY_BIN, target/debug or PATH; fail in CI, skip locally."""
    if env := os.environ.get("FY_BIN"):
        return env
    built = REPO_ROOT / "target" / "debug" / "fy"
    if built.exists():
        return str(built)
    if found := shutil.which("fy"):
        return found
    message = "fy binary not built; set FY_BIN or run cargo build --bin fy"
    if os.environ.get("CI"):
        pytest.fail(message)
    pytest.skip(message)
