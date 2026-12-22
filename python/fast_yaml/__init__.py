"""
fast-yaml: A fast YAML parser for Python, powered by Rust.

This module provides a drop-in replacement for PyYAML's safe_* functions,
with significant performance improvements (5-10x faster).

Example:
    >>> import fast_yaml
    >>> data = fast_yaml.safe_load("name: test\\nvalue: 123")
    >>> data
    {'name': 'test', 'value': 123}
    >>> fast_yaml.safe_dump(data)
    'name: test\\nvalue: 123\\n'

For drop-in replacement of PyYAML:
    >>> import fast_yaml as yaml
    >>> yaml.safe_load("key: value")
    {'key': 'value'}
"""

from __future__ import annotations

import inspect
from collections.abc import Callable, Iterable, Iterator  # noqa: TC003  # resolved at runtime by typing.get_type_hints
from typing import IO, overload

from . import batch, lint, parallel

# Loader classes
# Dumper classes
# Exception hierarchy
# Mark class for error locations
from ._core import (
    MAX_INPUT_BYTES as _MAX_INPUT_BYTES,
)
from ._core import (
    ComposerError,
    ConstructorError,
    Dumper,
    EmitterError,
    FullLoader,
    Loader,
    Mark,
    MarkedYAMLError,
    ParserError,
    SafeDumper,
    SafeLoader,
    ScannerError,
    YAMLError,
)
from ._core import load as _load
from ._core import load_all as _load_all
from ._core import safe_dump as _safe_dump
from ._core import safe_dump_all as _safe_dump_all
from ._core import safe_dump_to as _safe_dump_to
from ._core import safe_load as _safe_load
from ._core import safe_load_all as _safe_load_all
from ._core import version as _version
from ._types import YamlScalar, YamlValue

type _LoaderArg = type[SafeLoader | FullLoader | Loader] | SafeLoader | FullLoader | Loader | None
type _DumperArg = type[SafeDumper | Dumper] | SafeDumper | Dumper | None

__version__ = _version()
__all__ = [
    "ComposerError",
    "ConstructorError",
    "Dumper",
    "EmitterError",
    "FullLoader",
    "Loader",
    # Mark
    "Mark",
    "MarkedYAMLError",
    "ParserError",
    # Dumper classes
    "SafeDumper",
    # Loader classes
    "SafeLoader",
    "ScannerError",
    # Exceptions
    "YAMLError",
    "YamlScalar",
    "YamlValue",
    "__version__",
    "batch",
    "dump",
    "dump_all",
    # Submodules
    "lint",
    "load",
    "load_all",
    "parallel",
    "safe_dump",
    "safe_dump_all",
    "safe_dump_to",
    # Core functions
    "safe_load",
    "safe_load_all",
]


_READ_CHUNK = 1 << 20


def _read_source(stream: str | bytes | IO[str] | IO[bytes]) -> str:
    """
    Return the YAML text of ``stream``, reading a file-like object no further than the input cap.

    A ``read`` that takes no size is called once, so only its result is checked against the cap.

    Raises:
        ValueError: If a file-like object holds more than the cap, counted in UTF-8 bytes.
        TypeError: If ``stream`` is neither text, bytes nor readable, or ``read`` returns
            something else, such as the ``None`` of a non-blocking stream with no data yet.
    """
    if isinstance(stream, str):
        return stream
    if isinstance(stream, bytes):
        return stream.decode("utf-8")
    read = getattr(stream, "read", None)
    if read is None:
        msg = f"expected str, bytes or a file-like object, not {type(stream).__name__}"
        raise TypeError(msg)

    sized = _takes_size(read)
    data = bytearray()
    while len(data) <= _MAX_INPUT_BYTES:
        chunk = read(min(_READ_CHUNK, _MAX_INPUT_BYTES + 1 - len(data))) if sized else read()
        if not isinstance(chunk, str | bytes | bytearray | memoryview):
            msg = f"read() returned {type(chunk).__name__}, expected str or bytes"
            raise TypeError(msg)
        data += chunk.encode("utf-8") if isinstance(chunk, str) else chunk
        if not sized or not chunk:
            break
    if len(data) > _MAX_INPUT_BYTES:
        msg = f"input size exceeds maximum allowed {_MAX_INPUT_BYTES} bytes"
        raise ValueError(msg)
    return data.decode("utf-8")


