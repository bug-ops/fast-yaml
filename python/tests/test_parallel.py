"""Tests for the parallel YAML processing module."""

from __future__ import annotations

import pytest
from _fy_support import core_parse_parallel

import fast_yaml
from fast_yaml._core import parallel


class TestParallelConfig:
    """Tests for ParallelConfig class."""

    def test_default_config(self):
        """Test default configuration."""
        config = parallel.ParallelConfig()
        assert config is not None

    def test_custom_thread_count(self):
        """Test custom thread count."""
        config = parallel.ParallelConfig(thread_count=4)
        assert config is not None

    def test_auto_thread_count(self):
        """Test auto thread count (None)."""
        config = parallel.ParallelConfig(thread_count=None)
        assert config is not None

    def test_custom_chunk_sizes(self):
        """Test custom chunk sizes."""
        config = parallel.ParallelConfig(min_chunk_size=1024)
        assert config is not None

    def test_custom_limits(self):
        """Test custom input limits."""
        config = parallel.ParallelConfig(
            max_input_bytes=50 * 1024 * 1024,
            max_documents=50_000,
        )
        assert config is not None

    def test_with_thread_count(self):
        """Test with_thread_count builder method."""
        config = parallel.ParallelConfig().with_thread_count(8)
        assert config is not None

    def test_with_max_input_bytes(self):
        """Test with_max_input_bytes builder method."""
        config = parallel.ParallelConfig().with_max_input_bytes(50 * 1024 * 1024)
        assert config is not None

    def test_with_max_documents(self):
        """Test with_max_documents builder method."""
        config = parallel.ParallelConfig().with_max_documents(1000)
        assert config is not None

    def test_with_min_chunk_size(self):
        """Test with_min_chunk_size builder method."""
        config = parallel.ParallelConfig().with_min_chunk_size(2048)
        assert config is not None

    def test_removed_options_are_rejected(self):
        """max_chunk_size and auto_tune no longer exist."""
        with pytest.raises(TypeError):
            parallel.ParallelConfig(max_chunk_size=1024)  # type: ignore[call-arg]  # removed option
        with pytest.raises(TypeError):
            parallel.ParallelConfig(auto_tune=True)  # type: ignore[call-arg]  # removed option
        assert not hasattr(parallel.ParallelConfig, "with_max_chunk_size")
        assert not hasattr(parallel.ParallelConfig, "with_auto_tune")

    def test_config_repr(self):
        """Test config repr."""
        config = parallel.ParallelConfig()
        assert repr(config) is not None

    def test_builder_chaining(self):
        """Test chaining builder methods."""
        config = (
            parallel.ParallelConfig()
            .with_thread_count(4)
            .with_max_input_bytes(10 * 1024 * 1024)
            .with_max_documents(100)
        )
        assert config is not None


