"""验证没有普通绘制流的 Dual、嵌套 EMF 及设备坐标裁剪。"""

import struct
from io import BytesIO
from typing import Any

import pytest
from PIL import Image
from _emfplus_test_utils import VERSION, fill_rect, plus_comment, plus_file, plus_header, plus_object, plus_record
from _metafile_test_utils import build_emf, emf_create_brush, emf_record, emf_rectangle, emf_select_object
from metafile_render import MetafileMalformedError, MetafileResourceLimitError, limits, render_metafile
from metafile_render.parser import parse_metafile


def picture(data: bytes, *, dpi: int = 100) -> Image.Image:
    """回读绑定返回的实际 PNG，避免仅按指令数量判断成功。"""
    with Image.open(BytesIO(render_metafile(data, dpi=dpi).data)) as im:
        return im.convert("RGBA")


def pixel(im: Image.Image, at: tuple[int, int]) -> tuple[int, ...]:
    """仅允许从完整回读的四通道图像取样。"""
    value = im.getpixel(at)
    assert isinstance(value, tuple) and len(value) == 4
    return value


def dual(*records: bytes) -> bytes:
    """构造外框大于绘图区域、没有 GDI 备份的 Dual。"""
    body = plus_comment([plus_header(dual=True), *records, plus_record(0x4002)])
    return build_emf([body], bounds=(-50, -50, 150, 150))


def wrap(data: bytes, *, kind: int = 4, split: bool = False) -> bytes:
    """把一份独立图元设为图像对象，按像素源框和三个目标点绘制。"""
    raw = struct.pack("<IIII", VERSION, 2, kind, len(data)) + data
    if split:
        # 真实导出器有时在最后一段仍保留 C 位。总长度是完整对象的硬边界。
        parts = [plus_record(0x4008, struct.pack("<I", len(raw)) + part, 0x8500) for part in (raw[:96], raw[96:])]
    else:
        parts = [plus_object(0, 5, raw)]
    draw = plus_record(0x401B, struct.pack("<II4fI6f", 0xFFFFFFFF, 2, 0, 0, 100, 100, 3, 0, 0, 100, 0, 0, 100))
    return dual(*parts, draw)


def test_comment_only_dual_uses_physical_frame() -> None:
    """实际绘制选取 EMF+，仍应报告文件声明的 Dual 类型。"""
    data = dual(fill_rect())
    doc = parse_metafile(data, dpi=100)
    assert doc.emfplus_mode == "dual"
    assert len(doc.commands) == 1
    im = picture(data)
    assert pixel(im, (14, 14)) == (255, 0, 0, 255)
    assert pixel(im, (42, 42))[3] == 0


def test_nested_metafile_stream_selection() -> None:
    """嵌入对象类型规定 Only 时遵守该声明，普通 Dual 则只绘制 GDI。"""
    fallback = [emf_create_brush(1, 0x0000FF00), emf_select_object(1), emf_rectangle(60, 60, 80, 80)]
    child = build_emf([plus_comment([plus_header(dual=True), fill_rect(), plus_record(0x4002)]), *fallback])
    only = picture(wrap(child, kind=4))
    mixed = picture(wrap(child, kind=5))
    assert pixel(only, (20, 20)) == (255, 0, 0, 255)
    assert pixel(only, (70, 70))[3] == 0
    assert pixel(mixed, (20, 20))[3] == 0
    assert pixel(mixed, (70, 70)) == (0, 255, 0, 255)