def _takes_size(read: Callable[..., object]) -> bool:
    """Whether ``read`` accepts a size; callables without a signature are taken to."""
    try:
        inspect.signature(read).bind(1)
    except TypeError:
        return False
    except ValueError:
        return True
    return True


def safe_load(
    stream: str | bytes | IO[str] | IO[bytes],
    *,
    max_depth: int | None = None,
    max_alias_bytes: int | None = None,
    max_scan_ahead: int | None = None,
    max_documents: int | None = None,
) -> YamlValue:
    """
    Parse a YAML document and return a Python object.

    This is equivalent to PyYAML's `yaml.safe_load()`.

    Args:
        stream: A YAML document as a string, bytes, or file-like object.
        max_depth: Maximum collection nesting depth, 1..=512 (default: 256). Depth 512 needs
            about 1 MiB of thread stack and can abort on stacks of 512 KiB or less; 256 is safe.
            The dumper keeps a fixed depth of 256, so deeper data may fail to dump.
        max_alias_bytes: Alias-expansion budget in bytes, 1..=1 GiB (default: 64 MiB).
        max_scan_ahead: Characters the parser may read past the last node, 1..=1 Gi (default: 4 Mi).
            A flow collection at the root or in a ``- `` entry, one scalar, or a run of comments
            longer than this raises ``ValueError``.
        max_documents: Maximum documents in the stream, 1..=10M (default: 100 000);
            more raises ``ValueError``.

    Returns:
        The parsed YAML document as Python objects (dict, list, str, int, float, bool, None).

    Raises:
        ValueError: If the YAML is invalid, a limit is out of range, or it holds a decimal
            integer beyond the i64 range with more digits than ``sys.get_int_max_str_digits()``
                (CPython's ``int()`` limit;
            ``sys.set_int_max_str_digits()`` raises it).
        TypeError: If a limit is not an int (``bool`` included).

    Example:
        >>> import fast_yaml
        >>> fast_yaml.safe_load("name: test")
        {'name': 'test'}
        >>> fast_yaml.safe_load("items:\\n  - one\\n  - two")
        {'items': ['one', 'two']}
    """
    content = _read_source(stream)

    return _safe_load(
        content,
        max_depth=max_depth,
        max_alias_bytes=max_alias_bytes,
        max_scan_ahead=max_scan_ahead,
        max_documents=max_documents,
    )


def safe_load_all(
    stream: str | bytes | IO[str] | IO[bytes],
    *,
    max_depth: int | None = None,
    max_alias_bytes: int | None = None,
    max_scan_ahead: int | None = None,
    max_documents: int | None = None,
) -> Iterator[YamlValue]:
    """
    Parse all YAML documents in a stream and return an iterator.

    This is equivalent to PyYAML's `yaml.safe_load_all()`.

    Args:
        stream: A YAML string potentially containing multiple documents.
        max_depth: Maximum collection nesting depth, 1..=512 (default: 256). Depth 512 needs
            about 1 MiB of thread stack and can abort on stacks of 512 KiB or less; 256 is safe.
            The dumper keeps a fixed depth of 256, so deeper data may fail to dump.
        max_alias_bytes: Alias-expansion budget in bytes, 1..=1 GiB (default: 64 MiB).
        max_scan_ahead: Characters the parser may read past the last node, 1..=1 Gi (default: 4 Mi).
            A flow collection at the root or in a ``- `` entry, one scalar, or a run of comments
            longer than this raises ``ValueError``.
        max_documents: Maximum documents in the stream, 1..=10M (default: 100 000);
            more raises ``ValueError``.

    Yields:
        Parsed YAML documents.

    Raises:
        ValueError: If the YAML is invalid, a limit is out of range, or it holds a decimal
            integer beyond the i64 range with more digits than ``sys.get_int_max_str_digits()``
                (CPython's ``int()`` limit;
            ``sys.set_int_max_str_digits()`` raises it).
        TypeError: If a limit is not an int (``bool`` included).

    Example:
        >>> import fast_yaml
        >>> list(fast_yaml.safe_load_all("---\\nfoo: 1\\n---\\nbar: 2"))
        [{'foo': 1}, {'bar': 2}]
    """
    content = _read_source(stream)

    # _safe_load_all returns a list, convert to iterator
    return iter(
        _safe_load_all(
            content,
            max_depth=max_depth,
            max_alias_bytes=max_alias_bytes,
            max_scan_ahead=max_scan_ahead,
            max_documents=max_documents,
        )
    )


