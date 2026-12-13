"""Acceptance tests for the shared dump walker: #792, #822 and #374."""

from __future__ import annotations

from typing import TYPE_CHECKING

import pytest

import fast_yaml

if TYPE_CHECKING:
    from collections.abc import Callable


def _nested_list(depth: int) -> object:
    value: object = 1
    for _ in range(depth):
        value = [value]
    return value


def test_safe_dump_depth_boundary_and_message() -> None:
    """#792: exactly 256 levels pass; 257 fail without the circular-reference hint (#374)."""
    fast_yaml.safe_dump(_nested_list(256))
    with pytest.raises(ValueError, match="depth") as excinfo:
        fast_yaml.safe_dump(_nested_list(257))
    assert "circular reference" not in str(excinfo.value)


def test_safe_dump_refuses_colliding_set_members() -> None:
    """#822."""
    with pytest.raises(ValueError, match="two set members are the same YAML value"):
        fast_yaml.safe_dump({float("nan"), float("nan")})


def _self_list() -> object:
    value: list[object] = [1]
    value.append(value)
    return value


def _self_dict() -> object:
    value: dict[str, object] = {"b": 1}
    value["a"] = value
    return value


def _mutual() -> object:
    first: list[object] = []
    second: list[object] = [first]
    first.append(second)
    return first


def _nested_cycle() -> object:
    inner: dict[str, object] = {}
    inner["back"] = inner
    return {"outer": [inner]}


@pytest.mark.parametrize("sort_keys", [False, True])
@pytest.mark.parametrize("flow", [False, True])
@pytest.mark.parametrize("build", [_self_list, _self_dict, _mutual, _nested_cycle])
def test_safe_dump_cycles_emit_anchor_and_alias(
    build: Callable[[], object], *, flow: bool, sort_keys: bool
) -> None:
    """#374: back-edges in value positions become `&anchorN` / `*anchorN`."""
    out = fast_yaml.safe_dump(
        build(),
        default_flow_style=flow,
        sort_keys=sort_keys,
    )
    assert "&anchor" in out
    assert "*anchor" in out


def test_safe_dump_cycle_through_tuple_key_is_unaffected() -> None:
    """#374 A5: an acyclic tuple key next to a value cycle does not raise a cycle error."""
    value: list[object] = [frozenset({1})]
    value.append(value)
    assert "*anchor" in fast_yaml.safe_dump(value)
