"""Acceptance tests: blank streams (#844), `fast_yaml.batch` (#841) and the release job (#838)."""

import importlib
import io
import re
from pathlib import Path

import pytest

import fast_yaml
from fast_yaml._core import batch as core_batch
from fast_yaml.parallel import parse_parallel

ROOT = Path(__file__).parent.parent

BLANK = ["", "  \n", "# c\n", "...\n", "# c\n...\n", "\ufeff"]


@pytest.mark.parametrize("source", BLANK)
def test_stream_without_content_has_no_document(source: str) -> None:
    assert list(fast_yaml.safe_load_all(source)) == []
    assert list(fast_yaml.load_all(source)) == []
    assert list(fast_yaml.safe_load_all(io.StringIO(source))) == []
    assert parse_parallel(source) == []
    assert fast_yaml.safe_load(source) is None


def test_document_marker_is_one_null_document() -> None:
    assert list(fast_yaml.safe_load_all("---\n")) == [None]
    assert parse_parallel("---\n") == [None]


def test_batch_module_exports_every_extension_name() -> None:
    public = importlib.import_module("fast_yaml.batch")
    names = {name for name in dir(core_batch) if not name.startswith("_")}
    assert names
    assert sorted(names - set(public.__all__)) == []
    assert sorted(name for name in public.__all__ if not hasattr(public, name)) == []
    assert fast_yaml.batch is public


def test_readme_imports_only_public_modules() -> None:
    readme = (ROOT / "README.md").read_text(encoding="utf-8")
    assert re.findall(r"^\s*(?:from|import) fast_yaml\._core.*$", readme, re.MULTILINE) == []


def test_release_workflow_has_no_npm_token() -> None:
    workflow = ROOT.parent / ".github" / "workflows" / "release.yml"
    text = workflow.read_text(encoding="utf-8")
    assert "NPM_TOKEN" not in text
    assert "NODE_AUTH_TOKEN" not in text
