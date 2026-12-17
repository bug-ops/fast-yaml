"""
Parallel processing of many YAML files.

Validates or formats a set of files on a thread pool and reports each failure
by class and message, so callers need not loop over files themselves.

Example:
    >>> import fast_yaml.batch as yaml_batch
    >>> yaml_batch.process_files([]).total
    0
"""

from __future__ import annotations

from ._core import batch as _batch_module

# Re-export from the submodule
BatchConfig = _batch_module.BatchConfig
BatchResult = _batch_module.BatchResult
FileError = _batch_module.FileError
FileErrorKind = _batch_module.FileErrorKind
FormatResult = _batch_module.FormatResult
format_files = _batch_module.format_files
format_files_in_place = _batch_module.format_files_in_place
process_files = _batch_module.process_files

__all__ = [
    "BatchConfig",
    "BatchResult",
    "FileError",
    "FileErrorKind",
    "FormatResult",
    "format_files",
    "format_files_in_place",
    "process_files",
]
