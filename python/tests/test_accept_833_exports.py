"""Acceptance tests: documented functions are importable from the public modules (#833)."""

import re
from pathlib import Path

import fast_yaml
import fast_yaml.parallel

ROOT = Path(__file__).parent.parent


def test_dump_parallel_is_public():
    from fast_yaml.parallel import dump_parallel

    assert "dump_parallel" in fast_yaml.parallel.__all__
    assert fast_yaml.safe_load(dump_parallel([{"a": 1}])) == {"a": 1}


def test_every_documented_parallel_name_is_public():
    documented = set()
    for document in ["README.md", "fast_yaml/_core.pyi"]:
        text = (ROOT / document).read_text(encoding="utf-8")
        documented.update(re.findall(r"fast_yaml\.parallel\.(\w+)", text))
        for names in re.findall(r"from fast_yaml\.parallel import ([\w, ]+)", text):
            documented.update(name.strip() for name in names.split(",") if name.strip())
    assert documented, "no documented names found"
    missing = sorted(name for name in documented if not hasattr(fast_yaml.parallel, name))
    assert missing == []
