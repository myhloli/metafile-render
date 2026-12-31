"""验证预算、缓存、字体选择和跨阶段诊断的行为边界。"""

from __future__ import annotations


import pytest
from _metafile_test_utils import build_emf, emf_font, emf_select_object, emf_text

from metafile_render import MetafileResourceLimitError, render_metafile


def test_renderer_font_diagnostic_keeps_source_location() -> None:
    """后端阶段的字体替代信息保留原始文字记录位置，不误标 partial。"""
    data = build_emf([emf_font(1, "MissingFont-030-Unique"), emf_select_object(1), emf_text("AB", 20, 50)])
    result = render_metafile(data, backend="replay")
    assert not result.partial
    diagnostics = [d for d in result.diagnostics if d.code == "font_substituted"]
    assert len(diagnostics) == 1 and diagnostics[0].level == "info"
    assert diagnostics[0].record_type == 84 and diagnostics[0].offset is not None


def test_composed_transform_budget_precedes_native(monkeypatch: pytest.MonkeyPatch) -> None:
    """连续合法矩阵组合成极端坐标时，两种后端均在绘制前拒绝。"""
    import struct

    from _metafile_test_utils import emf_record, emf_rectangle, emf_set_world_transform

    matrix = (1e10, 0.0, 0.0, 1e10, 0.0, 0.0)
    data = build_emf(
        [emf_set_world_transform(matrix), emf_record(36, struct.pack("<6fI", *matrix, 2)), emf_rectangle(0, 0, 10, 10)]
    )
    for backend in ("auto", "replay"):
        with pytest.raises(MetafileResourceLimitError, match="transform"):
            render_metafile(data, backend=backend)
