"""验证 WMF/EMF 解析、渲染与资源边界。"""

import base64
import struct
from io import BytesIO
from pathlib import Path

import pptx
import pytest
from _metafile_test_utils import (
    basic_wmf,
    build_emf,
    build_placeable_wmf,
    emf_angle_arc,
    emf_arc_to,
    emf_begin_path,
    emf_close_figure,
    emf_create_brush,
    emf_create_pen,
    emf_end_path,
    emf_font,
    emf_intersect_clip_rect,
    emf_line_to,
    emf_move_to,
    emf_polybezier,
    emf_polyline_to,
    emf_record,
    emf_rectangle,
    emf_restoredc,
    emf_savedc,
    emf_select_object,
    emf_set_text_align,
    emf_set_world_transform,
    emf_stretch_dib,
    emf_stroke_and_fill_path,
    emf_stroke_path,
    emf_text,
    emfplus_comment,
    wmf_move_to,
    wmf_record,
    wmf_rectangle,
    wmf_set_map_mode,
    wmf_set_text_align,
    wmf_textout,
)
from PIL import Image

from metafile_render import (
    MetafileError,
    MetafileMalformedError,
    MetafileResourceLimitError,
    MetafileUnsupportedError,
    limits,
    render_metafile,
)
from metafile_render import _metafile_points as native
from metafile_render import parser as metafile_parser
from metafile_render.commands import DrawPathCommand, DrawTextCommand
from metafile_render.primitives import GraphicsPath, Rect


def _open_result(payload: bytes) -> Image.Image:
    """解码渲染结果并返回脱离 BytesIO 生命周期的 RGBA 图片。"""
    with Image.open(BytesIO(payload)) as image:
        image.load()
        return image.convert("RGBA")


def _basic_emf_records() -> list[bytes]:
    """返回覆盖画笔、画刷、文字和 DIB 的基础 EMF records。"""
    return [
        emf_create_pen(1, 0x00FF0000, width=2),
        emf_create_brush(2, 0x0000FF00),
        emf_select_object(1),
        emf_select_object(2),
        emf_rectangle(5, 5, 95, 95),
        emf_stretch_dib(),
        emf_font(3),
        emf_select_object(3),
        emf_text("EMF", 20, 50, dx=18),
    ]


def path_bounds(path: GraphicsPath) -> Rect:
    """从真实解析得到的控制点独立核验设备空间映射。"""
    xs, ys = zip(*(pt for segment in path.segments for pt in segment.points))
    return Rect(min(xs), min(ys), max(xs), max(ys))


def test_emf_renders_png_jpeg_and_safe_svg() -> None:
    """验证同一 EMF 可输出三种格式且 SVG 不含活动或外部内容。"""
    data = build_emf(_basic_emf_records())

    png = render_metafile(data, output_format="png", dpi=144, backend="replay")
    jpeg = render_metafile(data, output_format="jpeg", dpi=144, backend="replay")
    svg = render_metafile(data, output_format="svg", dpi=144, backend="replay")

    assert png.media_type == "image/png"
    assert png.data.startswith(b"\x89PNG\r\n\x1a\n")
    assert jpeg.media_type == "image/jpeg"
    assert jpeg.data.startswith(b"\xff\xd8\xff")
    assert svg.media_type == "image/svg+xml"
    assert svg.data.startswith(b'<svg xmlns="http://www.w3.org/2000/svg"')
    assert b"<script" not in svg.data
    assert b"http://" not in svg.data.replace(b"http://www.w3.org/2000/svg", b"")
    assert b"https://" not in svg.data
    assert (png.width, png.height) == (144, 144)
    assert not png.partial

    image = _open_result(png.data)
    assert image.getbbox() is not None
    assert image.getpixel((30, 30))[:3] == (255, 0, 0)
    assert image.getpixel((100, 30))[:3] == (0, 255, 0)
    assert image.getpixel((30, 110))[:3] == (0, 0, 255)
    assert image.getpixel((100, 110))[:3] == (255, 255, 255)
    # 字体会改变文字边缘像素；此处检查文字进入 SVG，定位和裁剪由专门测试覆盖。
    assert b"<text " in svg.data


