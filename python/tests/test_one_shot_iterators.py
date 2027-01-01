"""A one-shot iterator reached twice is refused; a large parallel parse releases the GIL."""

import sys
import threading
import time
from collections.abc import Iterator

import pytest

import fast_yaml
from fast_yaml._core import parallel

CONSUMED = "iterator is referenced twice"


def numbers() -> Iterator[int]:
    yield 1


def test_an_iterator_referenced_twice_is_refused():
    it = numbers()
    with pytest.raises(ValueError, match=CONSUMED):
        fast_yaml.safe_dump([it, it])


@pytest.mark.parametrize("dump_all", [fast_yaml.safe_dump_all, parallel.dump_parallel])
def test_an_iterator_shared_by_two_documents_is_refused(dump_all):
    it = numbers()
    with pytest.raises(ValueError, match=CONSUMED):
        dump_all([it, it])


def test_a_generator_yielding_itself_is_refused():
    def cycle() -> Iterator[object]:
        yield it

    it = cycle()
    with pytest.raises(ValueError, match=CONSUMED):
        fast_yaml.safe_dump(it)


def test_an_items_provider_with_a_shared_iterator_is_refused_the_second_time():
    class Items:
        def __init__(self) -> None:
            self.pairs = iter([("a", 1)])

        def items(self) -> Iterator[tuple[str, int]]:
            return self.pairs

    items = Items()
    with pytest.raises(ValueError, match=CONSUMED):
        fast_yaml.safe_dump([items, items])


def test_re_iterable_objects_may_be_shared():
    shared = range(1, 2)
    assert fast_yaml.safe_dump([shared, shared]) == "- - 1\n- - 1\n"


def test_a_large_sequential_parse_releases_the_gil():
    source = "".join(f"k{i}: value {i}\n" for i in range(100_000))
    ticks: list[float] = []
    stop = threading.Event()

    def tick() -> None:
        while not stop.is_set():
            ticks.append(time.perf_counter())
            time.sleep(0.0005)

    interval = sys.getswitchinterval()
    worker = threading.Thread(target=tick)
    worker.start()
    try:
        # No forced switches: the worker runs only while the call releases the GIL.
        time.sleep(0.01)
        sys.setswitchinterval(10)
        started = time.perf_counter()
        parallel.parse_parallel(source, parallel.ParallelConfig(thread_count=0))
        finished = time.perf_counter()
    finally:
        sys.setswitchinterval(interval)
        stop.set()
        worker.join()
    # Splitting releases the GIL too, so require ticks all through the call; the tick rate
    # depends on the runner's scheduler.
    quarter = (finished - started) / 4
    covered = {int((t - started) / quarter) for t in ticks if started <= t < finished}
    assert covered >= {0, 1, 2, 3}, f"ticks only in quarters {sorted(covered)}"


def test_an_endless_iterator_of_large_strings_is_refused():
    text = "x" * (1 << 20)

    def endless() -> Iterator[str]:
        while True:
            yield text

    with pytest.raises(ValueError, match="output size"):
        fast_yaml.safe_dump(endless())


def test_shared_built_in_collections_are_dumped_twice():
    shared = ((1,), frozenset({2}))
    out = fast_yaml.safe_dump([shared, shared])
    assert fast_yaml.safe_load(out) == [[[1], {2}], [[1], {2}]]