@overload
def safe_dump(
    data: object,
    stream: None = None,
    *,
    sort_keys: bool = False,
    indent: int | None = None,
    explicit_start: bool = False,
    default_flow_style: bool | None = None,
) -> str: ...
@overload
def safe_dump(
    data: object,
    stream: IO[str],
    *,
    sort_keys: bool = False,
    indent: int | None = None,
    explicit_start: bool = False,
    default_flow_style: bool | None = None,
) -> None: ...
def safe_dump(
    data: object,
    stream: IO[str] | None = None,
    *,
    sort_keys: bool = False,
    indent: int | None = None,
    explicit_start: bool = False,
    default_flow_style: bool | None = None,
) -> str | None:
    """
    Serialize a Python object to a YAML string.

    This is equivalent to PyYAML's `yaml.safe_dump()`.

    Args:
        data: A Python object to serialize.
        stream: If provided, write to this file-like object and return None.
        sort_keys: If True, sort dictionary keys. Default: False.
        indent: Number of spaces for indentation. Default: 2.
        explicit_start: If True, add explicit document start marker (---). Default: False.
        default_flow_style: True writes flow collections; None or False writes block. Default: None.

    Returns:
        A YAML string if stream is None, otherwise None.

    Raises:
        TypeError: If the object contains types that cannot be serialized.
        ValueError: If an int has more digits than ``sys.get_int_max_str_digits()`` (CPython's
            limit; ``sys.set_int_max_str_digits()`` raises it).

    Example:
        >>> import fast_yaml
        >>> fast_yaml.safe_dump({'name': 'test', 'value': 123})
        'name: test\\nvalue: 123\\n'
        >>> fast_yaml.safe_dump({'k': 'v'}, explicit_start=True)
        '---\\nk: v\\n'
    """
    result = _safe_dump(
        data,
        sort_keys=sort_keys,
        indent=indent if indent is not None else 2,
        explicit_start=explicit_start,
        default_flow_style=default_flow_style,
    )

    if stream is not None:
        stream.write(result)
        return None

    return result


@overload
def safe_dump_all(
    documents: Iterable[object],
    stream: None = None,
    *,
    sort_keys: bool = False,
    indent: int | None = None,
    explicit_start: bool = False,
    default_flow_style: bool | None = None,
) -> str: ...
@overload
def safe_dump_all(
    documents: Iterable[object],
    stream: IO[str],
    *,
    sort_keys: bool = False,
    indent: int | None = None,
    explicit_start: bool = False,
    default_flow_style: bool | None = None,
) -> None: ...
def safe_dump_all(
    documents: Iterable[object],
    stream: IO[str] | None = None,
    *,
    sort_keys: bool = False,
    indent: int | None = None,
    explicit_start: bool = False,
    default_flow_style: bool | None = None,
) -> str | None:
    """
    Serialize multiple Python objects to a YAML string with document separators.

    This is equivalent to PyYAML's `yaml.safe_dump_all()`.

    Args:
        documents: An iterable of Python objects to serialize.
        stream: If provided, write to this file-like object and return None.
        sort_keys: If True, sort dictionary keys. Default: False.
        indent: Number of spaces for indentation. Default: 2.
        explicit_start: If True, add ``---`` document start marker. Default: False.
        default_flow_style: True writes flow collections; None or False writes block. Default: None.

    Returns:
        A YAML string if stream is None, otherwise None.

    Raises:
        ValueError: If an int has more digits than ``sys.get_int_max_str_digits()`` (CPython's
            limit; ``sys.set_int_max_str_digits()`` raises it).

    Example:
        >>> import fast_yaml
        >>> fast_yaml.safe_dump_all([{'a': 1}, {'b': 2}])
        '---\\na: 1\\n---\\nb: 2\\n'
        >>> fast_yaml.safe_dump_all([{'a': 1}], indent=4, explicit_start=True)
        '---\\na: 1\\n'
    """
    result = _safe_dump_all(
        documents,
        sort_keys=sort_keys,
        indent=indent if indent is not None else 2,
        explicit_start=explicit_start,
        default_flow_style=default_flow_style,
    )

    if stream is not None:
        stream.write(result)
        return None

    return result


