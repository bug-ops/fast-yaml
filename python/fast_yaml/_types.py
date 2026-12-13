"""
Type aliases and ``TypedDict`` shapes of the public API.

The lint shapes mirror the rule registry of the Rust linter; ``tests/test_lint_rules_types.py``
fails when they drift from it. Public names are re-exported by ``fast_yaml`` and
``fast_yaml.lint``.
"""

from __future__ import annotations

from typing import Literal, TypeAlias, TypedDict

YamlScalar: TypeAlias = "bool | int | float | str | None"
"""A YAML scalar as the loaders return it."""

YamlValue: TypeAlias = (
    "YamlScalar | list[YamlValue] | dict[YamlScalar, YamlValue] | set[YamlScalar]"
)
"""Everything a loader can return; ``set`` is the result of ``!!set``."""

RuleName: TypeAlias = Literal[
    "duplicate-key",
    "line-length",
    "trailing-whitespace",
    "document-start",
    "document-end",
    "empty-values",
    "new-line-at-end-of-file",
    "braces",
    "brackets",
    "colons",
    "commas",
    "hyphens",
    "comments",
    "comments-indentation",
    "empty-lines",
    "new-lines",
    "octal-values",
    "truthy",
    "quoted-strings",
    "key-ordering",
    "float-values",
    "invalid-anchor",
    "indentation",
    "set-values",
    "lint-directive",
    # yamllint names of duplicate-key, trailing-whitespace and invalid-anchor
    "key-duplicates",
    "trailing-spaces",
    "anchors",
]
"""A built-in rule code, or the name yamllint uses for the same rule."""

SeverityName: TypeAlias = Literal["error", "warning", "info", "hint"]
"""Severity as written in rule configuration."""

_Toggle: TypeAlias = Literal["enable", "disable"]
_Patterns: TypeAlias = "str | list[str] | tuple[str, ...]"
_StringList: TypeAlias = "list[str] | tuple[str, ...]"
_Marker: TypeAlias = "bool | Literal['required', 'forbidden', 'allowed']"

_Common = TypedDict(
    "_Common",
    {
        "enabled": bool,
        "severity": SeverityName,
        "level": SeverityName,
        "ignore": "_Patterns",
        "ignore-from-file": "_Patterns",
    },
    total=False,
)

_FlowOptions = TypedDict(
    "_FlowOptions",
    {
        "forbid": "bool | Literal['no', 'non-empty', 'all']",
        "min-spaces-inside": int,
        "max-spaces-inside": int,
        "min-spaces-inside-empty": int,
        "max-spaces-inside-empty": int,
    },
    total=False,
)
_ColonsOptions = TypedDict(
    "_ColonsOptions", {"max-spaces-before": int, "max-spaces-after": int}, total=False
)
_CommasOptions = TypedDict(
    "_CommasOptions",
    {"max-spaces-before": int, "min-spaces-after": int, "max-spaces-after": int},
    total=False,
)
_HyphensOptions = TypedDict("_HyphensOptions", {"max-spaces-after": int}, total=False)
_CommentsOptions = TypedDict(
    "_CommentsOptions",
    {"require-starting-space": bool, "ignore-shebangs": bool, "min-spaces-from-content": int},
    total=False,
)


class _MarkerOptions(TypedDict, total=False):
    present: _Marker


_EmptyLinesOptions = TypedDict(
    "_EmptyLinesOptions", {"max": int, "max-start": int, "max-end": int}, total=False
)
_EmptyValuesOptions = TypedDict(
    "_EmptyValuesOptions",
    {
        "forbid-in-block-mappings": bool,
        "forbid-in-flow-mappings": bool,
        "forbid-in-block-sequences": bool,
    },
    total=False,
)
_FloatValuesOptions = TypedDict(
    "_FloatValuesOptions",
    {
        "require-numeral-before-decimal": bool,
        "forbid-scientific-notation": bool,
        "forbid-nan": bool,
        "forbid-inf": bool,
    },
    total=False,
)
_IndentationOptions = TypedDict(
    "_IndentationOptions",
    {
        "indent-size": int,
        "spaces": "int | Literal['consistent']",
        "indent-sequences": "bool | Literal['whatever', 'consistent']",
        "check-multi-line-strings": bool,
    },
    total=False,
)
_KeyOrderingOptions = TypedDict(
    "_KeyOrderingOptions", {"case-sensitive": bool, "ignored-keys": "_StringList"}, total=False
)
_LineLengthOptions = TypedDict(
    "_LineLengthOptions",
    {
        "max": "int | None",
        "allow-non-breakable-words": bool,
        "allow-non-breakable-inline-mappings": bool,
    },
    total=False,
)


class _NewLinesOptions(TypedDict, total=False):
    type: Literal["unix", "dos", "platform"]