class TestParseParallel:
    """Tests for parse_parallel function."""

    def test_parse_single_document(self):
        """Test parsing a single document."""
        result = core_parse_parallel("key: value\n")
        assert isinstance(result, list)
        assert len(result) == 1
        assert result[0] == {"key": "value"}

    def test_parse_multiple_documents(self):
        """Test parsing multiple documents."""
        yaml_content = """---
doc: 1
---
doc: 2
---
doc: 3
"""
        result = core_parse_parallel(yaml_content)
        assert isinstance(result, list)
        assert len(result) == 3
        assert result[0] == {"doc": 1}
        assert result[1] == {"doc": 2}
        assert result[2] == {"doc": 3}

    def test_parse_with_config(self):
        """Test parsing with custom config."""
        config = parallel.ParallelConfig(thread_count=2)
        yaml_content = "---\na: 1\n---\nb: 2\n"
        result = core_parse_parallel(yaml_content, config)
        assert len(result) == 2

    def test_parse_empty_input(self):
        """Test parsing empty input."""
        result = core_parse_parallel("")
        assert isinstance(result, list)
        assert len(result) == 0

    def test_parse_whitespace_only(self):
        """Test parsing whitespace-only input."""
        result = core_parse_parallel("   \n\n   ")
        assert isinstance(result, list)

    def test_parse_complex_documents(self):
        """Test parsing complex documents."""
        yaml_content = """---
name: doc1
nested:
  key: value
  list:
    - item1
    - item2
---
name: doc2
data:
  - a
  - b
  - c
"""
        result = core_parse_parallel(yaml_content)
        assert len(result) == 2
        assert result[0]["name"] == "doc1"
        assert result[0]["nested"]["list"] == ["item1", "item2"]
        assert result[1]["data"] == ["a", "b", "c"]

    def test_parse_preserves_order(self):
        """Test that document order is preserved."""
        docs = [f"---\nid: {i}\n" for i in range(10)]
        yaml_content = "".join(docs)
        result = core_parse_parallel(yaml_content)
        assert len(result) == 10
        for i, doc in enumerate(result):
            assert doc["id"] == i

    def test_parse_various_types(self):
        """Test parsing various YAML types."""
        yaml_content = """---
string: hello
number: 42
float: 3.14
boolean: true
null_value: null
list: [1, 2, 3]
---
nested:
  deep:
    value: found
"""
        result = core_parse_parallel(yaml_content)
        assert len(result) == 2
        assert result[0]["string"] == "hello"
        assert result[0]["number"] == 42
        assert result[0]["float"] == 3.14
        assert result[0]["boolean"] is True
        assert result[0]["null_value"] is None
        assert result[0]["list"] == [1, 2, 3]
        assert result[1]["nested"]["deep"]["value"] == "found"


class TestParseParallelErrors:
    """Tests for error handling in parse_parallel."""

    def test_parse_invalid_yaml(self):
        """Test parsing invalid YAML."""
        with pytest.raises((ValueError, Exception)):
            core_parse_parallel("key: [\n")

    def test_parse_invalid_in_multi_doc(self):
        """Test parsing with invalid document in multi-doc stream."""
        yaml_content = """---
valid: true
---
invalid: [
---
also_valid: true
"""
        with pytest.raises((ValueError, Exception)):
            core_parse_parallel(yaml_content)


class TestParseParallelPerformance:
    """Performance-related tests for parse_parallel."""

    def test_large_number_of_documents(self):
        """Test parsing many small documents."""
        docs = [f"---\nid: {i}\nvalue: test_{i}\n" for i in range(100)]
        yaml_content = "".join(docs)

        result = core_parse_parallel(yaml_content)
        assert len(result) == 100
        # Verify order is preserved
        for i, doc in enumerate(result):
            assert doc["id"] == i

    def test_single_thread_mode(self):
        """Test single-threaded mode."""
        config = parallel.ParallelConfig(thread_count=1)
        yaml_content = "---\na: 1\n---\nb: 2\n---\nc: 3\n"

        result = core_parse_parallel(yaml_content, config)
        assert len(result) == 3

    def test_many_threads(self):
        """Test with many threads."""
        config = parallel.ParallelConfig(thread_count=8)
        docs = [f"---\nid: {i}\n" for i in range(50)]
        yaml_content = "".join(docs)

        result = core_parse_parallel(yaml_content, config)
        assert len(result) == 50


