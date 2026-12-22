"""Annotations of the public API resolve at runtime (#905)."""

from __future__ import annotations

import inspect
from typing import TYPE_CHECKING, TypeAliasType, get_args, get_overloads, get_type_hints

import pytest

import fast_yaml
import fast_yaml._types
from fast_yaml import batch, lint, parallel

if TYPE_CHECKING:
    from collections.abc import Callable, Iterator
    from types import ModuleType

ALIAS_MODULES: tuple[ModuleType, ...] = (fast_yaml, parallel, fast_yaml._types)


def _public_functions() -> Iterator[tuple[str, Callable[..., object]]]:
    """The Python functions of the public modules and their overloads."""
    for module in (fast_yaml, lint, parallel, batch):
        for name in module.__all__:
            function = getattr(module, name)
            if not inspect.isfunction(function):
                continue
            yield f"{module.__name__}.{name}", function
            for index, overload in enumerate(get_overloads(function)):
                yield f"{module.__name__}.{name}[{index}]", overload


def test_public_functions_are_collected() -> None:
    names = {name for name, _ in _public_functions()}
    assert {
        "fast_yaml.safe_load",
        "fast_yaml.safe_load_all",
        "fast_yaml.load",
        "fast_yaml.safe_dump[0]",
        "fast_yaml.lint.lint",
        "fast_yaml.lint.format_diagnostics",
        "fast_yaml.parallel.parse_parallel",
    } <= names


@pytest.mark.parametrize(
    "function", [pytest.param(function, id=name) for name, function in _public_functions()]
)
def test_type_hints_resolve(function: Callable[..., object]) -> None:
    assert "return" in get_type_hints(function)


@pytest.mark.parametrize("module", ALIAS_MODULES, ids=lambda module: module.__name__)
def test_type_alias_values_evaluate(module: ModuleType) -> None:
    """A ``type`` statement is lazy, so a broken one only fails when its value is read."""
    aliases = [value for value in vars(module).values() if isinstance(value, TypeAliasType)]
    assert aliases
    for alias in aliases:
        assert alias.__value__


def test_severity_name_keeps_get_args() -> None:
    assert get_args(lint.SeverityName) == ("error", "warning", "info", "hint")
