"""Holdout acceptance tests: documents above the replay window load like ``safe_load`` (#889)."""

from __future__ import annotations

from typing import TYPE_CHECKING

import pytest

import fast_yaml as fy
from fast_yaml import parallel

if TYPE_CHECKING:
    from fast_yaml import YamlValue


def _records(count: int) -> str:
    return "".join(
        f"- &r{i}\n  id: {i}\n  again: *r{i}\n  base: &b{i} {{x: {i}}}\n  merged: {{<<: *b{i}}}\n"
        for i in range(count)
    )


def _load(text: str) -> list[YamlValue]:
    return parallel.parse_parallel(text, parallel.ParallelConfig(thread_count=4))


def test_large_document_with_aliases_equals_safe_load() -> None:
    """Guard: passes before the change."""
    text = _records(20_000)
    assert len(text) > 1 << 20
    (document,) = _load(text)
    expected = fy.safe_load(text)
    assert isinstance(document, list)
    assert isinstance(expected, list)
    assert len(document) == len(expected)
    for got, want in zip(document, expected, strict=True):
        assert isinstance(got, dict)
        assert isinstance(want, dict)
        assert got["again"] is got
        assert got["merged"] == want["merged"]
        assert got["id"] == want["id"]


@pytest.mark.parametrize("prefix", ["", "a: 1\n---\n"])
def test_large_document_failing_late_raises_like_safe_load_all(prefix: str) -> None:
    """Guard: passes before the change."""
    text = prefix + _records(20_000) + "- *nowhere\n"
    with pytest.raises(ValueError, match="unknown anchor") as sequential:
        list(fy.safe_load_all(text))
    with pytest.raises(ValueError, match="unknown anchor") as threaded:
        _load(text)
    assert str(threaded.value) == str(sequential.value)