class TestParseParallelEdgeCases:
    """Edge case tests for parse_parallel."""

    def test_unicode_content(self):
        """Test parsing unicode content."""
        yaml_content = """---
chinese: \u4e2d\u6587
emoji: \U0001f600
russian: \u041f\u0440\u0438\u0432\u0435\u0442
---
japanese: \u3053\u3093\u306b\u3061\u306f
"""
        result = core_parse_parallel(yaml_content)
        assert len(result) == 2
        assert result[0]["chinese"] == "\u4e2d\u6587"
        assert result[1]["japanese"] == "\u3053\u3093\u306b\u3061\u306f"

    def test_multiline_strings(self):
        """Test parsing multiline strings."""
        yaml_content = """---
literal: |
  Line 1
  Line 2
  Line 3
---
folded: >
  This is
  a folded
  string
"""
        result = core_parse_parallel(yaml_content)
        assert len(result) == 2
        assert "Line 1" in result[0]["literal"]
        assert "Line 2" in result[0]["literal"]

    def test_anchors_and_aliases(self):
        """Test parsing anchors and aliases."""
        yaml_content = """---
defaults: &defaults
  timeout: 30
  retries: 3
production: *defaults
"""
        result = core_parse_parallel(yaml_content)
        assert len(result) == 1
        assert result[0]["production"]["timeout"] == 30
        assert result[0]["production"]["retries"] == 3

    def test_document_end_marker(self):
        """Test parsing with document end markers."""
        yaml_content = """---
doc: 1
...
---
doc: 2
...
"""
        result = core_parse_parallel(yaml_content)
        assert len(result) == 2

    def test_no_explicit_start(self):
        """Test parsing without explicit document start."""
        yaml_content = "key: value\n"
        result = core_parse_parallel(yaml_content)
        assert len(result) == 1
        assert result[0] == {"key": "value"}

    def test_mixed_document_markers(self):
        """Test parsing with mixed document markers."""
        yaml_content = """
key1: value1
---
key2: value2
---
key3: value3
"""
        result = core_parse_parallel(yaml_content)
        assert len(result) >= 2  # At least 2-3 documents

    def test_special_float_values(self):
        """Test parsing special float values."""
        yaml_content = """---
infinity: .inf
neg_infinity: -.inf
not_a_number: .nan
"""
        result = core_parse_parallel(yaml_content)
        assert len(result) == 1
        import math

        assert math.isinf(result[0]["infinity"])
        assert result[0]["infinity"] > 0
        assert math.isinf(result[0]["neg_infinity"])
        assert result[0]["neg_infinity"] < 0
        assert math.isnan(result[0]["not_a_number"])

    def test_null_values(self):
        """Test parsing null values."""
        yaml_content = """---
null1: null
null2: ~
null3:
"""
        result = core_parse_parallel(yaml_content)
        assert len(result) == 1
        assert result[0]["null1"] is None
        assert result[0]["null2"] is None
        assert result[0]["null3"] is None


class TestParseParallelComplex:
    """Complex scenario tests for parse_parallel."""

    def test_deeply_nested_structure(self):
        """Test parsing deeply nested structures."""
        yaml_content = """---
level1:
  level2:
    level3:
      level4:
        level5:
          value: deep
"""
        result = core_parse_parallel(yaml_content)
        assert result[0]["level1"]["level2"]["level3"]["level4"]["level5"]["value"] == "deep"

    def test_large_arrays(self):
        """Test parsing large arrays."""
        items = ", ".join(str(i) for i in range(100))
        yaml_content = f"---\narray: [{items}]\n"

        result = core_parse_parallel(yaml_content)
        assert len(result[0]["array"]) == 100

    def test_mixed_types_in_documents(self):
        """Test documents with different root types."""
        yaml_content = """---
- item1
- item2
---
key: value
---
just a string
"""
        result = core_parse_parallel(yaml_content)
        assert len(result) == 3
        assert result[0] == ["item1", "item2"]
        assert result[1] == {"key": "value"}
        assert result[2] == "just a string"


