"""Every name of the extension submodules is importable from the public module (#833)."""

from types import ModuleType

import pytest

import fast_yaml.lint
import fast_yaml.parallel
from fast_yaml._core import lint as core_lint
from fast_yaml._core import parallel as core_parallel


@pytest.mark.parametrize(
    ("core", "public"),
    [(core_lint, fast_yaml.lint), (core_parallel, fast_yaml.parallel)],
    ids=["lint", "parallel"],
)
def test_public_module_exports_every_extension_name(core: object, public: ModuleType) -> None:
    names = {name for name in dir(core) if not name.startswith("_")}
    assert names
    assert sorted(names - set(public.__all__)) == []
    assert sorted(name for name in public.__all__ if not hasattr(public, name)) == []
