"""对照冻结版本的公开结果、原始 SVG、内嵌 PNG 和多种栅格画面，保留逐例报告。"""

from pathlib import Path
from typing import Any
import os
from io import BytesIO
from hashlib import sha256
import base64
import json
import sys
import re
import argparse
import difflib
from statistics import mean

from PIL import Image, ImageChops, ImageStat, ImageDraw, ImageOps

sys.path.insert(0, str(Path(__file__).resolve().parent))
from reviewed_changes import output_record, reviewed

base = Path(__file__).resolve().parents[2] / "review-artifacts/rust-port"
root = base / "generated-run" if os.environ.get("MF_SUITE") == "generated" else base
png_pattern = re.compile(rb"(?:(?<=base64,)|(?<=data-mime=\"image/png\">))[A-Za-z0-9+/=]+")


def decode(raw: bytes) -> tuple[Image.Image, dict[str, Any]]:
    """完整解码原始像素，保留格式、透明度和 DPI 以供复查。"""
    with Image.open(BytesIO(raw)) as im:
        im.load()
        metadata = {"format": im.format, "size": list(im.size), "dpi": im.info.get("dpi")}
        return im.convert("RGBA"), metadata


def background(im: Image.Image, white: bool = True) -> Image.Image:
    """在白色或黑色衬底上量化可见误差。"""
    flat = Image.new("RGB", im.size, "white" if white else "black")
    flat.paste(im, (0, 0), im.getchannel("A"))
    return flat


Comparison = tuple[Image.Image, Image.Image, Image.Image]


def compare_pixels(raw_a: bytes, raw_b: bytes) -> tuple[dict[str, Any], Comparison | None]:
    """同时保留透明通道、两种衬底、误差区域和平均偏差。"""
    a, ma = decode(raw_a)
    b, mb = decode(raw_b)
    if ma != mb:
        return {"metadata": [ma, mb]}, None
    diff = ImageChops.difference(a, b)
    box = diff.getbbox(alpha_only=False)
    alpha = mean(ImageStat.Stat(diff.getchannel("A")).mean)
    white = background(a), background(b)
    dw = ImageChops.difference(*white)
    db = ImageChops.difference(background(a, False), background(b, False))
    visible = ImageChops.lighter(dw, db)
    visible_box = visible.getbbox()
    stats = ImageStat.Stat(visible)
    result = {
        "identical_bytes": raw_a == raw_b,
        "identical_pixels": not box,
        "diff_sha256": sha256(sha256(a.tobytes()).digest() + sha256(b.tobytes()).digest()).hexdigest() if box else None,
        "bbox": box,
        "visible_bbox": visible_box,
        "mae": mean(stats.mean),
        "alpha_mae": alpha,
        "max_error": max(h for _, h in stats.extrema),
    }
    return result, (*white, visible.point(lambda p: min(255, p * 3)))


def inspect_svg(a: bytes, b: bytes) -> tuple[dict[str, Any], Comparison | None]:
    """按原始顺序逐字节比较 XML，仅把 PNG 载荷拆出单独回读。"""
    pa = png_pattern.findall(a)
    pb = png_pattern.findall(b)
    va = png_pattern.sub(b"{png}", a)
    vb = png_pattern.sub(b"{png}", b)
    if not pa or not pb:
        raise ValueError("missing fallback")
    data: dict[str, Any] = {"markup": va == vb, "counts": [len(pa), len(pb)], "images": []}
    if va != vb:
        text_a = va.decode().replace("><", ">\n<").splitlines()
        text_b = vb.decode().replace("><", ">\n<").splitlines()
        data["diff"] = [line[:500] for line in difflib.unified_diff(text_a, text_b, n=0)][:16]
    visual = None
    for i, (p, q) in enumerate(zip(pa, pb)):
        metrics, images = compare_pixels(base64.b64decode(p, validate=True), base64.b64decode(q, validate=True))
        data["images"].append(metrics)
        if i == 0:
            visual = images
    return data, visual