class TestDumpParallel:
    """Tests for dump_parallel function."""

    def test_dump_single_document(self):
        """Test dumping a single document."""
        docs = [{"key": "value"}]
        result = parallel.dump_parallel(docs)
        assert isinstance(result, str)
        assert "key: value" in result

    def test_dump_multiple_documents(self):
        """Test dumping multiple documents."""
        docs = [{"doc": 1}, {"doc": 2}, {"doc": 3}]
        result = parallel.dump_parallel(docs)
        assert isinstance(result, str)
        assert result.count("---") >= 2
        assert "doc: 1" in result
        assert "doc: 2" in result
        assert "doc: 3" in result

    def test_dump_empty_list(self):
        """Test dumping empty list."""
        result = parallel.dump_parallel([])
        assert isinstance(result, str)
        assert result.strip() == ""

    def test_dump_with_config(self):
        """Test dumping with custom config."""
        config = parallel.ParallelConfig(thread_count=2)
        docs = [{"a": 1}, {"b": 2}]
        result = parallel.dump_parallel(docs, config)
        assert isinstance(result, str)
        assert "a: 1" in result
        assert "b: 2" in result

    def test_dump_with_sort_keys(self):
        """Test dumping with sorted keys."""
        docs = [{"z": 1, "a": 2, "m": 3}]
        result = parallel.dump_parallel(docs, sort_keys=True)
        lines = [line.strip() for line in result.split("\n") if line.strip()]
        key_lines = [line for line in lines if ":" in line and not line.startswith("---")]
        assert key_lines[0].startswith("a:")
        assert key_lines[2].startswith("z:")

    def test_dump_various_document_counts(self):
        """Test dumping various document counts."""
        for count in [1, 10, 100, 1000]:
            docs = [{"id": i} for i in range(count)]
            result = parallel.dump_parallel(docs)
            assert isinstance(result, str)
            assert result.count("id:") == count

    def test_dump_complex_documents(self):
        """Test dumping complex documents."""
        docs = [
            {
                "name": "doc1",
                "nested": {"key": "value", "list": ["item1", "item2"]},
            },
            {"name": "doc2", "data": ["a", "b", "c"]},
        ]
        result = parallel.dump_parallel(docs)
        assert "name: doc1" in result
        assert "item1" in result
        assert "data:" in result

    def test_dump_with_one_thread(self):
        """Test dumping with a single thread."""
        config = parallel.ParallelConfig(thread_count=1)
        docs = [{"id": i} for i in range(10)]
        result = parallel.dump_parallel(docs, config)
        assert isinstance(result, str)
        assert result.count("id:") == 10

    def test_dump_with_default_config(self):
        """Test dumping with the default (auto-tuned) config."""
        config = parallel.ParallelConfig()
        docs = [{"id": i} for i in range(100)]
        result = parallel.dump_parallel(docs, config)
        assert isinstance(result, str)
        assert result.count("id:") == 100

    def test_dump_preserves_order(self):
        """Test that document order is preserved."""
        docs = [{"id": i, "value": f"test_{i}"} for i in range(50)]
        result = parallel.dump_parallel(docs)
        result_docs = result.split("---\n")
        doc_index = 0
        for doc_str in result_docs:
            if doc_str.strip() and "id:" in doc_str:
                assert f"id: {doc_index}" in doc_str
                doc_index += 1

    def test_dump_unicode_content(self):
        """Test dumping unicode content."""
        docs = [
            {"chinese": "\u4e2d\u6587", "emoji": "\U0001f600"},
            {"russian": "\u041f\u0440\u0438\u0432\u0435\u0442"},
        ]
        result = parallel.dump_parallel(docs)
        assert "\u4e2d\u6587" in result or "chinese:" in result

    def test_dump_various_types(self):
        """Test dumping various YAML types."""
        docs = [
            {
                "string": "hello",
                "number": 42,
                "float": 3.14,
                "boolean": True,
                "null_value": None,
                "list": [1, 2, 3],
            }
        ]
        result = parallel.dump_parallel(docs)
        assert "string: hello" in result
        assert "number: 42" in result
        assert "boolean: true" in result

    def test_dump_with_explicit_start(self):
        """Test dumping with explicit start markers."""
        docs = [{"id": i} for i in range(3)]
        result = parallel.dump_parallel(docs, explicit_start=True)
        assert isinstance(result, str)
        assert result.count("---") >= 3

    def test_dump_with_custom_formatting(self):
        """Test dumping with custom formatting options."""
        docs = [{"nested": {"key": "value"}}]
        result = parallel.dump_parallel(docs, indent=4)
        assert isinstance(result, str)

    def test_dump_large_number_of_small_documents(self):
        """Test dumping many small documents."""
        docs = [{"id": i, "value": f"test_{i}"} for i in range(1000)]
        result = parallel.dump_parallel(docs)
        assert isinstance(result, str)
        assert result.count("id:") == 1000

    def test_dump_small_number_of_large_documents(self):
        """Test dumping few large documents."""
        docs = [{"data": list(range(1000)), "nested": {"key": "value"}} for _ in range(5)]
        result = parallel.dump_parallel(docs)
        assert isinstance(result, str)

    def test_dump_with_builder_pattern(self):
        """Test dumping with config builder pattern."""
        config = parallel.ParallelConfig().with_thread_count(4).with_max_documents(200)
        docs = [{"id": i} for i in range(50)]
        result = parallel.dump_parallel(docs, config)
        assert isinstance(result, str)


