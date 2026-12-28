"""Benchmark-only compatibility shim for `meteorjson` on free-threaded Python 3.15.

`meteorjson` (a Rust/pyo3 JSON library pulled in by langsmith / langgraph-sdk) refuses to
build on free-threaded CPython ("meteorjson does not support free-threaded Python"). The
Python reference never talks to LangSmith or a remote LangGraph server, and both libraries
fall back to the stdlib JSON API in their own code — langgraph_sdk however imports
`meteorjson` unconditionally at module import time (`import meteorjson as orjson`).

This module implements the small orjson-compatible surface they use (dumps -> bytes,
loads, OPT_* flags, Fragment, JSONDecodeError) on top of the standard library `json`, so
the Deep Agents graph can run on the free-threaded interpreter. It is added to PYTHONPATH
only for the free-threaded benchmark venv (bench/deepagents_ref/.venv-ft); the normal
3.15 interpretation uses the real package.
"""
from __future__ import annotations

import dataclasses
import json
import uuid
from typing import Any

try:  # stdlib orjson-compatible exception type
    JSONDecodeError = json.JSONDecodeError
except Exception:  # pragma: no cover
    class JSONDecodeError(ValueError):  # type: ignore[no-redef]
        pass

OPT_NON_STR_KEYS = 0
OPT_PASSTHROUGH_SUBCLASS = 0
OPT_SERIALIZE_DATACLASS = 0
OPT_SERIALIZE_NUMPY = 0
OPT_SERIALIZE_UUID = 0
OPT_APPEND_NEWLINE = 0
OPT_SORT_KEYS = 0


class Fragment:  # orjson.Fragment placeholder
    def __init__(self, value: Any):
        self.value = value


def _default(obj: Any) -> Any:
    if dataclasses.is_dataclass(obj) and not isinstance(obj, type):
        return dataclasses.asdict(obj)
    if isinstance(obj, uuid.UUID):
        return str(obj)
    if isinstance(obj, (set, frozenset)):
        return list(obj)
    if isinstance(obj, (bytes, bytearray)):
        return obj.decode("utf-8", errors="replace")
    raise TypeError(f"Type is not JSON serializable: {type(obj).__name__}")


def dumps(obj: Any, *, option: int | None = None, default: Any = None, **kwargs: Any) -> bytes:
    fn = default or _default
    return json.dumps(obj, default=fn, ensure_ascii=False, separators=(",", ":")).encode("utf-8")


def loads(s: Any, **kwargs: Any) -> Any:
    if isinstance(s, (bytes, bytearray, memoryview)):
        s = bytes(s).decode("utf-8", errors="surrogateescape")
    return json.loads(s)