def safe_dump_to(
    data: object,
    stream: IO[str],
    *,
    sort_keys: bool = False,
    indent: int | None = None,
    default_flow_style: bool | None = None,
    explicit_start: bool = False,
    chunk_size: int | None = None,
) -> int:
    """
    Dump YAML directly to a stream without intermediate string.

    This function is memory-efficient for large documents as it streams
    YAML output in chunks rather than building the entire string in memory.

    Args:
        data: Python object to serialize
        stream: File-like object with write() method
        sort_keys: Sort dictionary keys (default: False)
        indent: Number of spaces for indentation (default: 2)
        default_flow_style: True writes flow collections; None or False writes block
            (default: None)
        explicit_start: Add explicit document start marker (default: False)
        chunk_size: Write chunk size in bytes, 1024..=1048576 (default: 8192);
            other values raise ValueError

    Returns:
        Number of bytes written

    Raises:
        TypeError: If object cannot be serialized or stream invalid
        ValueError: If an int has more digits than ``sys.get_int_max_str_digits()`` (CPython's
            limit; ``sys.set_int_max_str_digits()`` raises it).
        IOError: If write fails

    Example:
        >>> with open('output.yaml', 'w') as f:
        ...     bytes_written = fast_yaml.safe_dump_to({'key': 'value'}, f)

        >>> import io
        >>> buffer = io.StringIO()
        >>> fast_yaml.safe_dump_to(large_data, buffer)
        >>> yaml_str = buffer.getvalue()
    """
    return _safe_dump_to(
        data,
        stream,
        sort_keys=sort_keys,
        indent=indent,
        default_flow_style=default_flow_style,
        explicit_start=explicit_start,
        chunk_size=chunk_size,
    )


# PyYAML-compatible load function with optional Loader
def load(
    stream: str | bytes | IO[str] | IO[bytes],
    Loader: _LoaderArg = None,  # noqa: N803 - PyYAML API compatibility
    *,
    max_depth: int | None = None,
    max_alias_bytes: int | None = None,
    max_scan_ahead: int | None = None,
    max_documents: int | None = None,
) -> YamlValue:
    """
    Parse a YAML document with an optional Loader.

    This is equivalent to PyYAML's `yaml.load()`. For now, all loaders
    behave like SafeLoader (safe by default). The Loader parameter is
    accepted for API compatibility.

    Args:
        stream: A YAML document as a string, bytes, or file-like object.
        Loader: Optional loader class (SafeLoader, FullLoader, Loader).
        max_depth: Maximum collection nesting depth, 1..=512 (default: 256). Depth 512 needs
            about 1 MiB of thread stack and can abort on stacks of 512 KiB or less; 256 is safe.
            The dumper keeps a fixed depth of 256, so deeper data may fail to dump.
        max_alias_bytes: Alias-expansion budget in bytes, 1..=1 GiB (default: 64 MiB).
        max_scan_ahead: Characters the parser may read past the last node, 1..=1 Gi (default: 4 Mi).
            A flow collection at the root or in a ``- `` entry, one scalar, or a run of comments
            longer than this raises ``ValueError``.
        max_documents: Maximum documents in the stream, 1..=10M (default: 100 000);
            more raises ``ValueError``.

    Returns:
        The parsed YAML document as Python objects.

    Raises:
        ValueError: If the YAML is invalid, a limit is out of range, or it holds a decimal
            integer beyond the i64 range with more digits than ``sys.get_int_max_str_digits()``
                (CPython's ``int()`` limit;
            ``sys.set_int_max_str_digits()`` raises it).
        TypeError: If a limit is not an int (``bool`` included).

    Example:
        >>> import fast_yaml
        >>> fast_yaml.load("key: value")
        {'key': 'value'}
        >>> fast_yaml.load("key: value", Loader=fast_yaml.SafeLoader)
        {'key': 'value'}
    """
    content = _read_source(stream)

    # Handle Loader parameter - can be None, a class, or an instance
    if Loader is None:
        loader_instance = None
    elif isinstance(Loader, type):
        # It's a class, create an instance
        loader_instance = Loader()
    else:
        # It's already an instance
        loader_instance = Loader
    return _load(
        content,
        loader_instance,
        max_depth=max_depth,
        max_alias_bytes=max_alias_bytes,
        max_scan_ahead=max_scan_ahead,
        max_documents=max_documents,
    )


