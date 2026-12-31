"""验证统一 DPI、跨平台 Rust 后端与并发调用。"""

from __future__ import annotations

import base64
from concurrent.futures import ThreadPoolExecutor
from io import BytesIO
from xml.etree import ElementTree

import pytest
from _emfplus_test_utils import fill_rect, plus_file
from _metafile_test_utils import basic_wmf, build_emf, emf_rectangle
from PIL import Image

from metafile_render import (
    MetafileOutputFormat,
    render_metafile,
)


@pytest.mark.parametrize("output_format", ["png", "jpeg", "webp", "svg"])
@pytest.mark.parametrize("dpi", [None, 96, 144, 200])
def test_resolution_and_metadata(output_format: MetafileOutputFormat, dpi: int | None) -> None:
    """同一英寸图像的四种输出都遵循 200 默认值和显式分辨率。"""
    result = render_metafile(basic_wmf(), output_format=output_format, dpi=dpi, backend="replay")
    expected = 200 if dpi is None else dpi
    assert (result.width, result.height) == (expected, expected)
    if output_format == "svg":
        root = ElementTree.fromstring(result.data)
        assert root.get("width") == str(expected)
        metadata = root.find("{http://www.w3.org/2000/svg}metadata")
        assert metadata is not None and metadata.text is not None
        with Image.open(BytesIO(base64.b64decode(metadata.text))) as fallback:
            assert fallback.size == (expected * 2, expected * 2)
            assert fallback.info["dpi"] == pytest.approx((192, 192), abs=0.02)
    else:
        with Image.open(BytesIO(result.data)) as image:
            assert image.size == (expected, expected)
            if output_format in {"png", "jpeg"}:
                assert image.info["dpi"] == pytest.approx((expected, expected), abs=0.02)


@pytest.mark.parametrize("output_format", ["png", "jpeg", "webp", "svg"])
def test_omitted_dpi_and_size_hint(output_format: MetafileOutputFormat) -> None:
    """省略 DPI 与 None 等价，像素尺寸提示仍优先于物理换算。"""
    payload = basic_wmf()
    default = render_metafile(payload, output_format=output_format, backend="replay")
    explicit = render_metafile(payload, output_format=output_format, dpi=None, backend="replay")
    assert default.data == explicit.data and default.width == default.height == 200
    hinted = render_metafile(payload, output_format=output_format, size_hint=(123, 77), backend="replay")
    assert (hinted.width, hinted.height) == (123, 77)


def test_backend_validation() -> None:
    """公开接口仅接受显式声明的两种策略。"""
    with pytest.raises(ValueError, match="backend"):
        render_metafile(basic_wmf(), backend="native")  # type: ignore[arg-type]


@pytest.mark.parametrize("fmt", ["png", "svg", "webp", "jpeg"])
def test_both_routes_concurrent(fmt: MetafileOutputFormat) -> None:
    """全平台两种策略都必须走相同 Rust 回放，交错并发时尺寸和内容独立。"""
    files = [basic_wmf(), build_emf([emf_rectangle(5, 5, 80, 80)]), plus_file([fill_rect()])]

    def convert(i: int, mode: str = "auto") -> bytes:
        """指定不同图元、分辨率和调用模式。"""
        return render_metafile(files[i % 3], output_format=fmt, size_hint=(45 + i, 32 + i), backend=mode).data

    expected = [convert(i, "replay") for i in range(6)]
    with ThreadPoolExecutor(4) as pool:
        assert list(pool.map(convert, list(range(6)) * 4)) == expected * 4


def test_oversized_hint_is_bounded() -> None:
    """极端宽高比在实际分配前缩至预算以内。"""
    result = render_metafile(basic_wmf(), size_hint=(10**10, 1))
    assert (result.width, result.height) == (8192, 1)
    assert result.diagnostics[0].code == "canvas_downscaled"


def test_size_hint_unsigned_boundary() -> None:
    """上限本身仍按画布预算降采样，超出 ABI 的值须在 Python 层拒绝。"""
    result = render_metafile(basic_wmf(), size_hint=((1 << 64) - 1, 1))
    assert (result.width, result.height) == (8192, 1)
    with pytest.raises(ValueError, match="64-bit"):
        render_metafile(basic_wmf(), size_hint=(1 << 64, 1))
