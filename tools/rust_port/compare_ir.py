"""独立比较每一条绘图命令、来源位置、资源、错误和原始诊断。"""

from pathlib import Path
from typing import Any
import argparse
import os
import json
import sys
from hashlib import sha256
from io import BytesIO
from PIL import Image
from copy import deepcopy

sys.path.insert(0, str(Path(__file__).resolve().parent))
from reviewed_changes import fingerprint, reviewed

base = Path(__file__).resolve().parents[2] / "review-artifacts/rust-port"
root = base / "generated-run" if os.environ.get("MF_SUITE") == "generated" else base


def difference(left: Any, right: Any, where: str = "") -> tuple[str, Any, Any] | None:
    """保留首个可定位差异，不忽略额外字段。"""
    if not isinstance(left, (dict, list)) and left == right and isinstance(left, bool) == isinstance(right, bool):
        return None
    if isinstance(left, dict) and isinstance(right, dict):
        if left.keys() != right.keys():
            return (where, list(left), list(right))
        for key, value in left.items():
            if diff := difference(value, right[key], where + "." + key):
                return diff
        return None
    if isinstance(left, list) and isinstance(right, list):
        if len(left) != len(right):
            return (where + ".len", len(left), len(right))
        for idx, (a, b) in enumerate(zip(left, right, strict=True)):
            if diff := difference(a, b, f"{where}[{idx}]"):
                return diff
        return None
    return (where, repr(left)[:220], repr(right)[:220])


def decoded_png(raw: bytes, marker: dict[str, Any]) -> dict[str, Any]:
    """先校验二进制指纹，再记录解码后每个 RGBA 像素的摘要。"""
    assert marker == {"bytes": len(raw), "sha256": sha256(raw).hexdigest()}
    with Image.open(BytesIO(raw)) as im:
        assert im.format == "PNG"
        return {"size": im.size, "rgba": sha256(im.convert("RGBA").tobytes()).hexdigest()}


def adjudicate(
    case: dict[str, Any], old: dict[str, Any], new: dict[str, Any], details: list[Any]
) -> tuple[str, Any, Any] | None:
    """保留每个 PNG 的原始差异，只裁决被证明逐像素无损的压缩差别。"""
    sys.path.insert(0, str(base / "source/src"))
    from metafile_render.parser import parse_metafile

    key = case["key"]
    raw = (root / "corpus" / case["path"]).read_bytes()
    assert sha256(raw).hexdigest() == key
    opts = case["options"]
    doc = parse_metafile(raw, dpi=opts["dpi"], size_hint=tuple(opts["size_hint"]) if opts["size_hint"] is not None else None)
    a, b = deepcopy(old), deepcopy(new)
    for i, (left, r) in enumerate(zip(a.get("commands", []), b.get("commands", []))):
        left, r = left.get("image", {}), r.get("image", {})
        if "png" in left and "png" in r and left["png"] != r["png"]:
            payload = getattr(getattr(doc.commands[i], "image", None), "png", None)
            assert isinstance(payload, bytes)
            before = decoded_png(payload, left["png"])
            after = decoded_png((root / "candidate" / f"{key}-{i}.png").read_bytes(), r["png"])
            if before == after:
                details.append({"key": key, "command": i, "before": left["png"], "after": r["png"], "pixels": before})
                left["png"] = before
                r["png"] = after
    return difference(a, b)


def main() -> int:
    """只以独立旧版解析输出作为参照，生成逐文件裁决清单。"""
    ref = root / "reference"
    data = json.loads((ref / "summary.json").read_text())
    parser = argparse.ArgumentParser()
    parser.add_argument("--reviewed", action="store_true", help="严格检查已逐份复核的图元修正及其双端指纹")
    args = parser.parse_args()
    corrections = reviewed(root, "generated" if root != base else "real", data) if args.reviewed else {}
    changes = []
    bad: list[tuple[str, Any]] = []
    decoded: list[dict[str, Any]] = []
    strict = 0
    size = 0
    for case in data:
        key = case["key"]
        old = {"error": case["parse_error"]} if "parse_error" in case else json.loads((ref / key / "commands.json").read_text())
        new = json.loads((root / "candidate" / f"{key}.json").read_text())
        diff = difference(old, new)
        strict += int(diff is None)
        if key in corrections:
            entry = corrections[key]
            if (
                diff
                and "parse_error" not in case
                and "error" not in new
                and entry["commands"] == {"reference": fingerprint(old), "rust": fingerprint(new)}
            ):
                changes.append({"key": key, "first": diff, "reason": entry["reason"]})
            else:
                bad.append((key, "reviewed_command_fingerprint"))
            continue
        if diff and "parse_error" not in case:
            diff = adjudicate(case, old, new, decoded)
        if diff:
            bad.append((key, diff))
            print(key[:10], *diff)
        else:
            size += len(old.get("commands", []))
    result = {
        "files": len(data),
        "byte_exact": strict,
        "equivalent_pngs": decoded,
        "matched": len(data) - len(bad) - len(changes),
        "reviewed": len(changes),
        "reviewed_changes": changes,
        "matched_commands": size,
        "differences": bad,
    }
    print({k: v for k, v in result.items() if k not in ("differences", "equivalent_pngs", "reviewed_changes")})
    (root / "ir-diff.json").write_text(json.dumps(result, ensure_ascii=False, indent=2))
    return int(bool(bad))


if __name__ == "__main__":
    sys.exit(main())