def load_all(
    stream: str | bytes | IO[str] | IO[bytes],
    Loader: _LoaderArg = None,  # noqa: N803 - PyYAML API compatibility
    *,
    max_depth: int | None = None,
    max_alias_bytes: int | None = None,
    max_scan_ahead: int | None = None,
    max_documents: int | None = None,
) -> Iterator[YamlValue]:
    """
    Parse all YAML documents in a stream with an optional Loader.

    This is equivalent to PyYAML's `yaml.load_all()`. For now, all loaders
    behave like SafeLoader (safe by default). The Loader parameter is
    accepted for API compatibility.

    Args:
        stream: A YAML string potentially containing multiple documents.
        Loader: Optional loader class (SafeLoader, FullLoader, Loader).
        max_depth: Maximum collection nesting depth, 1..=512 (default: 256). Depth 512 needs
            about 1 MiB of thread stack and can abort on stacks of 512 KiB or less; 256 is safe.
            The dumper keeps a fixed depth of 256, so deeper data may fail to dump.
        max_alias_bytes: Alias-expansion budget in bytes, 1..=1 GiB (default: 64 MiB).
        max_scan_ahead: Characters the parser may read past the last node, 1..=1 Gi (default: 4 Mi).
            A flow collection at the root or in a ``- `` entry, one scalar, or a run of comments
            longer than this raises ``ValueError``.
        max_documents: Maximum documents in the stream, 1..=10M (default: 100 000);
            more raises ``ValueError``.

    Yields:
        Parsed YAML documents.

    Raises:
        ValueError: If a document holds a decimal integer beyond the i64 range with more digits than
            ``sys.get_int_max_str_digits()`` (CPython's ``int()`` limit;
                ``sys.set_int_max_str_digits()``
            raises it).

    Example:
        >>> import fast_yaml
        >>> list(fast_yaml.load_all("---\\nfoo: 1\\n---\\nbar: 2"))
        [{'foo': 1}, {'bar': 2}]
    """
    content = _read_source(stream)

    # Handle Loader parameter - can be None, a class, or an instance
    if Loader is None:
        loader_instance = None
    elif isinstance(Loader, type):
        # It's a class, create an instance
        loader_instance = Loader()
    else:
        # It's already an instance
        loader_instance = Loader
    return iter(
        _load_all(
            content,
            loader_instance,
            max_depth=max_depth,
            max_alias_bytes=max_alias_bytes,
            max_scan_ahead=max_scan_ahead,
            max_documents=max_documents,
        )
    )


