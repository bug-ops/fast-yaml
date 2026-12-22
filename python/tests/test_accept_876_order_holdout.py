"""Holdout guard for #876: a bounded ``parse_parallel`` keeps results and errors."""

from __future__ import annotations

import pytest

import fast_yaml as fy
from fast_yaml import parallel


def _stream(count: int) -> str:
    return "".join(
        f"---\nbase: &b {{i: {i}}}\nm: {{<<: *b, s: !!set {{x, y}}}}\nl: [*b, {'z' * (i % 97)}]\n"
        for i in range(count)
    )


@pytest.mark.parametrize("threads", [0, 1, 4])
def test_parse_parallel_equals_safe_load_all(threads: int) -> None:
    stream = _stream(20_000) + "---\nbig: " + "a" * 600_000 + "\n" + _stream(100)
    config = parallel.ParallelConfig(thread_count=threads)
    assert parallel.parse_parallel(stream, config) == list(fy.safe_load_all(stream))


def test_parse_parallel_reports_a_late_error() -> None:
    stream = _stream(20_000) + "---\n{unclosed\n" + _stream(100)
    with pytest.raises(ValueError, match="20001"):
        parallel.parse_parallel(stream, parallel.ParallelConfig(thread_count=4))
