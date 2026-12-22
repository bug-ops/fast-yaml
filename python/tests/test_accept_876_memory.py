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

stream = "".join(
    f"---\\nid: {i}\\nname: item{i}\\ntags: [a, b]\\nnested: {{x: 1, y: [1,2,3]}}\\n"
    for i in range(90_000)
)
before = peak()
if sys.argv[1] == "all":
    documents = list(fy.safe_load_all(stream))
else:
    config = parallel.ParallelConfig(thread_count=int(sys.argv[1]))
    documents = parallel.parse_parallel(stream, config)
assert len(documents) == 90_000
print(peak() - before)
"""


def _peak_growth(mode: str) -> int:
    done = subprocess.run(  # noqa: S603  # this interpreter and a constant script
        [sys.executable, "-c", _SCRIPT, mode],
        check=True,
        capture_output=True,
        text=True,
        timeout=300,
    )
    return int(done.stdout)


@pytest.mark.skipif(sys.platform == "win32", reason="no peak resident size in the stdlib")
def test_parse_parallel_peak_memory_is_within_twice_safe_load_all() -> None:
    baseline = _peak_growth("all")
    parallel = _peak_growth("4")
    assert parallel <= 2 * baseline, f"{parallel >> 20} MiB against {baseline >> 20} MiB"
