"""验证复杂图元在固定工作预算内自动缩小，且各后端行为一致。"""

from __future__ import annotations

import base64
from io import BytesIO
from xml.etree import ElementTree

import pytest
from _metafile_test_utils import build_emf, emf_intersect_clip_rect, emf_record, emf_rectangle
from PIL import Image

from metafile_render import MetafileOutputFormat, limits, render_metafile
from metafile_render.parser import parse_metafile


def _clipped_emf(*, raster_svg: bool = False) -> bytes:
    """构造两个带裁剪的图元，可选 ROP2 触发 SVG 整图栅格包装。"""
    records = [emf_intersect_clip_rect(0, 0, 100, 100)]
    if raster_svg:
        records.append(emf_record(20, (9).to_bytes(4, "little")))
    return build_emf([*records, emf_rectangle(5, 5, 45, 45), emf_rectangle(55, 55, 95, 95)])


@pytest.mark.parametrize("fmt", ["png", "jpeg", "webp", "svg"])
@pytest.mark.parametrize("raster_svg", [False, True])
def test_public_outputs_fit_work_budget(fmt: MetafileOutputFormat, raster_svg: bool) -> None:
    """四种输出及两种 SVG 路径均缩至安全尺寸，内嵌 PNG 与返回尺寸一致。"""
    data = _clipped_emf(raster_svg=raster_svg)
    document = parse_metafile(data)
    assert sum(1 + len(c.clip) for c in document.commands) == 4
    result = render_metafile(data, output_format=fmt, backend="replay", size_hint=(20000, 245))
    assert (result.width, result.height) == (8192, 100)
    assert not result.partial
    warnings = [item for item in result.diagnostics if item.code == "canvas_downscaled"]
    assert len(warnings) == 1 and warnings[0].level == "warning"
    assert "20000x245 to 8192x100" in warnings[0].message
    assert "render-work" in warnings[0].message
    payload = result.data
    if fmt == "svg":
        root = ElementTree.fromstring(payload)
        assert (root.get("width"), root.get("height"), root.get("viewBox")) == ("8192", "100", "0 0 8192 100")
        metadata = root.find("{http://www.w3.org/2000/svg}metadata")
        assert metadata is not None and metadata.text
        payload = base64.b64decode(metadata.text)
        if raster_svg:
            element = root.find("{http://www.w3.org/2000/svg}image")
            assert element is not None and element.get("width") == "8192" and element.get("height") == "100"
    with Image.open(BytesIO(payload)) as image:
        assert image.size == (8192, 100)
        if fmt in {"png", "jpeg"}:
            assert image.info["dpi"] == pytest.approx((200, 200), abs=0.02)


def test_dense_clips_reduce_dimensions_before_allocation() -> None:
    """无需分配栅格即可校验大批剪裁是否真实压缩画布。"""
    data = build_emf([emf_intersect_clip_rect(0, 0, 100, 100)] * 32 + [emf_rectangle(2, 2, 20, 20)] * 40)
    doc = parse_metafile(data, size_hint=(3000, 3000))
    work = sum(1 + len(c.clip) for c in doc.commands)
    assert work == 1320
    assert doc.width * doc.height * work <= limits.MAX_RENDER_WORK_PIXELS
    assert not doc.partial
    assert [d.code for d in doc.diagnostics] == ["canvas_downscaled"]
