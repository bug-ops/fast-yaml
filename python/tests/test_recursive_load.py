"""parse_parallel must load every stream like safe_load_all does (#830)."""

import os
from pathlib import Path
from typing import Any

import pytest

import fast_yaml
from fast_yaml._core import parallel

CONFIG = parallel.ParallelConfig(thread_count=4)
SUITE_PATH = os.environ.get("YAML_TEST_SUITE_PATH")


def shape(value: Any, seen: dict[int, int] | None = None) -> Any:
    """The value with every container numbered, so identity and cycles compare."""
    seen = {} if seen is None else seen
    if not isinstance(value, (list, dict, set)):
        return (type(value).__name__, repr(value))
    if id(value) in seen:
        return ("ref", seen[id(value)])
    seen[id(value)] = len(seen)
    if isinstance(value, dict):
        return ("dict", [(shape(k, seen), shape(v, seen)) for k, v in value.items()])
    if isinstance(value, set):
        return ("set", sorted(repr(member) for member in value))
    return ("list", [shape(item, seen) for item in value])


def outcome(load: Any, source: str) -> Any:
    try:
        return [shape(document) for document in load(source)]
    except ValueError as error:
        return str(error)


def assert_parity(source: str) -> None:
    expected = outcome(fast_yaml.safe_load_all, source)
    assert outcome(lambda text: parallel.parse_parallel(text, CONFIG), source) == expected, source


@pytest.mark.parametrize(
    "source",
    ["", " ", "# c\n", "---\n", "\x00", "---\na\n---\n'\n---\nb\n---\nc\n---\nd\n"],
)
def test_edge_streams(source: str) -> None:
    assert_parity(source)


def test_a_shared_budget_error_matches() -> None:
    bomb = "a0: &a0 [x,x,x,x,x,x,x,x,x]\n" + "".join(
        f"a{i}: &a{i} [{','.join(f'*a{i - 1}' for _ in range(9))}]\n" for i in range(1, 9)
    )
    assert_parity(f"---\n1\n---\n2\n---\n3\n---\n{bomb}")


@pytest.mark.skipif(SUITE_PATH is None, reason="YAML_TEST_SUITE_PATH not set")
def test_yaml_test_suite_streams() -> None:
    cases = [
        path.read_text(encoding="utf-8", errors="replace")
        for path in sorted(Path(str(SUITE_PATH)).rglob("in.yaml"))
    ]
    assert cases
    for start in range(0, len(cases), 4):
        assert_parity("".join(f"---\n{case}\n" for case in cases[start : start + 4]))
