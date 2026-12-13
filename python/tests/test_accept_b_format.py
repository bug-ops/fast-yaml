"""Acceptance tests for batch comment policy (#764) and `base_dir` (#826)."""

from __future__ import annotations

import operator
import sys
from pathlib import Path

import pytest

from fast_yaml._core import batch

US_001 = "# service config\nname:   demo   # inline note\nitems:\n  - a\n  # keep this\n  - b\n"
US_001_FORMATTED = (
    "# service config\nname: demo # inline note\nitems:\n  - a\n  # keep this\n  - b\n"
)


def _write(path: Path, content: str = "a:    1\n") -> str:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content)
    return str(path)


def _formatted(result: batch.FormatResult.Formatted | batch.FormatResult.Failed) -> str:
    assert isinstance(result, batch.FormatResult.Formatted)
    return result.content


def test_format_files_keeps_comments_by_default(tmp_path: Path) -> None:
    """#764 US-004."""
    results = batch.format_files([_write(tmp_path / "c.yaml", US_001)])
    assert _formatted(results[0]) == US_001_FORMATTED


def test_format_files_comments_option(tmp_path: Path) -> None:
    """#764: `strip` drops comments; `reject` is removed and refused before any file is touched."""
    path = _write(tmp_path / "c.yaml", "a:    1 # c\n")
    assert _formatted(batch.format_files([path], comments="strip")[0]) == "a: 1\n"
    with pytest.raises(ValueError, match="comments"):
        # The removed value is outside the declared `Literal`, so it is passed dynamically.
        operator.methodcaller("format_files_in_place", [path], comments="reject")(batch)
    assert Path(path).read_text() == "a:    1 # c\n"


def test_format_files_in_place_base_dir_allows_targets_inside(tmp_path: Path) -> None:
    """#826: the base itself may be reached through a link."""
    path = _write(tmp_path / "real" / "sub" / "a.yaml")
    base = tmp_path / "real"
    if sys.platform != "win32":
        base = tmp_path / "link"
        base.symlink_to(tmp_path / "real", target_is_directory=True)
        path = str(base / "sub" / "a.yaml")
    batch.format_files_in_place([path], base_dir=base)
    assert Path(path).read_text() == "a: 1\n"


@pytest.mark.parametrize("name", ["missing", "a-file"])
def test_format_files_in_place_base_dir_must_be_a_directory(tmp_path: Path, name: str) -> None:
    """#826: an invalid base raises before any file is touched."""
    _write(tmp_path / "a-file")
    path = _write(tmp_path / "a.yaml")
    with pytest.raises(ValueError, match="base"):
        batch.format_files_in_place([path], base_dir=tmp_path / name)
    assert Path(path).read_text() == "a:    1\n"


@pytest.mark.skipif(sys.platform == "win32", reason="symlinks need privileges")
@pytest.mark.parametrize("case", ["outside", "dotdot", "linked-dir", "linked-file"])
def test_format_files_in_place_base_dir_refuses(tmp_path: Path, case: str) -> None:
    """#826: escapes are per-file errors and the target stays unchanged."""
    base = tmp_path / "base"
    (base / "sub").mkdir(parents=True)
    victim = Path(_write(tmp_path / "outside" / "a.yaml"))
    if case == "outside":
        target = victim
    elif case == "dotdot":
        target = base / "sub" / ".." / ".." / "outside" / "a.yaml"
    elif case == "linked-dir":
        (base / "d").symlink_to(victim.parent, target_is_directory=True)
        target = base / "d" / "a.yaml"
    else:
        target = base / "f.yaml"
        target.symlink_to(victim)
    result = batch.format_files_in_place([str(target)], follow_symlinks=True, base_dir=str(base))
    assert result.failed == 1
    assert victim.read_text() == "a:    1\n"