_OctalValuesOptions = TypedDict(
    "_OctalValuesOptions",
    {"forbid-implicit-octal": bool, "forbid-explicit-octal": bool},
    total=False,
)
_QuotedStringsOptions = TypedDict(
    "_QuotedStringsOptions",
    {
        "quote-type": "Literal['any', 'single', 'double', 'consistent']",
        "required": "bool | Literal['always', 'not-required', 'only-when-needed', 'never']",
        "extra-required": "_StringList",
        "extra-allowed": "_StringList",
        "allow-quoted-quotes": bool,
        "check-keys": bool,
    },
    total=False,
)
_TruthyOptions = TypedDict(
    "_TruthyOptions", {"allowed-values": "_StringList", "check-keys": bool}, total=False
)
_DuplicateKeyOptions = TypedDict(
    "_DuplicateKeyOptions", {"forbid-duplicated-merge-keys": bool}, total=False
)
_InvalidAnchorOptions = TypedDict(
    "_InvalidAnchorOptions",
    {
        "forbid-undeclared-aliases": Literal[True],
        "forbid-duplicated-anchors": bool,
        "forbid-unused-anchors": bool,
    },
    total=False,
)


class _FlowEntry(_Common, _FlowOptions, total=False):
    pass


class _ColonsEntry(_Common, _ColonsOptions, total=False):
    pass


class _CommasEntry(_Common, _CommasOptions, total=False):
    pass


class _HyphensEntry(_Common, _HyphensOptions, total=False):
    pass


class _CommentsEntry(_Common, _CommentsOptions, total=False):
    pass


class _MarkerEntry(_Common, _MarkerOptions, total=False):
    pass


class _EmptyLinesEntry(_Common, _EmptyLinesOptions, total=False):
    pass


class _EmptyValuesEntry(_Common, _EmptyValuesOptions, total=False):
    pass


class _FloatValuesEntry(_Common, _FloatValuesOptions, total=False):
    pass


class _IndentationEntry(_Common, _IndentationOptions, total=False):
    pass


class _KeyOrderingEntry(_Common, _KeyOrderingOptions, total=False):
    pass


class _LineLengthEntry(_Common, _LineLengthOptions, total=False):
    pass


class _NewLinesEntry(_Common, _NewLinesOptions, total=False):
    pass


class _OctalValuesEntry(_Common, _OctalValuesOptions, total=False):
    pass


class _QuotedStringsEntry(_Common, _QuotedStringsOptions, total=False):
    pass


class _TruthyEntry(_Common, _TruthyOptions, total=False):
    pass


class _DuplicateKeyEntry(_Common, _DuplicateKeyOptions, total=False):
    pass


class _InvalidAnchorEntry(_Common, _InvalidAnchorOptions, total=False):
    pass


_Plain: TypeAlias = "SeverityName | _Toggle | _Common | None"
_Flow: TypeAlias = "SeverityName | _Toggle | _FlowEntry | None"
_Marked: TypeAlias = "SeverityName | _Toggle | _MarkerEntry | None"
_DuplicateKey: TypeAlias = "SeverityName | _Toggle | _DuplicateKeyEntry | None"
_InvalidAnchor: TypeAlias = "SeverityName | _Toggle | _InvalidAnchorEntry | None"

RulesConfig = TypedDict(
    "RulesConfig",
    {
        "duplicate-key": "_DuplicateKey",
        "line-length": "SeverityName | _Toggle | _LineLengthEntry | None",
        "trailing-whitespace": "_Plain",
        "document-start": "_Marked",
        "document-end": "_Marked",
        "empty-values": "SeverityName | _Toggle | _EmptyValuesEntry | None",
        "new-line-at-end-of-file": "_Plain",
        "braces": "_Flow",
        "brackets": "_Flow",
        "colons": "SeverityName | _Toggle | _ColonsEntry | None",
        "commas": "SeverityName | _Toggle | _CommasEntry | None",
        "hyphens": "SeverityName | _Toggle | _HyphensEntry | None",
        "comments": "SeverityName | _Toggle | _CommentsEntry | None",
        "comments-indentation": "_Plain",
        "empty-lines": "SeverityName | _Toggle | _EmptyLinesEntry | None",
        "new-lines": "SeverityName | _Toggle | _NewLinesEntry | None",
        "octal-values": "SeverityName | _Toggle | _OctalValuesEntry | None",
        "truthy": "SeverityName | _Toggle | _TruthyEntry | None",
        "quoted-strings": "SeverityName | _Toggle | _QuotedStringsEntry | None",
        "key-ordering": "SeverityName | _Toggle | _KeyOrderingEntry | None",
        "float-values": "SeverityName | _Toggle | _FloatValuesEntry | None",
        "invalid-anchor": "_InvalidAnchor",
        "indentation": "SeverityName | _Toggle | _IndentationEntry | None",
        "set-values": "_Plain",
        "lint-directive": "_Plain",
        "key-duplicates": "_DuplicateKey",
        "trailing-spaces": "_Plain",
        "anchors": "_InvalidAnchor",
    },
    total=False,
)
"""Per-rule configuration patch, the same shape as ``rules:`` in the ``fy lint --config`` file."""
