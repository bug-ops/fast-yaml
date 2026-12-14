"""Acceptance tests: recursive aliases load, sequentially and in parallel (#830)."""

from typing import Any

import pytest

import fast_yaml
from fast_yaml._core import parallel

CONFIG = parallel.ParallelConfig(thread_count=4)

CYCLIC_DOCUMENTS = [
    "&a [*a]",
    "&a {k: *a}",
    "&a [1, {back: *a}]",
    "&a {k: [*a, &b {up: *a, self: *b}]}",
    "x: &x [*x]\ny: *x",
]


def stream(documents):
    return "".join(f"---\n{document}\n" for document in documents)


def shape(value, seen=None):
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


def test_a_recursive_sequence_refers_to_itself():
    value: Any = fast_yaml.safe_load("&a [*a]")
    assert value[0] is value


def test_a_recursive_mapping_refers_to_itself():
    value: Any = fast_yaml.safe_load("&a {k: *a}")
    assert value["k"] is value


@pytest.mark.parametrize("kind", ["list", "dict", "mixed"])
def test_cyclic_data_round_trips(kind):
    data: Any
    if kind == "list":
        data = [1]
        data.append(data)
    elif kind == "dict":
        data = {"b": 1}
        data["a"] = data
    else:
        data = {"items": []}
        data["items"].append({"owner": data, "list": data["items"]})
    assert shape(fast_yaml.safe_load(fast_yaml.safe_dump(data))) == shape(data)


@pytest.mark.parametrize("source", ["&a {<<: *a}", "&a {<<: [*a]}", "&a {b: {<<: *a}}"])
def test_merging_an_open_anchor_is_still_an_error(source):
    with pytest.raises(ValueError, match="still being defined"):
        fast_yaml.safe_load(source)


def test_an_open_anchor_as_a_set_value_is_the_set_value_error():
    with pytest.raises(ValueError) as error:
        fast_yaml.safe_load("&s !!set {a: *s}")
    assert "still being defined" not in str(error.value)


def test_an_open_anchor_as_a_key_is_a_complex_key_error():
    with pytest.raises(ValueError) as error:
        fast_yaml.safe_load("&a {*a : 1}")
    assert "still being defined" not in str(error.value)
    assert "key" in str(error.value)


def test_load_and_safe_load_all_load_recursive_aliases():
    first: Any
    second: Any
    first, second = fast_yaml.safe_load_all("--- &a [*a]\n--- &a {k: *a}\n")
    assert first[0] is first
    assert second["k"] is second


def test_parallel_loads_recursive_aliases_like_safe_load_all():
    source = stream(CYCLIC_DOCUMENTS)
    expected = list(fast_yaml.safe_load_all(source))
    actual = parallel.parse_parallel(source, CONFIG)
    assert [shape(v) for v in actual] == [shape(v) for v in expected]


def test_parallel_shares_aliases_by_identity():
    source = "--- [&a {x: 1}, *a]\n" * 6
    documents: list[Any] = parallel.parse_parallel(source, CONFIG)
    for document in documents:
        assert document[0] is document[1]


@pytest.mark.parametrize(
    ("first", "last"),
    [("{1: a, 1.0: b}", "[1"), ("[1", "{1: a, 1.0: b}")],
    ids=["clash-first", "syntax-first"],
)
def test_parallel_raises_the_error_of_the_earliest_document(first, last):
    source = stream([first, "a", "b", "c", "d", last])
    with pytest.raises(ValueError) as sequential:
        list(fast_yaml.safe_load_all(source))
    with pytest.raises(ValueError) as parallel_error:
        parallel.parse_parallel(source, CONFIG)
    assert str(parallel_error.value) == str(sequential.value)


def test_parallel_has_no_anchor_copy_limit():
    nested = (
        "&a0 ["
        + "".join(f"&a{i} [" for i in range(1, 100))
        + '"'
        + "x" * 1_000_000
        + '"'
        + "]" * 100
    )
    documents = parallel.parse_parallel(stream([nested, "1", "2", "3"]), CONFIG)
    assert len(documents) == 4
