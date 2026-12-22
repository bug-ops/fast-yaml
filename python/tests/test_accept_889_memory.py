"""Acceptance tests: large documents take ``parse_parallel`` the memory of ``safe_load`` (#889)."""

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

def records(count: int) -> str:
    return "".join(
        f"- id: {i}\\n  name: item{i}\\n  tags: [a, b]\\n  nested: {{x: 1, y: [1,2,3]}}\\n"
        for i in range(count)
    )

if sys.argv[2] == "one":
    stream = records(100_000)
else:
    stream = "".join("---\\n" + records(10_000) for _ in range(10))
before = peak()
if sys.argv[1] == "all":
    documents = list(fy.safe_load_all(stream))
else:
    config = parallel.ParallelConfig(thread_count=4)
    documents = parallel.parse_parallel(stream, config)
assert sum(len(d) for d in documents) == 100_000
print(peak() - before)
"""


def _peak_growth(mode: str, shape: str) -> int:
    done = subprocess.run(  # noqa: S603  # this interpreter and a constant script
        [sys.executable, "-c", _SCRIPT, mode, shape],
        check=True,
        capture_output=True,
        text=True,
        timeout=300,
    )
    return int(done.stdout)


# The target is 1.5x; a peak is noisy, so the bound leaves a margin.
# "ten" is a guard that passes before the change.
@pytest.mark.skipif(sys.platform == "win32", reason="no peak resident size in the stdlib")
@pytest.mark.parametrize("shape", ["one", "ten"])
def test_parse_parallel_peak_memory_of_large_documents(shape: str) -> None:
    baseline = _peak_growth("all", shape)
    parallel = _peak_growth("parallel", shape)
    assert parallel <= 1.75 * baseline, f"{parallel >> 20} MiB against {baseline >> 20} MiB"
