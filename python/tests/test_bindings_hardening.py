"""Regression tests for bounded stream reads and lossless ``safe_dump``."""

import io
import itertools
import sys
from collections.abc import Callable, Mapping

import pytest

import fast_yaml
from fast_yaml import lint
from fast_yaml._core import MAX_INPUT_BYTES, batch, parallel


class EndlessStream:
    """A stream that never reaches EOF and records how much was asked of it."""

    def __init__(self, unit):
        self.unit = unit
        self.requested = 0

    def read(self, size=-1):
        assert size > 0, "the loader must not read an unbounded amount"
        self.requested += size
        return self.unit * size


@pytest.mark.parametrize("unit", ["a", b"a"])
@pytest.mark.parametrize("loader", ["safe_load", "safe_load_all", "load", "load_all"])
def test_stream_is_read_no_further_than_the_cap(loader, unit):
    stream = EndlessStream(unit)
    with pytest.raises(ValueError, match="input size exceeds maximum allowed"):
        getattr(fast_yaml, loader)(stream)
    assert stream.requested == MAX_INPUT_BYTES + 1


class TrickleText(io.StringIO):
    """A text stream that returns a few characters per call, like a socket."""

    def read(self, size=-1):
        return super().read(min(size, 3))


class TrickleBytes(io.BytesIO):
    """The byte counterpart of :class:`TrickleText`."""

    def read(self, size=-1):
        return super().read(min(size, 3))


@pytest.mark.parametrize(
    "stream", [TrickleText("key: значение"), TrickleBytes("key: значение".encode())]
)
def test_short_reads_are_joined(stream):
    assert fast_yaml.safe_load(stream) == {"key": "значение"}


@pytest.mark.parametrize(
    "value", [b"\x00ab", bytearray(b"hi"), memoryview(b"hi"), {"b": b"x"}, {b"k": 1}]
)
def test_dump_refuses_bytes_like(value):
    with pytest.raises(TypeError, match="Cannot serialize object of type"):
        fast_yaml.safe_dump(value)


class DuplicatePairs(Mapping[str, int]):
    def __getitem__(self, key):
        return 1

    def __iter__(self):
        return iter(["a"])

    def __len__(self):
        return 1

    def items(self):
        return [("a", 1), ("a", 2)]


@pytest.mark.parametrize("value", [{float("nan"): 1, float("nan"): 2}, DuplicatePairs()])
def test_dump_refuses_colliding_keys(value):
    with pytest.raises(ValueError, match="two mapping keys are the same YAML key"):
        fast_yaml.safe_dump(value)


@pytest.mark.parametrize(
    "value",
    [
        {"x": itertools.repeat(0)},
        itertools.count(),
    ],
)
def test_dump_charges_iterables_while_collecting(value):
    with pytest.raises(ValueError, match="dump node count exceeds"):
        fast_yaml.safe_dump(value)


def test_dump_still_accepts_bounded_iterables():
    dumped = fast_yaml.safe_dump(x for x in range(3))
    assert dumped is not None
    assert fast_yaml.safe_load(dumped) == [0, 1, 2]


def test_formatters_take_no_source():
    diagnostics = lint.lint("a: 1\na: 2\n")
    assert "duplicate" in lint.format_diagnostics(diagnostics, use_colors=False)
    untyped: Callable[..., str] = lint.format_diagnostics
    positional = ("text", False)
    with pytest.raises(TypeError):
        untyped(diagnostics, *positional)
    assert lint.TextFormatter(use_colors=False).format(diagnostics)


def _in_place(paths, **options):
    return batch.format_files_in_place([str(path) for path in paths], **options)


def test_in_place_keeps_comments_by_default(tmp_path):
    path = tmp_path / "c.yaml"
    path.write_text("a:   1  # keep me\n")
    assert _in_place([path]).changed == 1
    assert path.read_text() == "a: 1 # keep me\n"
    assert _in_place([path], comments="strip").changed == 1
    assert path.read_text() == "a: 1\n"


def test_in_place_leaves_a_file_with_an_unplaceable_comment(tmp_path):
    source = "? - a # c\n  - b\n: v\n"
    path = tmp_path / "c.yaml"
    path.write_text(source)
    result = _in_place([path])
    assert (result.changed, result.failed) == (0, 1)
    assert result.errors()[0][1].kind == batch.FileErrorKind.Comments
    assert path.read_text() == source


@pytest.mark.skipif(sys.platform == "win32", reason="Unix link semantics")
def test_in_place_refuses_links_by_default(tmp_path):
    target = tmp_path / "target.yaml"
    target.write_text("a:   1\n")
    symlink = tmp_path / "symlink.yaml"
    symlink.symlink_to(target)
    assert _in_place([symlink]).failed == 1
    hardlink = tmp_path / "hard.yaml"
    hardlink.hardlink_to(target)
    assert _in_place([hardlink]).failed == 1
    assert target.read_text() == "a:   1\n"
    assert _in_place([symlink], follow_symlinks=True, hard_links="write").changed == 1
    assert target.read_text() == "a: 1\n"


@pytest.mark.parametrize("option", ["hard_links", "comments"])
def test_in_place_rejects_unknown_policy_names(option):
    with pytest.raises(ValueError, match=f"{option} must be"):
        _in_place([], **{option: "yes"})


@pytest.mark.parametrize("dump", [fast_yaml.safe_dump_all, fast_yaml.dump_all])
def test_endless_document_stream_hits_the_node_budget(dump):
    documents = itertools.islice(itertools.repeat(None), 30_000_000)
    with pytest.raises(ValueError, match="node count exceeds"):
        dump(documents)
    assert next(documents, "drained") != "drained"


def test_endless_document_stream_hits_the_parallel_document_limit():
    documents = itertools.islice(itertools.repeat(None), 1_000_000)
    with pytest.raises(ValueError, match="document count exceeds"):
        parallel.dump_parallel(documents)
    assert sum(1 for _ in documents) == 1_000_000 - 100_001


class NotReady:
    """A non-blocking stream: it returns ``chunks`` in turn, then ``None`` for no data yet."""

    def __init__(self, *chunks):
        self.chunks = iter(chunks)

    def read(self, size):
        return next(self.chunks, None)


@pytest.mark.parametrize("chunks", [(), ("a: 1\n",), (b"a: 1\n",)])
@pytest.mark.parametrize("loader", ["safe_load", "safe_load_all", "load", "load_all"])
def test_stream_without_data_yet_is_not_eof(loader, chunks):
    with pytest.raises(TypeError, match="returned NoneType"):
        getattr(fast_yaml, loader)(NotReady(*chunks))


class WholeReader:
    """A duck-typed stream whose ``read`` takes no size."""

    def __init__(self, content):
        self.content = content

    def read(self):
        return self.content


@pytest.mark.parametrize("content", ["a: 1\n", b"a: 1\n"])
def test_read_without_a_size_is_supported(content):
    assert fast_yaml.safe_load(WholeReader(content)) == {"a": 1}  # type: ignore[arg-type]  # duck-typed stream


def test_read_without_a_size_is_still_capped():
    with pytest.raises(ValueError, match="input size exceeds maximum allowed"):
        fast_yaml.safe_load(WholeReader(b"a" * (MAX_INPUT_BYTES + 1)))  # type: ignore[arg-type]  # duck-typed stream


def test_unknown_format_error_does_not_echo_a_whole_argument():
    source = "password: hunter2\n" * 1000
    format_untyped: Callable[..., str] = lint.format_diagnostics
    with pytest.raises(ValueError, match="Unknown format") as raised:
        format_untyped([], source)
    assert len(str(raised.value)) < 80
