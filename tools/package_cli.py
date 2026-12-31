"""将独立命令行和随附声明打包，解压后校验版本并实际转换样本。"""

from __future__ import annotations

import argparse
import base64
import json
import os
import shutil
import subprocess
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def main() -> None:
    """用原生运行器验证打包后的命令行，不依赖 Python 扩展或外部转换工具。"""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform")
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    version = tomllib.loads((ROOT / "rust/core/Cargo.toml").read_text())["package"]["version"]
    name = f"metafile-render-{version}-{args.platform}"
    binary = "metafile-render.exe" if os.name == "nt" else "metafile-render"
    args.output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as folder:
        work = Path(folder)
        package = work / name
        package.mkdir()
        shutil.copy2(ROOT / "rust/target/release" / binary, package / binary)
        shutil.copy2(ROOT / "LICENSE", package)
        for notice in ("NOTICE", "Pillow-LICENSE", "Adobe-Symbol.txt"):
            shutil.copy2(ROOT / "rust/core/fonts" / notice, package)
        with (ROOT / "rust/core/tests/v042.jsonl").open(encoding="utf-8") as stream:
            sample = base64.b64decode(json.loads(next(stream))["data"], validate=True)
        (package / "rectangle.wmf").write_bytes(sample)
        archive = shutil.make_archive(str(args.output.resolve() / name), "zip" if os.name == "nt" else "gztar", work, name)
        unpacked = work / "unpacked"
        shutil.unpack_archive(archive, unpacked)
        cli = unpacked / name / binary
        env = dict(os.environ, PATH="")
        assert subprocess.check_output([cli, "--version"], text=True, env=env).strip() == f"metafile-render {version}"
        for ext in ("svg", "png", "jpeg", "webp"):
            target = unpacked / f"result.{ext}"
            subprocess.run([cli, cli.parent / "rectangle.wmf", "-o", target], check=True, env=env)
            assert target.stat().st_size > 0


if __name__ == "__main__":
    main()
