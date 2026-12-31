# Copyright (c) 2026 Xiaomeng Zhao (myhloli)
# SPDX-License-Identifier: MIT
"""开发工具使用的不可变命令快照。渲染入口不经此适配层。"""

from __future__ import annotations

import json
from typing import Any
from ._native_points import get_native
from .api import _raise, _validate
from .commands import (
    ClearCommand,
    DibPayload,
    DrawCommand,
    DrawImageCommand,
    DrawPathCommand,
    DrawTextCommand,
    EncodedImage,
    MetafileDocument,
    TextAlignment,
)
from .location import RecordLocation
from .models import MetafileDiagnostic
from .primitives import (
    Brush,
    ClipOperation,
    Color,
    Font,
    GraphicsPath,
    PathSegment,
    Pen,
    Rect,
)


def _path(value: dict[str, Any]) -> GraphicsPath:
    """只恢复路径的不可变字段，不重新计算坐标。"""
    return GraphicsPath(tuple(PathSegment(s["verb"], tuple(map(tuple, s["points"]))) for s in value["segments"]))


def _command(raw: dict[str, Any]) -> DrawCommand:
    """将 Rust 解析后的带类型指令封装成原有只读数据类。"""
    kind = raw.pop("type")
    raw["location"] = RecordLocation(**raw["location"])
    raw["clip"] = tuple(ClipOperation(_path(v["path"]), v["mode"], v["fill_rule"]) for v in raw["clip"])
    for field in ("bounds", "source"):
        if raw.get(field) is not None:
            raw[field] = Rect(**raw[field])
    for field in ("color", "background_color"):
        if field in raw:
            raw[field] = Color(**raw[field])
    if kind == "DrawImageCommand":
        image = raw["image"]
        raw["image"] = (
            EncodedImage(bytes(image["png"]))
            if "png" in image
            else DibPayload(bytes(image["header"]), bytes(image["bits"]), image["use_source_alpha"])
        )
        raw["destination"] = tuple(map(tuple, raw["destination"]))
        return DrawImageCommand(**raw)
    if kind == "DrawTextCommand":
        raw["origin"] = tuple(raw["origin"])
        raw["positions"] = tuple(map(tuple, raw["positions"]))
        if raw["advance_end"] is not None:
            raw["advance_end"] = tuple(raw["advance_end"])
        raw["alignment"] = TextAlignment(**raw["alignment"])
        raw["font"] = Font(**raw["font"])
        return DrawTextCommand(**raw)
    if kind == "ClearCommand":
        return ClearCommand(**raw)
    if kind != "DrawPathCommand":
        raise RuntimeError(f"Unknown Rust command {kind}")
    raw["path"] = _path(raw["path"])
    pen, brush = raw["pen"], raw["brush"]
    pen["color"] = Color(**pen["color"])
    pen["dashes"] = tuple(pen["dashes"])
    brush["color"] = Color(**brush["color"])
    if brush["pattern"] is not None:
        brush["pattern"] = bytes(brush["pattern"])
    raw["pen"] = Pen(**pen)
    raw["brush"] = Brush(**brush)
    return DrawPathCommand(**raw)


def parse_metafile(data: bytes, *, dpi: int = 200, size_hint: tuple[int, int] | None = None) -> MetafileDocument:
    """只在显式请求命令快照时将 Rust 图元映射为 Python 数据。"""
    _validate(data, dpi, size_hint)
    try:
        raw = json.loads(get_native().parse(data, dpi, tuple(size_hint) if size_hint else None))
    except ValueError as error:
        _raise(error)
    raw["bounds"] = Rect(**raw["bounds"])
    raw["diagnostics"] = tuple(MetafileDiagnostic(**v) for v in raw["diagnostics"])
    raw["commands"] = tuple(_command(v) for v in raw["commands"])
    return MetafileDocument(**raw)