def thumbnail(key: str, fmt: str, images: Comparison, metrics: dict[str, Any]) -> Image.Image:
    """按原版、Rust、放大三倍的差异从左到右排列。"""
    card = Image.new("RGB", (1020, 183), "#e5e7ed")
    d = ImageDraw.Draw(card)
    d.text(
        (6, 3),
        f"{key[:12]}  {fmt}   {images[0].size}    mae={metrics['mae']:.3f}   alpha={metrics['alpha_mae']:.3f}",
        fill="black",
    )
    for i, image in enumerate(images):
        v = ImageOps.contain(image, (336, 158), method=Image.Resampling.LANCZOS)
        card.paste(v, (i * 340 + 2 + (336 - v.width) // 2, 20 + (158 - v.height) // 2))
    return card


def main() -> int:
    """为每种格式生成差异清单，回读失败、公开协议及矢量结构偏差均阻止通过。"""
    parser = argparse.ArgumentParser()
    parser.add_argument("--candidate", default="candidate")
    parser.add_argument("--sheets", action="store_true")
    parser.add_argument("--reviewed", action="store_true", help="要求每项像素差异已在同环境中人工核实")
    args = parser.parse_args()
    suite = "generated" if root != base else "real"
    ledger = json.loads(Path(__file__).with_name("visual-macos-arm64.json").read_text())[suite] if args.reviewed else {}
    ref = root / "reference"
    candidate = root / args.candidate
    expected = json.loads((ref / "summary.json").read_text())
    corrections = reviewed(root, suite, expected) if args.reviewed else {}
    out = []
    failures = []
    cases: dict[str, list[tuple[float, Image.Image]]] = {fmt: [] for fmt in ["png", "svg", "jpeg", "webp"]}
    for case in expected:
        key = case["key"]
        actual = json.loads((candidate / key / "record.json").read_text())
        if actual.keys() != case["results"].keys():
            failures.append([key, "formats"])
        for fmt, record in case["results"].items():
            item = {
                "key": key,
                "format": fmt,
                "reference_seconds": record["elapsed"],
                "candidate_seconds": actual[fmt]["elapsed"],
            }
            out.append(item)
            a, b = record["outcome"], actual[fmt]["outcome"]
            if key in corrections:
                entry = corrections[key]
                shape = {
                    "reference": output_record(a, (ref / key / ("image." + fmt)).read_bytes()),
                    "rust": output_record(b, (candidate / key / ("image." + fmt)).read_bytes()),
                }
                if entry["outputs"][fmt] != shape:
                    failures.append([key, fmt, "reviewed_render_fingerprint"])
                else:
                    item["reviewed_change"] = shape
                    item["review"] = entry["reason"]
                continue
            if a != b:
                item["outcomes"] = [a, b]
                failures.append([key, fmt, "protocol"])
            if "error" in a or "error" in b:
                continue
            old = (ref / key / ("image." + fmt)).read_bytes()
            new = (candidate / key / ("image." + fmt)).read_bytes()
            if fmt == "svg":
                svg, images = inspect_svg(old, new)
                item["svg"] = svg
                if (
                    not svg["markup"]
                    or len(set(svg["counts"])) != 1
                    or any(
                        "metadata" in m or (i > 0 and not m.get("identical_pixels", False)) for i, m in enumerate(svg["images"])
                    )
                ):
                    failures.append([key, fmt, "markup_or_image"])
                metrics = svg["images"][0]
            else:
                metrics, images = compare_pixels(old, new)
            item["pixels"] = metrics
            if args.reviewed and metrics.get("diff_sha256"):
                known = ledger.get(key, {})
                if metrics["diff_sha256"] != known.get(fmt):
                    failures.append([key, fmt, "unreviewed_pixels"])
                else:
                    item["review"] = known["reason"]
            if images is None:
                failures.append([key, fmt, "metadata"])
            elif args.sheets:
                cases[fmt].append((metrics["mae"], thumbnail(key, fmt, images, metrics)))
    summary: dict[str, Any] = {"cases": len(out), "failed": failures, "formats": {}}
    summary["reviewed_changes"] = sum("reviewed_change" in item for item in out)
    for fmt, cards in cases.items():
        vals = [i["pixels"] for i in out if i["format"] == fmt and "mae" in i.get("pixels", {})]
        if not vals:
            continue
        summary["formats"][fmt] = {
            "decoded": len(vals),
            "pixel_equal": sum(v["identical_pixels"] for v in vals),
            "visible_equal": sum(not v["visible_bbox"] for v in vals),
            "mean_mae": mean(v["mae"] for v in vals),
            "max_mae": max(v["mae"] for v in vals),
        }
        cards.sort(key=lambda e: -e[0])
        for i in range(0, len(cards), 8):
            part = cards[i : i + 8]
            sheet = Image.new("RGB", (1020, 183 * len(part)))
            for j, (_, im) in enumerate(part):
                sheet.paste(im, (0, j * 183))
            sheet.save(candidate / f"{fmt}-{i // 8:02d}.png")
    (candidate / "render-diff.json").write_text(json.dumps({"summary": summary, "cases": out}, indent=2, ensure_ascii=False))
    print(len(out), "protocol/errors", sum("outcomes" in x for x in out), "total failures", len(failures))
    print(summary["formats"], "reviewed corrections", summary["reviewed_changes"])
    return int(bool(failures))


if __name__ == "__main__":
    sys.exit(main())
