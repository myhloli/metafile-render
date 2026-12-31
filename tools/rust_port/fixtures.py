"""从隔离 v0.4.2 的合成用例导出可独立运行的 Rust 回归，不打包 Office 应用图标。"""

from pathlib import Path
import base64
import json
from hashlib import sha256
from typing import Any

repo = Path(__file__).resolve().parents[2]
suite = repo / "review-artifacts/rust-port/generated-run"


def canonical(outcome: dict[str, Any]) -> dict[str, Any]:
    """过滤系统字体存在性相关的信息，其余错误、偏移和级别作为严格契约。"""
    if "error" in outcome:
        return outcome
    record = dict(outcome)
    record.pop("output_format")
    record.pop("media_type")
    ds = [d for d in record["diagnostics"] if d["code"] != "font_substituted"]
    record["diagnostics_sha256"] = sha256(
        json.dumps(ds, sort_keys=True, ensure_ascii=False, separators=(",", ":")).encode()
    ).hexdigest()
    del record["diagnostics"]
    return record


def main() -> None:
    """保留触发用例与输入，单独处理 SVG 拒绝而栅格成功的特例。"""
    entries = json.loads((suite / "reference/summary.json").read_text())
    target = repo / "rust/core/tests/v042.jsonl"
    lines = []
    for entry in entries:
        name = entry["names"][0].removesuffix(" (call)")
        if "test_real_python_pptx_emf_icons" in name or "test_native_gdiplus_only_fixtures" in name:
            continue
        data = (suite / "corpus" / entry["path"]).read_bytes()
        assert sha256(data).hexdigest() == entry["key"]
        case = {"test": name, "data": base64.b64encode(data).decode(), "commands": entry.get("commands")}
        for fmt, out in entry["results"].items():
            expected = canonical(out["outcome"])
            if fmt == "svg" or expected != case["svg"]:
                case[fmt] = expected
        lines.append(json.dumps(case, ensure_ascii=False, separators=(",", ":")))
    target.write_text("\n".join(lines) + "\n")
    print(len(lines), target.stat().st_size)


if __name__ == "__main__":
    main()