def test_emf_save_restore_preserves_selected_objects_and_transform() -> None:
    """验证 SaveDC/RestoreDC 同时恢复 transform 与选中画刷。"""
    records = [
        emf_create_brush(1, 0x000000FF),
        emf_create_brush(2, 0x00FF0000),
        emf_select_object(1),
        emf_rectangle(0, 0, 20, 20),
        emf_savedc(),
        emf_set_world_transform((1, 0, 0, 1, 50, 0)),
        emf_select_object(2),
        emf_rectangle(0, 0, 20, 20),
        emf_restoredc(),
        emf_rectangle(25, 0, 45, 20),
    ]
    image = _open_result(render_metafile(build_emf(records), dpi=144, backend="replay").data)

    assert image.getpixel((14, 14))[0] > 200
    assert image.getpixel((50, 14))[0] > 200
    assert image.getpixel((86, 14))[2] > 200


def test_emf_to_records_append_to_one_path_figure_and_update_current_position() -> None:
    """验证 Path bracket 内 To records 连续追加且 CloseFigure 后新建 figure。"""
    data = build_emf(
        [
            emf_begin_path(),
            emf_move_to(10, 50),
            emf_polyline_to([(20, 50), (30, 50)]),
            emf_polybezier([(40, 50), (50, 50), (60, 50)], to=True),
            emf_close_figure(),
            emf_line_to(70, 70),
            emf_end_path(),
            emf_stroke_path(),
            emf_line_to(90, 90),
        ]
    )

    document = metafile_parser.parse_metafile(data, dpi=144)
    commands = [command for command in document.commands if isinstance(command, DrawPathCommand)]

    assert [segment.verb for segment in commands[0].path.segments] == ["M", "L", "L", "C", "Z", "M", "L"]
    assert commands[0].path.segments[5].points == ((60.0, 50.0),)
    assert commands[1].path.segments[0].points == ((70.0, 70.0),)


def test_emf_non_to_polybezier_does_not_change_gdi_current_position() -> None:
    """验证 PolyBezier 不像 PolyBezierTo 那样更新 DC current position。"""
    data = build_emf(
        [
            emf_move_to(5, 5),
            emf_begin_path(),
            emf_polybezier([(20, 20), (30, 0), (50, 0), (60, 20)], to=False),
            emf_end_path(),
            emf_stroke_path(),
            emf_line_to(10, 5),
        ]
    )

    document = metafile_parser.parse_metafile(data, dpi=144)
    commands = [command for command in document.commands if isinstance(command, DrawPathCommand)]

    assert commands[1].path.segments[0].points == ((5.0, 5.0),)


@pytest.mark.parametrize(
    "data",
    [
        build_emf(
            [
                emf_set_text_align(1),
                emf_move_to(10, 50),
                emf_text("first", 900, 900, dx=None),
                emf_text("second", 800, 800, dx=None),
            ]
        ),
        build_placeable_wmf(
            [
                wmf_set_text_align(1),
                wmf_move_to(10, 50),
                wmf_textout("first", 900, 900),
                wmf_textout("second", 800, 800),
            ]
        ),
    ],
    ids=["emf", "wmf"],
)
def test_updatecp_text_without_explicit_spacing_advances_current_position(data: bytes) -> None:
    """验证 EMF/WMF 无显式 spacing 的 TA_UPDATECP 文本不会相互覆盖。"""
    commands = [
        command for command in metafile_parser.parse_metafile(data, dpi=144).commands if isinstance(command, DrawTextCommand)
    ]

    assert len(commands) == 2
    assert commands[0].origin == (10.0, 50.0)
    assert commands[1].origin[0] > commands[0].origin[0]
    assert commands[1].origin[1] == pytest.approx(commands[0].origin[1])
    assert not commands[0].positions
    assert not commands[1].positions


