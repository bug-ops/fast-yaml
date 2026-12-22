"""
Parallel YAML parsing for large multi-document files.

This module provides multi-threaded YAML parsing that can significantly
speed up processing of large files containing multiple YAML documents.

Example:
    >>> import fast_yaml.parallel as yaml_parallel
    >>> yaml = "---\\nfoo: 1\\n---\\nbar: 2\\n---\\nbaz: 3"
    >>> docs = yaml_parallel.parse_parallel(yaml)
    >>> len(docs)
    3
"""

from __future__ import annotations

from ._core import parallel as _parallel_module
from ._types import YamlValue  # noqa: TC001  # resolved at runtime by typing.get_type_hints

# Re-export from the submodule
ParallelConfig = _parallel_module.ParallelConfig
_parse_parallel = _parallel_module.parse_parallel
dump_parallel = _parallel_module.dump_parallel

__all__ = [
    "ParallelConfig",
    "dump_parallel",
    "parse_parallel",
]


def parse_parallel(
    source: str,
    config: ParallelConfig | None = None,
) -> list[YamlValue]:
    """
    Parse multi-document YAML in parallel.

    Automatically splits YAML documents at '---' boundaries and
    processes them in parallel using Rayon thread pool.

    Args:
        source: YAML source potentially containing multiple documents
        config: Optional parallel processing configuration

    Returns:
        List of parsed YAML documents, like ``safe_load_all``: every alias is the very object
        of its anchor, so a recursive alias builds a cycle

    Raises:
        ValueError: If parsing fails, limits are exceeded, or a document holds a decimal
            integer beyond the i64 range with more digits than ``sys.get_int_max_str_digits()``
                (CPython's ``int()`` limit;
            ``sys.set_int_max_str_digits()`` raises it).

    Performance:
        - Single document: Falls back to sequential parsing
        - Multi-document: 3-6x faster on 4-8 core systems
        - Use for files > 1MB with multiple documents

    Example:
        >>> import fast_yaml.parallel as yaml_parallel
        >>> yaml = "---\\nfoo: 1\\n---\\nbar: 2\\n---\\nbaz: 3"
        >>> docs = yaml_parallel.parse_parallel(yaml)
        >>> len(docs)
        3

        Custom configuration:

        >>> config = yaml_parallel.ParallelConfig(
        ...     thread_count=8,
        ...     max_input_bytes=200 * 1024 * 1024,  # 200MB
        ... )
        >>> docs = yaml_parallel.parse_parallel(yaml, config=config)
    """
    return _parse_parallel(source, config)
