"""限定到同一文件、调用参数和双端指纹的逐例渲染修正记录，仅供开发验收。"""

from hashlib import sha256
import json
from pathlib import Path
from typing import Any


def fingerprint(value: Any) -> str:
    """保留布尔值、浮点数及全部诊断，排除 JSON 空格和对象键顺序的影响。"""
    raw = json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"), allow_nan=False)
    return sha256(raw.encode()).hexdigest()


def reviewed(root: Path, suite: str, cases: list[dict[str, Any]]) -> dict[str, Any]:
    """两套语料独立核对。相同文件使用不同尺寸提示时不得复用验收结论。"""
    ledger = json.loads(Path(__file__).with_name("viewport-macos-arm64.json").read_text(encoding="utf-8"))
    entries: dict[str, Any] = ledger[suite]
    expected = {case["key"]: case for case in cases}
    if len(cases) != len(expected) or entries.keys() - expected.keys():
        raise ValueError("missing or duplicate review inputs")
    for key, entry in entries.items():
        case = expected[key]
        if (
            not entry["reason"].strip()
            or entry["options"] != case["options"]
            or sha256((root / "corpus" / case["path"]).read_bytes()).hexdigest() != key
            or set(entry["outputs"]) != {"svg", "jpeg", "png", "webp"}
            or set(entry["outputs"]) != set(case["results"])
        ):
            raise ValueError(f"review inputs changed for {key}")
    return entries


def output_record(result: dict[str, Any], data: bytes) -> dict[str, Any]:
    """固定编码结果、画布及全量元数据，拒绝失败与成功之间的互换。"""
    if "error" in result or not data or min(result["width"], result["height"]) < 1:
        raise ValueError("review requires successful, nonempty images")
    return {
        "sha256": sha256(data).hexdigest(),
        "outcome_sha256": fingerprint(result),
        "size": [result["width"], result["height"]],
        "partial": result["partial"],
    }