@pytest.mark.parametrize(("text_align", "expected_x"), [(6, (40.0, 50.0)), (2, (30.0, 40.0))])
def test_explicit_spacing_applies_center_or_right_alignment_once(
    text_align: int,
    expected_x: tuple[float, float],
) -> None:
    """验证显式 DX 字符先按整串 alignment 平移，再从左侧 cell origin 绘制。"""
    import xml.etree.ElementTree as ET

    data = build_emf([emf_set_text_align(text_align), emf_text("AB", 50, 50, dx=10)])
    document = metafile_parser.parse_metafile(data, dpi=144)
    command = next(c for c in document.commands if isinstance(c, DrawTextCommand))
    result = render_metafile(data, output_format="svg", size_hint=(100, 100))
    nodes = list(ET.fromstring(result.data).iter("{http://www.w3.org/2000/svg}text"))
    assert command.advance_end == (70.0, 50.0)
    assert tuple(float(t.attrib["x"]) for t in nodes) == expected_x
    assert all(float(t.attrib["y"]) == 50 and t.attrib["text-anchor"] == "start" for t in nodes)


@pytest.mark.parametrize(("sweep_angle", "expected_end_y"), [(90.0, -10.0), (-90.0, 10.0)])
def test_emf_anglearc_uses_sweep_direction_and_updates_current_position(
    sweep_angle: float,
    expected_end_y: float,
) -> None:
    """验证 AngleArc 绘制起始连线、使用正确 sweep 方向并更新 current position。"""
    data = build_emf(
        [emf_angle_arc(0, 0, 10, 0.0, sweep_angle), emf_line_to(20, 20)],
        bounds=(-20, -20, 30, 30),
    )
    commands = [
        command for command in metafile_parser.parse_metafile(data, dpi=144).commands if isinstance(command, DrawPathCommand)
    ]

    assert len(commands[0].path.segments) == 14
    assert commands[0].path.segments[0].points == ((0.0, 0.0),)
    assert commands[0].path.segments[1].points == ((10.0, 0.0),)
    assert commands[0].path.segments[-1].points[0] == pytest.approx((0.0, expected_end_y))
    assert commands[1].path.segments[0].points[0] == pytest.approx((0.0, expected_end_y))


def test_emf_arcto_connects_current_position_to_projected_arc_endpoints() -> None:
    """验证 ArcTo 连接 current 与椭圆投影起点，并将 current 更新到投影终点。"""
    data = build_emf(
        [
            emf_move_to(10, 10),
            emf_arc_to((0, 0, 100, 100), (150, 50), (50, -100)),
            emf_line_to(80, 80),
        ]
    )
    commands = [
        command for command in metafile_parser.parse_metafile(data, dpi=144).commands if isinstance(command, DrawPathCommand)
    ]

    assert commands[0].path.segments[0].points == ((10.0, 10.0),)
    assert commands[0].path.segments[1].points[0] == pytest.approx((100.0, 50.0))
    assert commands[0].path.segments[-1].points[0] == pytest.approx((50.0, 0.0))
    assert commands[1].path.segments[0].points[0] == pytest.approx((50.0, 0.0))


def test_emf_stroke_and_fill_closes_every_open_figure() -> None:
    """验证 StrokeAndFillPath 在描边前显式闭合全部开放 figure。"""
    data = build_emf(
        [
            emf_begin_path(),
            emf_move_to(10, 10),
            emf_polyline_to([(40, 10), (40, 40)]),
            emf_move_to(60, 60),
            emf_polyline_to([(90, 60), (90, 90)]),
            emf_end_path(),
            emf_stroke_and_fill_path(),
        ]
    )

    command = next(
        command for command in metafile_parser.parse_metafile(data, dpi=144).commands if isinstance(command, DrawPathCommand)
    )

    assert [segment.verb for segment in command.path.segments] == ["M", "L", "L", "Z", "M", "L", "L", "Z"]


