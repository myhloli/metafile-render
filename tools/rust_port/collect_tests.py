"""仅在冻结源码上运行原始套件，收集真实进入渲染和解析 API 的合成输入。"""

import sys
import json
from pathlib import Path
from hashlib import sha256
from functools import wraps
from typing import Any
import os

root = Path(__file__).resolve().parents[2] / "review-artifacts/rust-port"
source = root / "source"


def main() -> int:
    """原始测试先检查旧行为，独立重放时去掉模拟和替换，逐文件比较同一输入。"""
    sys.path.insert(0, str(source / "src"))
    os.chdir(source)
    import metafile_render as meta
    import metafile_render.api as api
    import metafile_render.parser as parser
    import pytest

    path = root / "generated-run/corpus"
    (path / "inputs").mkdir(parents=True, exist_ok=True)
    assets: dict[str, Any] = {}
    cases: dict[str, Any] = {}

    def observe(original: Any) -> Any:
        """保留参数、异常和结果，额外保存可复现的输入二进制。"""

        @wraps(original)
        def collect(data: bytes, *args: Any, **kwargs: Any) -> Any:
            """测试中的替换后端和动态限额均不进入冻结语料参数。"""
            if isinstance(data, bytes) and 0 <= len(data) <= 1024 * 1024 * 8:
                key = sha256(data).hexdigest()
                test = os.environ.get("PYTEST_CURRENT_TEST", "")
                name = f"inputs/{key}.bin"
                if key not in assets:
                    (path / name).write_bytes(data)
                    assets[key] = {"sha256": key, "input_file": name}
                    cases[key] = {
                        "asset": key,
                        "kwargs": {"dpi": 200, "size_hint": [128, 96], "backend": "replay"},
                        "origins": [],
                    }
                if test not in cases[key]["origins"]:
                    cases[key]["origins"].append(test)
            return original(data, *args, **kwargs)

        return collect

    meta.render_metafile = api.render_metafile = observe(api.render_metafile)
    parser.parse_metafile = api.parse_metafile = observe(parser.parse_metafile)
    code = pytest.main(["-q", "-p", "no:cacheprovider", "--tb=short", "tests"])
    manifest = {"assets": list(assets.values()), "cases": list(cases.values())}
    (path / "manifest.json").write_text(json.dumps(manifest, indent=2, ensure_ascii=False))
    print("collected", len(cases))
    return code


if __name__ == "__main__":
    sys.exit(main())
