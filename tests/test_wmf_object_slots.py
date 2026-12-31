"""验证首空槽索引的公开句柄语义、删除边界与资源上限。"""

import struct

from _metafile_test_utils import build_placeable_wmf, wmf_record, wmf_rectangle

from metafile_render.parser import parse_metafile
from _record_ids import WmfRecord
from metafile_render.primitives import Color


def test_wmf_deleted_handles_reuse_in_order_and_keep_selected_objects() -> None:
    """真实记录按最小槽复用，删除不改变已选对象及 SaveDC 保存的对象引用。"""
    records = [
        wmf_record(WmfRecord.CREATEBRUSHINDIRECT, struct.pack("<HIH", 0, color, 0)) for color in (0x0000FF, 0x00FF00, 0xFF0000)
    ]
    records.extend([wmf_record(WmfRecord.SELECTOBJECT, struct.pack("<H", 2)), wmf_record(WmfRecord.SAVEDC)])
    records.extend(wmf_record(WmfRecord.DELETEOBJECT, struct.pack("<H", handle)) for handle in (2, 0, 0, 15, 65535))
    records.extend(
        wmf_record(WmfRecord.CREATEBRUSHINDIRECT, struct.pack("<HIH", 0, color, 0)) for color in (0x00FFFF, 0xFFFF00)
    )
    records.extend(
        [
            wmf_rectangle(10, 10, 50, 50),
            wmf_record(WmfRecord.SELECTOBJECT, struct.pack("<H", 0)),
            wmf_rectangle(20, 20, 60, 60),
            wmf_record(WmfRecord.RESTOREDC, struct.pack("<h", -1)),
            wmf_rectangle(30, 30, 70, 70),
            wmf_record(WmfRecord.SELECTOBJECT, struct.pack("<H", 2)),
            wmf_rectangle(40, 40, 80, 80),
        ]
    )
    document = parse_metafile(build_placeable_wmf(records))
    assert not document.diagnostics
    assert [command.brush.color for command in document.commands] == [
        Color(0, 0, 255),
        Color(255, 255, 0),
        Color(0, 0, 255),
        Color(0, 255, 255),
    ]