def test_placeable_wmf_renders_vector_content() -> None:
    """验证 placeable WMF 的 checksum、对象表和逻辑尺寸进入 PNG。"""
    result = render_metafile(basic_wmf(), dpi=144, backend="replay")
    image = _open_result(result.data)

    assert result.source_format == "wmf"
    assert (result.width, result.height) == (144, 144)
    assert not result.partial
    assert image.getbbox() is not None
    assert image.getpixel((72, 72))[1] > 150


def test_wmf_roundrect_uses_record_parameter_order() -> None:
    """验证 META_ROUNDRECT 按 Height/Width/Bottom/Right/Top/Left 解码。"""
    payload = struct.pack("<hhhhhh", 100, 300, 900, 800, 200, 100)
    document = metafile_parser.parse_metafile(build_placeable_wmf([wmf_record(0x061C, payload)]), dpi=144)
    command = next(command for command in document.commands if isinstance(command, DrawPathCommand))

    assert path_bounds(command.path) == Rect(100.0, 200.0, 800.0, 900.0)
    assert command.path.segments[0].points == ((250.0, 200.0),)


@pytest.mark.parametrize("text_align", [2, 6], ids=["right", "center"])
def test_standard_wmf_fallback_bounds_include_aligned_text(text_align: int) -> None:
    """验证无 placeable header 时 CENTER/RIGHT 文本 bounds 不会从 origin 单向向右估算。"""
    standard_wmf = build_placeable_wmf([wmf_set_text_align(text_align), wmf_textout("AB", 100, 50)])[22:]

    document = metafile_parser.parse_metafile(standard_wmf, dpi=144)

    assert document.bounds.left < 100.0
    if text_align == 2:
        assert document.bounds.right == pytest.approx(100.0)
    else:
        assert (document.bounds.left + document.bounds.right) / 2.0 == pytest.approx(100.0)


@pytest.mark.parametrize(
    ("map_mode", "millimeters_per_unit"),
    [(2, 0.1), (3, 0.01), (4, 0.254), (5, 0.0254), (6, 25.4 / 1440.0)],
    ids=["lometric", "himetric", "loenglish", "hienglish", "twips"],
)
def test_fixed_wmf_map_modes_use_documented_physical_units(map_mode: int, millimeters_per_unit: float) -> None:
    """验证固定 map mode 已按 Windows 定义的毫米或英寸单位换算，防止误改 2.54 倍。"""
    data = build_placeable_wmf([wmf_set_map_mode(map_mode), wmf_rectangle(0, 0, 100, 100)])
    document = metafile_parser.parse_metafile(data, dpi=144)
    command = next(command for command in document.commands if isinstance(command, DrawPathCommand))
    bounds = path_bounds(command.path)

    assert bounds is not None
    expected = 100 * millimeters_per_unit * (144 / 25.4)
    assert abs(bounds.width) == pytest.approx(expected)
    assert abs(bounds.height) == pytest.approx(expected)


def test_vector_only_metafile_uses_4x_antialiasing_and_2x_svg_fallback() -> None:
    """验证矢量公式保持逻辑尺寸，同时使用 4× 栅格和 2× DOCX fallback。"""
    document = metafile_parser.parse_metafile(basic_wmf(), dpi=144)
    svg = render_metafile(basic_wmf(), output_format="svg", dpi=144, backend="replay").data
    fallback, logical_width, logical_height = _svg_fallback(svg)

    assert document.width == 144 and document.height == 144
    assert (logical_width, logical_height) == (144, 144)
    with Image.open(BytesIO(fallback)) as image:
        assert image.size == (288, 288)
        assert image.info["dpi"][0] == pytest.approx(192, abs=1)