class TestAutoTune:
    """Auto worker count tunes dump_parallel by workload."""

    def test_auto_tune_small_workload(self):
        """Test auto_tune with small workload (should use 1 thread)."""
        config = parallel.ParallelConfig()
        docs = [{"id": i} for i in range(2)]
        result = parallel.dump_parallel(docs, config)
        assert isinstance(result, str)

    def test_auto_tune_medium_workload(self):
        """Test auto_tune with medium workload."""
        config = parallel.ParallelConfig()
        docs = [{"id": i} for i in range(50)]
        result = parallel.dump_parallel(docs, config)
        assert isinstance(result, str)

    def test_auto_tune_large_workload(self):
        """Test auto_tune with large workload."""
        config = parallel.ParallelConfig()
        docs = [{"id": i, "data": list(range(100))} for i in range(500)]
        result = parallel.dump_parallel(docs, config)
        assert isinstance(result, str)

    def test_manual_thread_count_overrides_auto_tune(self):
        """An explicit thread_count is used as given."""
        config = parallel.ParallelConfig(thread_count=2)
        docs = [{"id": i} for i in range(100)]
        result = parallel.dump_parallel(docs, config)
        assert isinstance(result, str)


class TestParseParallelLoader:
    """parse_parallel shares the sequential loader's key order and alias rules."""

    def test_duplicate_key_keeps_first_position_and_last_value(self):
        [doc] = core_parse_parallel("b: 1\na: 2\nb: 3\n")
        assert list(doc.items()) == [("b", 3), ("a", 2)]

    def test_recursive_alias_builds_a_cycle(self):
        [doc] = core_parse_parallel("&a [*a]")
        assert doc[0] is doc


def test_parse_parallel_keeps_its_docstring():
    from fast_yaml._core import parallel as core_parallel

    assert core_parallel.parse_parallel.__doc__
    assert "Parse multi-document YAML in parallel" in core_parallel.parse_parallel.__doc__


class TestSharedPool:
    def test_dump_parallel_parallel_branch_matches_sequential(self):
        docs = [{"id": i, "v": [i, i + 1]} for i in range(64)]
        config = parallel.ParallelConfig(thread_count=4)
        assert parallel.dump_parallel(docs, config) == parallel.dump_parallel(
            docs, parallel.ParallelConfig(thread_count=0)
        )


class TestThreadCountBounds:
    def test_thread_count_above_the_cap_is_rejected(self):
        with pytest.raises(ValueError, match="thread_count must be between 0 and 128, got 129"):
            parallel.ParallelConfig(thread_count=129)
        with pytest.raises(ValueError, match="thread_count must be between 0 and 128, got 129"):
            parallel.ParallelConfig().with_thread_count(129)

    def test_thread_count_cap_is_accepted(self):
        assert parallel.ParallelConfig(thread_count=128) is not None


class TestManyBatches:
    """Streams long enough that recording runs ahead of the replay by more than one window."""

    STREAM = "".join(
        f"---\nbase: &b {{i: {i}}}\nm: {{<<: *b, s: !!set {{x}}}}\nl: [*b]\n" for i in range(20_000)
    )

    @pytest.mark.parametrize("threads", [0, 1, 4])
    def test_loads_like_safe_load_all(self, threads: int) -> None:
        config = parallel.ParallelConfig(thread_count=threads)
        assert parallel.parse_parallel(self.STREAM, config) == list(
            fast_yaml.safe_load_all(self.STREAM)
        )

    def test_late_error_wins_over_an_earlier_complete_load(self) -> None:
        config = parallel.ParallelConfig(thread_count=4)
        with pytest.raises(ValueError, match="YAML parse error"):
            parallel.parse_parallel(self.STREAM + "---\n{unclosed\n", config)