@pytest.mark.parametrize("dpi", [100, 200])
def test_nested_extent_and_continuation(dpi: int) -> None:
    """两层分片图元按参考设备矩形绘制，输出 DPI 不能反复放大源裁剪。"""
    data = wrap(wrap(plus_file([fill_rect()]), split=True), split=True)
    im = picture(data, dpi=dpi)
    assert im.size == (dpi, dpi)
    assert pixel(im, (dpi // 5, dpi // 5)) == (255, 0, 0, 255)
    assert pixel(im, (dpi // 2, dpi // 2))[3] == 0


def test_getdc_transform_is_not_applied_twice() -> None:
    """GetDC 内的 EMR_MODIFYWORLDTRANSFORM 已携带平移量，后续 EMF+ 仍保持各自的状态。"""
    matrix = struct.pack("<6f", 1, 0, 0, 1, 30, 0)
    data = build_emf(
        [
            plus_comment([plus_header(), plus_record(0x402A, matrix), plus_record(0x4004)]),
            emf_record(36, matrix + struct.pack("<I", 2)),
            emf_create_brush(1, 0x0000FF00),
            emf_select_object(1),
            emf_rectangle(10, 10, 30, 30),
            plus_comment([fill_rect(rect=(10, 40, 20, 20)), plus_record(0x4002)]),
        ]
    )
    im = picture(data)
    assert pixel(im, (50, 20)) == (0, 255, 0, 255)
    assert pixel(im, (80, 20))[3] == 0
    assert pixel(im, (50, 50)) == (255, 0, 0, 255)


def test_rectangular_region_intersection_and_reset() -> None:
    """两个矩形的交集限制绘图，无限区域替换该裁剪后可重新绘制。"""
    rect = 0x10000000
    nodes = struct.pack("<IIII4fI4f", VERSION, 2, 1, rect, 10, 10, 30, 30, rect, 20, 20, 30, 30)
    reset = struct.pack("<III", VERSION, 0, 0x10000003)
    data = plus_file(
        [
            plus_object(0, 4, nodes),
            plus_record(0x4034),
            fill_rect(rect=(0, 0, 90, 90)),
            plus_object(0, 4, reset),
            plus_record(0x4034),
            fill_rect(0xFF0000FF, (60, 60, 15, 15)),
        ]
    )
    im = picture(data)
    assert pixel(im, (30, 30)) == (255, 0, 0, 255)
    assert pixel(im, (15, 30))[3] == pixel(im, (45, 30))[3] == 0
    assert pixel(im, (70, 70)) == (0, 0, 255, 255)


@pytest.mark.parametrize("nodes", [(0, 1), (1, 0x10000003, 0x10000003)])
def test_bad_region_structure(nodes: tuple[int, ...]) -> None:
    """未闭合的交集、根节点之外的多余节点都不能被当作全域。"""
    data = struct.pack("<I", VERSION) + b"".join(struct.pack("<I", n) for n in nodes)
    with pytest.raises(MetafileMalformedError):
        parse_metafile(plus_file([plus_object(0, 4, data), plus_record(0x4034), fill_rect()]), dpi=100)


def test_nested_depth_and_sibling_budget() -> None:
    """达到深度后不得继续递归，兄弟对象即便覆盖同一个槽也共用累计预算。"""
    child = plus_file([fill_rect()])
    data = child
    for _ in range(limits.MAX_EMF_DEPTH):
        data = wrap(data)
    assert pixel(picture(data), (20, 20))[0] == 255
    with pytest.raises(MetafileResourceLimitError, match="depth"):
        parse_metafile(wrap(data), dpi=100)
    entry = plus_object(0, 5, struct.pack("<IIII", VERSION, 2, 4, len(child)) + child)
    with pytest.raises(MetafileResourceLimitError, match="count"):
        parse_metafile(plus_file([entry] * (limits.MAX_CHILDREN + 1)), dpi=100)


def test_incomplete_embedded_object_is_rejected() -> None:
    """对象声明不能越过本记录，也不允许由后续绘制记录补足。"""
    child = plus_file([fill_rect()])
    entry = plus_object(0, 5, struct.pack("<IIII", VERSION, 2, 4, len(child) + 4) + child)
    with pytest.raises(MetafileMalformedError):
        parse_metafile(plus_file([entry, fill_rect()]), dpi=100)


def tiled_gradient(*, center: float = 25, handle: float = 13.807, middle: float = 0.5, flags: int = 9) -> bytes:
    """以四段三次曲线构造红心蓝边的画刷，覆盖四个相邻单元。"""
    points = [
        (50, 25),
        (50, 25 + handle),
        (25 + handle, 50),
        (25, 50),
        (25 - handle, 50),
        (0, 25 + handle),
        (0, 25),
        (0, 25 - handle),
        (25 - handle, 0),
        (25, 0),
        (25 + handle, 0),
        (50, 25 - handle),
        (50, 25),
    ]
    boundary = struct.pack("<III", VERSION, 13, 0) + b"".join(struct.pack("<ff", *p) for p in points)
    boundary += bytes([0] + [3] * 11 + [0x83]) + bytes(3)
    data = struct.pack("<IIIIIffIII", VERSION, 3, flags, 3, 0xFFFF0000, center, 25, 1, 0xFF0000FF, len(boundary))
    data += boundary + struct.pack("<I6f", 3, 0, middle, 1, 0, 0.25, 1)
    return plus_file([plus_object(0, 1, data), fill_rect(0, (5, 5, 90, 90), inline=False)])


def test_centered_ellipse_gradient_preserves_blend_and_gaps() -> None:
    """测量重复间距、非线性混合权重以及边缘和外部的透明像素。"""
    data = tiled_gradient()
    assert not parse_metafile(data).partial
    im = picture(data)
    for x, y in ((25, 25), (75, 25), (25, 75), (75, 75)):
        assert pixel(im, (x, y))[0] > 220
    r, _, b, a = pixel(im, (37, 25))
    assert 45 < r < 85 and 170 < b < 210 and a == 255
    assert pixel(im, (49, 49))[3] == 0 and pixel(im, (2, 25))[3] == 0
    svg = render_metafile(data, output_format="svg").data
    assert b"<clipPath" in svg and b"data:image/png;base64," in svg


@pytest.mark.parametrize("options", [{"center": 21.0}, {"handle": 8.0}, {"middle": 1.5}, {"flags": 11}])
def test_uncertain_gradient_shape_keeps_diagnostic(options: dict[str, Any]) -> None:
    """偏心、非椭圆、非法位置和带变换的画刷不得被套用标准圆形模型。"""
    doc = parse_metafile(tiled_gradient(**options))
    assert doc.partial
    assert any(d.code == "emfplus_brush_approximation" for d in doc.diagnostics)
