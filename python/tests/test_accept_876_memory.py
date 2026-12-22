"""Acceptance test: ``parse_parallel`` needs memory of the order of ``safe_load_all`` (#876)."""

from __future__ import annotations

import subprocess
import sys

import pytest

_SCRIPT = """
import resource, sys
import fast_yaml as fy
from fast_yaml import parallel

def peak() -> int:
    if sys.platform == "linux":
        with open("/proc/self/status") as status:
            return next(int(l.split()[1]) * 1024 for l in status if l.startswith("VmHWM"))
    return resource.getrusage(resource.RUSAGE_SELF).ru_maxrss

body = "id: {0}\\n{1}name: item{0}\\n{1}tags: [a, b]\\n{1}nested: {{x: 1, y: [1,2,3]}}\\n"
if sys.argv[2] == "small_documents":
    stream = "".join("---\\n" + body.format(i, "") for i in range(90_000))
    count = 90_000
else:
    large = "".join("- " + body.format(i, "  ") for i in range(60_000))
    stream = "---\\na\\n---\\n" + large + "---\\nb\\n---\\nc\\n---\\nd\\n"
    count = 5
before = peak()
if sys.argv[1] == "all":
    documents = list(fy.safe_load_all(stream))
else:
    config = parallel.ParallelConfig(thread_count=int(sys.argv[1]))
    documents = parallel.parse_parallel(stream, config)
assert len(documents) == count
print(peak() - before)
"""

# Freed memory the allocator keeps resident only ever adds to a peak, so the smallest run counts.
_RUNS = 3


def _peak_growth(mode: str, shape: str) -> int:
    done = subprocess.run(  # noqa: S603  # this interpreter and a constant script
        [sys.executable, "-c", _SCRIPT, mode, shape],
        check=True,
        capture_output=True,
        text=True,
        timeout=300,
    )
    return int(done.stdout)


def _least_peak_growth(mode: str, shape: str) -> int:
    return min(_peak_growth(mode, shape) for _ in range(_RUNS))


@pytest.mark.skipif(sys.platform == "win32", reason="no peak resident size in the stdlib")
@pytest.mark.parametrize("shape", ["small_documents", "large_document"])
def test_parse_parallel_peak_memory_is_within_twice_safe_load_all(shape: str) -> None:
    baseline = _least_peak_growth("all", shape)
    parallel = _least_peak_growth("4", shape)
    assert parallel <= 2 * baseline, f"{parallel >> 20} MiB against {baseline >> 20} MiB"
