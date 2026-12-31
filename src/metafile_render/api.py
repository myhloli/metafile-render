# Copyright (c) 2026 Xiaomeng Zhao (myhloli)
# SPDX-License-Identifier: MIT
"""独立 Rust 渲染器的 Python 类型和异常适配层。"""

from __future__ import annotations

import json
from typing import NoReturn

from ._native_points import get_native
from .limits import MAX_METAFILE_BYTES
from .models import (
    MetafileBackend,
    MetafileOutputFormat,
    MetafileDiagnostic,
    MetafileRenderResult,
    MetafileError,
    MetafileMalformedError,
    MetafileResourceLimitError,
    MetafileUnsupportedError,
)


def _validate(data: bytes, dpi: int, size_hint: tuple[int, int] | None) -> None:
    """进入无符号参数的 ABI 前保持 Python 参数类型、校验顺序及错误消息。"""
    if not isinstance(data, bytes):
        raise TypeError("metafile data must be bytes")
    if not data:
        raise MetafileMalformedError("metafile data must not be empty")
    if len(data) > MAX_METAFILE_BYTES:
        raise MetafileResourceLimitError(f"metafile exceeds max_metafile_bytes={MAX_METAFILE_BYTES}")
    if not isinstance(dpi, int) or not 1 <= dpi <= 1200:
        raise ValueError("dpi must be an integer between 1 and 1200")
    if size_hint is not None and (len(size_hint) != 2 or not all(isinstance(v, int) and v > 0 for v in size_hint)):
        raise ValueError("size_hint must contain two positive integers")
    if size_hint is not None and max(size_hint) >= 1 << 64:
        raise ValueError("size_hint dimensions must fit in unsigned 64-bit integers")


def _raise(error: ValueError) -> NoReturn:
    """保留稳定错误码和语义，不把异常降级为空图片。"""
    if len(error.args) != 2:
        raise error
    code, message = error.args
    kind = {
        "malformed": MetafileMalformedError,
        "resource_limit": MetafileResourceLimitError,
        "unsupported": MetafileUnsupportedError,
        "metafile_error": MetafileError,
    }.get(code, ValueError)
    raise kind(message) from None


def render_metafile(
    data: bytes,
    *,
    output_format: MetafileOutputFormat = "png",
    dpi: int | None = None,
    size_hint: tuple[int, int] | None = None,
    backend: MetafileBackend = "auto",
) -> MetafileRenderResult:
    """一次调用 Rust 进行解析、回放和编码。auto 和 replay 均使用同一跨平台实现。"""
    if output_format not in {"png", "jpeg", "svg", "webp"}:
        raise ValueError(f"unsupported metafile output format: {output_format}")
    if backend not in {"auto", "replay"}:
        raise ValueError(f"unsupported metafile backend: {backend}")
    resolved_dpi = 200 if dpi is None else dpi
    _validate(data, resolved_dpi, size_hint)
    try:
        blob, encoded = get_native().render(data, output_format, resolved_dpi, backend, tuple(size_hint) if size_hint else None)
    except ValueError as error:
        _raise(error)
    fields = json.loads(encoded)
    fields["diagnostics"] = tuple(MetafileDiagnostic(**value) for value in fields["diagnostics"])
    return MetafileRenderResult(data=blob, **fields)
