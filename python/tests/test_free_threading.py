"""Concurrent use of the extension on a free-threaded interpreter (#771)."""

from __future__ import annotations

import sys
import sysconfig
import threading
from concurrent.futures import ThreadPoolExecutor
from typing import TYPE_CHECKING

import pytest

import fast_yaml
from fast_yaml import lint
from fast_yaml._core import batch

if TYPE_CHECKING:
    from pathlib import Path

pytestmark = pytest.mark.skipif(
    not sysconfig.get_config_var("Py_GIL_DISABLED"),
    reason="needs a free-threaded interpreter",
)

THREADS = 8
ROUNDS = 25

SOURCE = "key:   value\nlist:\n- 1\n- {a: true, b: ~}\nkey: again\n"


def gil_enabled() -> bool:
    # sys._is_gil_enabled exists from 3.13; older interpreters always have the GIL
    if sys.version_info >= (3, 13):
        return sys._is_gil_enabled()
    return True


def test_import_leaves_the_gil_disabled() -> None:
    assert not gil_enabled()


@pytest.mark.parametrize("kind", ["dict", "list"])
def test_dumping_a_container_another_thread_resizes_does_not_panic(kind: str) -> None:
    shared_dict = {index: index for index in range(200)}
    shared_list = list(range(200))
    stop = threading.Event()

    def resize() -> None:
        while not stop.is_set():
            for index in range(200, 400):
                shared_dict[index] = index
                shared_list.append(index)
            for index in range(200, 400):
                del shared_dict[index]
                shared_list.pop()

    writer = threading.Thread(target=resize)
    writer.start()
    try:
        data: object = shared_dict if kind == "dict" else shared_list
        for _ in range(2000):
            loaded = fast_yaml.safe_load(fast_yaml.safe_dump(data))
            assert isinstance(loaded, (dict, list))
            assert 200 <= len(loaded) <= 400
    finally:
        stop.set()
        writer.join()


def test_concurrent_calls_match_the_sequential_results(tmp_path: Path) -> None:
    paths = []
    for index in range(THREADS):
        path = tmp_path / f"{index}.yaml"
        path.write_text(f"index: {index}\nitems: [a, b]\n", encoding="utf-8")
        paths.append(path)
    lint_config = lint.LintConfig(rules={"line-length": {"max": 80}})
    batch_config = batch.BatchConfig(workers=2)
    data = fast_yaml.safe_load("a: [1, 2]\nb: {c: d}\n")

    def work() -> tuple[object, str, list[str], tuple[int, int]]:
        processed = batch.process_files(paths, batch_config)
        return (
            fast_yaml.safe_load("a: [1, 2]\nb: {c: d}\n"),
            fast_yaml.safe_dump(data),
            [f"{d.code}:{d.message}" for d in lint.lint(SOURCE, lint_config)],
            (processed.total, processed.failed),
        )

    expected = work()
    with ThreadPoolExecutor(max_workers=THREADS) as pool:
        results = list(pool.map(lambda _: work(), range(THREADS * ROUNDS)))

    assert all(result == expected for result in results)
    assert not gil_enabled()