def test_emfplus_dual_uses_emf_fallback_and_empty_only_is_rejected() -> None:
    """验证 EMF+ Dual 播放 EMF fallback，Only 返回稳定不支持错误。"""
    records = [emfplus_comment(dual=True), emf_create_brush(1, 0x0000FF00), emf_select_object(1), emf_rectangle(5, 5, 95, 95)]
    dual = render_metafile(build_emf(records), dpi=144, backend="replay")

    assert dual.emfplus_mode == "dual"
    assert _open_result(dual.data).getbbox() is not None

    only_data = build_emf([emfplus_comment(dual=False), emf_rectangle(5, 5, 95, 95)])
    with pytest.raises(MetafileUnsupportedError, match=r"EMF\+ Only"):
        render_metafile(only_data, dpi=144, backend="replay")


def test_unknown_drawing_record_keeps_partial_result() -> None:
    """验证未知绘图 record 被跳过但其他内容继续输出。"""
    data = build_emf([emf_record(118, b"\x00" * 16), emf_rectangle(5, 5, 95, 95)])
    result = render_metafile(data, dpi=144, backend="replay")

    assert result.partial
    assert any(diagnostic.code == "unsupported_emf_record" for diagnostic in result.diagnostics)
    assert _open_result(result.data).getbbox() is not None


def test_malformed_record_and_emf_signature_fail_closed() -> None:
    """验证截断 record 与伪造签名均返回稳定 malformed 错误。"""
    valid = bytearray(build_emf([emf_rectangle(5, 5, 95, 95)]))
    valid[92:96] = (0x7FFFFFFC).to_bytes(4, "little")
    with pytest.raises(MetafileMalformedError):
        render_metafile(bytes(valid), dpi=144, backend="replay")
    with pytest.raises(MetafileMalformedError):
        render_metafile(b"not-a-metafile", dpi=144, backend="replay")


def test_canvas_is_downscaled_to_fixed_pixel_budget() -> None:
    """验证巨大物理 frame 只会触发等比缩放而不会分配无界画布。"""
    data = build_emf([emf_rectangle(0, 0, 100, 100)], frame=(0, 0, 254000, 254000))
    result = render_metafile(data, dpi=144, backend="replay")

    assert result.width * result.height <= 16_000_000
    assert max(result.width, result.height) <= 8192
    assert any(diagnostic.code == "canvas_downscaled" for diagnostic in result.diagnostics)


def test_fixed_record_point_and_state_limits_are_enforced() -> None:
    """验证点数和 SaveDC 深度使用 metafile 专属固定安全预算。"""
    polygon_payload = bytes(16) + struct.pack("<I", limits.MAX_POINTS_PER_RECORD + 1)
    with pytest.raises(MetafileResourceLimitError, match="max_points_per_record"):
        render_metafile(build_emf([emf_record(3, polygon_payload)]))
    with pytest.raises(MetafileResourceLimitError, match="max_state_depth"):
        render_metafile(build_emf([emf_savedc()] * (limits.MAX_STATE_DEPTH + 1)))
    oversized_dib = bytearray(emf_stretch_dib())
    oversized_dib[84:88] = (100_000).to_bytes(4, "little", signed=True)
    oversized_dib[88:92] = (100_000).to_bytes(4, "little", signed=True)
    with pytest.raises(MetafileResourceLimitError, match="DIB dimensions"):
        render_metafile(build_emf([bytes(oversized_dib)]), dpi=144, backend="replay")


