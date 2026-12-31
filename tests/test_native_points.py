"""验证 Rust 点列解码、数值结果及与原 Python 语义的衔接。"""

import math
import struct

import pytest


from metafile_render.primitives import Matrix

from metafile_render import _metafile_points as native


@pytest.mark.parametrize("compact", [False, True])
@pytest.mark.parametrize("matrix", [Matrix(), Matrix(a=-1.25, b=0.125, c=0.5, d=2.0, e=3.25, f=-7.0)])
def test_native_points_match_python_double_operations(compact: bool, matrix: Matrix) -> None:
    """符号边界和非整数矩阵保持 Python double 的运算顺序与返回终点。"""
    bound = 32767 if compact else 2147483647
    points = [(-bound - 1, bound), (0, 0), (1, -1), (1023, 4096)]
    layout = "<2h" if compact else "<2i"
    payload = b"prefix" + b"".join(struct.pack(layout, *point) for point in points)
    result, last = native.decode_transform_points(
        payload, 6, len(points), compact, (matrix.a, matrix.b, matrix.c, matrix.d, matrix.e, matrix.f)
    )
    assert result == [(matrix.a * x + matrix.c * y + matrix.e, matrix.b * x + matrix.d * y + matrix.f) for x, y in points]
    assert last == points[-1]


def test_empty_native_batch_does_not_validate_unused_matrix() -> None:
    """零点批次不会提前检查本来没有使用的矩阵。"""
    assert native.decode_transform_points(b"", 0, 0, True, (math.nan, 0, 0, 1, 0, 0)) == ([], None)


@pytest.mark.parametrize("offset,count,compact", [(1, 1, True), (0, 2, True), (0, 1, False), (0, 1000001, True)])
def test_native_rejects_bad_ranges_before_allocation(offset: int, count: int, compact: bool) -> None:
    """越界长度或点数上限必须在生成大点列前拒绝。"""
    with pytest.raises(ValueError):
        native.decode_transform_points(b"\0" * 4, offset, count, compact, (1, 0, 0, 1, 0, 0))


@pytest.mark.parametrize("matrix", [(math.inf, 0, 0, 1, 0, 0), (math.nan, 0, 0, 1, 0, 0), (1e12, 0, 0, 1, 0, 0)])
def test_native_rejects_nonfinite_or_excessive_coordinates(matrix: tuple[float, ...]) -> None:
    """矩阵或结果超限时交回 Python 调用层重演公开错误。"""
    with pytest.raises(ValueError):
        native.decode_transform_points(struct.pack("<hh", 2, 0), 0, 1, True, matrix)


def test_native_build_has_protocol_and_profile() -> None:
    """原生发行物必须携带可核验的接口和构建模式。"""
    assert native.PROTOCOL_VERSION == 4
    assert native.BUILD_PROFILE in {"debug", "release"}
