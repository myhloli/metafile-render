"""独立安装后核对真实 Python 绑定与 Rust SDK、无 Python 路径的 CLI。"""

from __future__ import annotations
from dataclasses import asdict
from hashlib import sha256
from pathlib import Path
import importlib.util
import json
import subprocess
import sys
import tempfile
from typing import Any
import metafile_render as mf
from metafile_render.parser import parse_metafile

repo = Path(__file__).resolve().parents[2]
root = repo / "review-artifacts/rust-port"
cli = repo / "rust/target/release/metafile-render"


def binary(data: bytes) -> dict[str, Any]:
    """将内嵌数据转换为参考指纹。"""
    return {"bytes": len(data), "sha256": sha256(data).hexdigest()}


def verify(suite: Path, command_line: bool) -> dict[str, int]:
    """所有字段逐项核对，已编码成功的文件须和同一 Rust 库生成的字节完全相同。"""
    count = 0
    cases = json.loads((suite / "reference/summary.json").read_text())
    with tempfile.TemporaryDirectory() as name:
        for case in cases:
            key = case["key"]
            base = suite / "candidate"
            path = suite / "corpus" / case["path"]
            options = case["options"].copy()
            params = []
            if options.get("size_hint"):
                options["size_hint"] = tuple(options["size_hint"])
                params = ["--size", *map(str, options["size_hint"])]
            data = path.read_bytes()
            assert sha256(data).hexdigest() == key
            try:
                doc = parse_metafile(data, dpi=options["dpi"], size_hint=options.get("size_hint"))
            except mf.MetafileError as exc:
                ir = {"error": {"message": str(exc), "code": exc.code}}
            else:
                ir = asdict(doc)
                for cmd, value in zip(doc.commands, ir["commands"], strict=True):
                    value["type"] = type(cmd).__name__
            assert json.loads(json.dumps(ir, default=binary)) == json.loads((base / f"{key}.json").read_text()), key
            for fmt, expected in json.loads((base / key / "record.json").read_text()).items():
                count += 1
                target = Path(name) / ("output." + fmt)
                target.unlink(missing_ok=True)
                try:
                    result = mf.render_metafile(data, output_format=fmt, **options)
                except mf.MetafileError as e:
                    assert expected["outcome"] == {"error": {"code": e.code, "message": str(e)}}, (key, fmt)
                    blob = None
                else:
                    fields = asdict(result)
                    blob = fields.pop("data")
                    assert expected["outcome"] == json.loads(json.dumps(fields)), (key, fmt)
                    assert blob == (base / key / f"image.{fmt}").read_bytes(), (key, fmt)
                if command_line:
                    code = subprocess.run(
                        [
                            str(cli),
                            str(path),
                            "-o",
                            str(target),
                            "--dpi",
                            str(options["dpi"]),
                            "--backend",
                            options["backend"],
                            *params,
                        ],
                        capture_output=True,
                        env={"PATH": "/nonexistent", "HOME": str(Path.home())},
                    )
                    if blob is None:
                        assert code.returncode == 1 and not target.exists(), (key, code)
                    else:
                        assert code.returncode == 0 and target.read_bytes() == blob, (key, code)
    return {"inputs": len(cases), "bindings": count, "cli": count if command_line else 0}


def main() -> None:
    """验收进程不安装旧版的图像、剪裁和调用方包。"""
    assert Path(mf.__file__).resolve().is_relative_to(Path(sys.prefix).resolve())
    assert all(importlib.util.find_spec(p) is None for p in ("PIL", "pyclipper", "docvortex"))
    summary = [verify(root, True), verify(root / "generated-run", False)]
    print(summary)
    (root / "bindings-diff.json").write_text(json.dumps(summary, indent=2))


if __name__ == "__main__":
    main()
