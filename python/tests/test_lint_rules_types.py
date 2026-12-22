"""``RulesConfig`` must not drift from the rule registry of the linter (#786)."""

from __future__ import annotations

import re
from pathlib import Path
from typing import TYPE_CHECKING, TypeAliasType, get_args, get_type_hints, is_typeddict

import pytest

from fast_yaml._types import RuleName, RulesConfig
from fast_yaml.lint import LintConfig

if TYPE_CHECKING:
    from collections.abc import Iterator

RULES_RS = Path(__file__).resolve().parents[2] / "crates/fast-yaml-linter/src/config/rules.rs"
COMMON_KEYS = frozenset({"enabled", "severity", "level", "ignore", "ignore-from-file"})


def _registry_codes() -> list[str]:
    source = RULES_RS.read_text(encoding="utf-8")
    block = source.split("\nbuiltin_rules! {", 1)[1].split("\n}", 1)[0]
    return re.findall(r'^\s*\(\w+, \w+, "([a-z-]+)"', block, re.MULTILINE)


def _yamllint_names() -> list[str]:
    source = RULES_RS.read_text(encoding="utf-8")
    block = source.split("const YAMLLINT_NAMES", 1)[1].split("];", 1)[0]
    return re.findall(r'\("([a-z-]+)"', block)


def _option_keys(rule: str) -> Iterator[str]:
    """The option keys ``RulesConfig`` declares for ``rule``."""
    hint = get_type_hints(RulesConfig)[rule]
    if isinstance(hint, TypeAliasType):
        hint = hint.__value__
    entries = [arg for arg in get_args(hint) if is_typeddict(arg)]
    assert len(entries) == 1, rule
    yield from set(get_type_hints(entries[0])) - COMMON_KEYS


def test_registry_is_parsed() -> None:
    assert len(_registry_codes()) > 20
    assert len(_yamllint_names()) == 3


def test_rules_config_covers_every_rule_and_alias() -> None:
    expected = set(_registry_codes()) | set(_yamllint_names())
    assert set(get_type_hints(RulesConfig)) == expected
    assert set(get_args(RuleName)) == expected


@pytest.mark.parametrize("rule", _registry_codes())
def test_option_keys_match_the_linter(rule: str) -> None:
    """The error of an unknown option lists every option the linter accepts."""
    with pytest.raises(ValueError, match="unknown") as error:
        LintConfig(rules={rule: {"no-such-option": 1}})  # type: ignore[arg-type]  # deliberately unknown key
    after = str(error.value).split("unknown field `no-such-option`", 1)[1]
    listed = after.split("(also accepted", 1)[0]
    assert set(re.findall(r"`([a-z-]+)`", listed)) == set(_option_keys(rule))
