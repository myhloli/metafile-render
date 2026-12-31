"""仅使用原版参考进程生成不可与产品相连的渲染验收数据。"""

from pathlib import Path
from typing import Any
import os
from dataclasses import asdict
from hashlib import sha256
import json
import sys
from time import perf_counter

base = Path(__file__).resolve().parents[2] / "review-artifacts/rust-port"
root = base / "generated-run" if os.environ.get("MF_SUITE") == "generated" else base


def bytes_marker(data: bytes) -> dict[str, Any]:
    """用摘要保留命令级图片身份，控制参考数据体积。"""
    if isinstance(data, bytes):
        return {"bytes": len(data), "sha256": sha256(data).hexdigest()}
    raise TypeError(type(data))


def save(path: Path, value: Any) -> None:
    """保存机器可读的参照细节。"""
    path.write_text(json.dumps(value, ensure_ascii=False, default=bytes_marker, separators=(",", ":")))


def main() -> None:
    """逐图元记录完整指令、各编码的公开结果与拒绝原因。"""
    sys.path.insert(0, str(base / "source/src"))
    from metafile_render import render_metafile, MetafileError
    from metafile_render.parser import parse_metafile

    corpus = root / "corpus"
    m = json.loads((corpus / "manifest.json").read_text())
    assets = {a["sha256"]: a for a in m["assets"]}
    target = root / "reference"
    target.mkdir(exist_ok=False)
    index = []
    for c in m["cases"]:
        key = c["asset"]
        item = assets[key]
        data = (corpus / item["input_file"]).read_bytes()
        assert sha256(data).hexdigest() == key
        path = target / key
        path.mkdir()
        options = c["kwargs"].copy()
        options.pop("output_format", None)
        if options.get("size_hint") is not None:
            options["size_hint"] = tuple(options["size_hint"])
        record = {"key": key, "path": item["input_file"], "options": options, "names": c["origins"], "results": {}}
        try:
            doc = parse_metafile(data, dpi=options.get("dpi") or 200, size_hint=options.get("size_hint"))
        except MetafileError as e:
            record["parse_error"] = {"code": e.code, "message": str(e)}
        else:
            ir = asdict(doc)
            for cmd, value in zip(doc.commands, ir["commands"], strict=True):
                value["type"] = type(cmd).__name__
            save(path / "commands.json", ir)
            record["commands"] = len(doc.commands)
        for fmt in ("svg", "png", "jpeg", "webp"):
            t = perf_counter()
            try:
                res = render_metafile(data, output_format=fmt, **options)
            except MetafileError as e:
                out = {"error": {"code": e.code, "message": str(e)}}
            else:
                (path / ("image." + fmt)).write_bytes(res.data)
                out = asdict(res)
                out.pop("data")
            record["results"][fmt] = {"outcome": out, "elapsed": perf_counter() - t}
        index.append(record)
        print(len(index), key[:9], record.get("commands", record.get("parse_error")), flush=True)
        save(path / "record.json", record)
    save(target / "summary.json", index)


if __name__ == "__main__":
    main()
