"""验证公开输出格式、WebP 编码和 API 参数边界。"""

from io import BytesIO

import pytest
from _metafile_test_utils import basic_wmf
from PIL import Image

from metafile_render import render_metafile


def test_webp_preserves_alpha_and_uses_lossy_quality_90() -> None:
    """从实际渲染图验证 WebP 透明度、尺寸和编码参数，允许有损 RGB 差异。"""
    payload = basic_wmf()
    result = render_metafile(payload, output_format="webp", dpi=144, backend="replay")
    assert result.output_format == "webp"
    assert result.media_type == "image/webp"
    assert result.data[:4] == b"RIFF" and result.data[8:12] == b"WEBP"
    assert b"VP8 " in result.data and b"VP8L" not in result.data
    with (
        Image.open(BytesIO(result.data)) as webp,
        Image.open(BytesIO(render_metafile(payload, dpi=144, backend="replay").data)) as png,
    ):
        assert webp.size == png.size == (result.width, result.height)
        assert webp.convert("RGBA").getchannel("A").tobytes() == png.convert("RGBA").getchannel("A").tobytes()
        assert webp.convert("RGBA").getchannel("A").getextrema() == (0, 255)
        assert webp.convert("RGB").getpixel((72, 72))[1] > 150


@pytest.mark.parametrize("output_format", ["jpg", "pdf", "", "WEBP"])
def test_api_rejects_unknown_format(output_format: str) -> None:
    """公开 API 只接受规范输出类型，别名由 CLI 扩展名层处理。"""
    with pytest.raises(ValueError, match="unsupported metafile output format"):
        render_metafile(basic_wmf(), output_format=output_format, dpi=144, backend="replay")  # type: ignore[arg-type]


@pytest.mark.parametrize("dpi", [0, 1201, 1.5])
def test_api_rejects_invalid_dpi(dpi: int | float) -> None:
    """无效分辨率在进入回放前被拒绝。"""
    with pytest.raises(ValueError, match="dpi must"):
        render_metafile(basic_wmf(), dpi=dpi, backend="replay")  # type: ignore[arg-type]