def test_clip_stack_and_render_work_use_fixed_budgets() -> None:
    """用真实输入触发单链和文档累计上限，不通过替换常量模拟失败。"""
    clip = emf_intersect_clip_rect(0, 0, 100, 100)
    rect = emf_rectangle(1, 1, 10, 10)
    n = limits.MAX_CLIP_OPERATIONS
    with pytest.raises(MetafileResourceLimitError, match="max_clip_operations"):
        metafile_parser.parse_metafile(build_emf([clip] * (n + 1) + [rect]))
    with pytest.raises(MetafileResourceLimitError, match="max_total_clip_operations"):
        metafile_parser.parse_metafile(build_emf([clip] * n + [rect] * (limits.MAX_TOTAL_CLIP_OPERATIONS // n + 1)))
    doc = metafile_parser.parse_metafile(build_emf([clip, rect]))
    assert len(doc.commands) == 1 and len(doc.commands[0].clip) == 1


def test_svg_text_escapes_markup_characters() -> None:
    """验证 EMF 文字无法把脚本或 XML 标签注入 SVG。"""
    data = build_emf([emf_font(1), emf_select_object(1), emf_text("<script>&", 5, 30)])
    svg = render_metafile(data, output_format="svg", dpi=144, backend="replay").data

    assert b"<script>" not in svg
    assert b"&lt;" in svg
    assert b"&gt;" in svg
    assert b"&amp;" in svg
    assert svg.index(b"<rect") < svg.index(b"<text")


def test_raster_operations_use_exact_bitwise_channels() -> None:
    """验证常见 ROP2/ROP3 不使用颜色明暗近似替代位运算。"""
    destination = bytes((0x0F, 0x55, 0xAA))
    source = bytes((0x33, 0x0F, 0xF0))

    assert native.bitwise_channel_bytes(destination, source, "xor") == bytes((0x3C, 0x5A, 0x5A))
    assert native.bitwise_channel_bytes(destination, source, "and") == bytes((0x03, 0x05, 0xA0))
    assert native.bitwise_channel_bytes(destination, source, "or") == bytes((0x3F, 0x5F, 0xFA))
    assert native.bitwise_channel_bytes(destination, source, "not_source") == bytes((0xCC, 0xF0, 0x0F))
    assert native.bitwise_channel_bytes(destination, source, "not_xor") == bytes((0xC3, 0xA5, 0xA5))


@pytest.mark.parametrize("data", [build_emf([emf_rectangle(5, 5, 95, 95)]), basic_wmf()])
def test_every_truncated_prefix_fails_without_unexpected_exception(data: bytes) -> None:
    """验证每个截断位置都只产生稳定格式错误，不泄漏 struct/Pillow 异常。"""
    for size in range(len(data)):
        with pytest.raises(MetafileError):
            render_metafile(data[:size], dpi=144, backend="replay")


@pytest.mark.parametrize("name", ["docx-icon.emf", "generic-icon.emf", "pptx-icon.emf", "xlsx-icon.emf"])
def test_real_python_pptx_emf_icons_render_without_partial_result(name: str) -> None:
    """验证依赖包内真实 Office EMF 图标的文字、alpha 和裁剪组合。"""
    template = Path(pptx.__file__).resolve().parent / "templates" / name
    result = render_metafile(template.read_bytes(), dpi=144, backend="replay")
    image = _open_result(result.data)

    assert not result.partial
    assert all(diagnostic.code == "font_substituted" and diagnostic.level == "info" for diagnostic in result.diagnostics)
    assert image.width >= 100
    assert image.height >= 90
    assert image.getbbox() is not None
    assert image.getchannel("A").getextrema()[1] == 255


def _svg_fallback(payload: bytes) -> tuple[bytes, int, int]:
    """读取测试生成 SVG 的固定 PNG 元数据并检查公共输出标记。"""
    import xml.etree.ElementTree as ET

    root = ET.fromstring(payload)
    assert root.get("data-metafile-render") == "wmf-emf"
    metadata = root.find("{http://www.w3.org/2000/svg}metadata")
    assert metadata is not None
    assert metadata.get("id") == "metafile-render-raster-fallback"
    assert metadata.get("data-mime") == "image/png"
    return base64.b64decode(metadata.text or "", validate=True), int(root.get("width", "")), int(root.get("height", ""))