# PyYAML-compatible dump function with optional Dumper
@overload
def dump(
    data: object,
    stream: None = None,
    Dumper: _DumperArg = None,  # noqa: N803 - PyYAML API compatibility
    *,
    sort_keys: bool = False,
    indent: int | None = None,
    explicit_start: bool = False,
) -> str: ...
@overload
def dump(
    data: object,
    stream: IO[str],
    Dumper: _DumperArg = None,  # noqa: N803 - PyYAML API compatibility
    *,
    sort_keys: bool = False,
    indent: int | None = None,
    explicit_start: bool = False,
) -> None: ...
def dump(
    data: object,
    stream: IO[str] | None = None,
    Dumper: _DumperArg = None,  # noqa: N803 - PyYAML API compatibility
    *,
    sort_keys: bool = False,
    indent: int | None = None,
    explicit_start: bool = False,
) -> str | None:
    """
    Serialize a Python object to a YAML string with an optional Dumper.

    This is equivalent to PyYAML's `yaml.dump()`. For now, all dumpers
    behave like SafeDumper (safe by default). The Dumper parameter is
    accepted for API compatibility.

    Args:
        data: A Python object to serialize.
        stream: If provided, write to this file-like object and return None.
        Dumper: Optional dumper class (SafeDumper, Dumper).
        sort_keys: If True, sort dictionary keys. Default: False.
        indent: Number of spaces for indentation. Default: 2.
        explicit_start: If True, add explicit document start marker (---).

    Returns:
        A YAML string if stream is None, otherwise None.

    Raises:
        TypeError: If the object contains types that cannot be serialized.
        ValueError: If an int has more digits than ``sys.get_int_max_str_digits()`` (CPython's
            limit; ``sys.set_int_max_str_digits()`` raises it).

    Example:
        >>> import fast_yaml
        >>> fast_yaml.dump({'name': 'test'})
        'name: test\\n'
        >>> fast_yaml.dump({'name': 'test'}, Dumper=fast_yaml.SafeDumper)
        'name: test\\n'
    """
    result: str = _safe_dump(
        data,
        sort_keys=sort_keys,
        indent=indent if indent is not None else 2,
        explicit_start=explicit_start,
    )

    if stream is not None:
        stream.write(result)
        return None

    return result


@overload
def dump_all(
    documents: Iterable[object],
    stream: None = None,
    Dumper: _DumperArg = None,  # noqa: N803 - PyYAML API compatibility
    *,
    sort_keys: bool = False,
    indent: int | None = None,
    explicit_start: bool = False,
) -> str: ...
@overload
def dump_all(
    documents: Iterable[object],
    stream: IO[str],
    Dumper: _DumperArg = None,  # noqa: N803 - PyYAML API compatibility
    *,
    sort_keys: bool = False,
    indent: int | None = None,
    explicit_start: bool = False,
) -> None: ...
def dump_all(
    documents: Iterable[object],
    stream: IO[str] | None = None,
    Dumper: _DumperArg = None,  # noqa: N803 - PyYAML API compatibility
    *,
    sort_keys: bool = False,
    indent: int | None = None,
    explicit_start: bool = False,
) -> str | None:
    """
    Serialize multiple Python objects to a YAML string with document separators.

    This is equivalent to PyYAML's `yaml.dump_all()`. For now, all dumpers
    behave like SafeDumper (safe by default). The Dumper parameter is
    accepted for API compatibility.

    Args:
        documents: An iterable of Python objects to serialize.
        stream: If provided, write to this file-like object and return None.
        Dumper: Optional dumper class (SafeDumper, Dumper).
        sort_keys: If True, sort dictionary keys. Default: False.
        indent: Number of spaces for indentation. Default: 2.
        explicit_start: If True, add explicit document start markers (---).

    Returns:
        A YAML string if stream is None, otherwise None.

    Raises:
        ValueError: If an int has more digits than ``sys.get_int_max_str_digits()`` (CPython's
            limit; ``sys.set_int_max_str_digits()`` raises it).

    Example:
        >>> import fast_yaml
        >>> fast_yaml.dump_all([{'a': 1}, {'b': 2}])
        '---\\na: 1\\n---\\nb: 2\\n'
    """
    result: str = _safe_dump_all(
        documents,
        sort_keys=sort_keys,
        indent=indent if indent is not None else 2,
        explicit_start=explicit_start,
    )

    if stream is not None:
        stream.write(result)
        return None

    return result
