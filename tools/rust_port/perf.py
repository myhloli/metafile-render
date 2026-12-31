"""在独立进程中对照冻结版与安装包。固定语料顺序，分别记录重复耗时及进程高水位。"""

import argparse
from hashlib import sha256
import json
from pathlib import Path
import resource
import statistics
import subprocess
import sys
from time import perf_counter
from typing import Any, Literal

root = Path(__file__).resolve().parents[2] / "review-artifacts/rust-port"


def sample(variant: str, fmt: Literal["png", "svg", "jpeg", "webp"], rounds: int) -> dict[str, Any]:
    """把导入和读入文件移出计时，检查实际返回状态，记录每一轮的开销。"""
    if variant == "before":
        sys.path.insert(0, str(root / "source/src"))
    import metafile_render as mf
    from metafile_render._native_points import get_native

    assert get_native().PROTOCOL_VERSION == (3 if variant == "before" else 4)
    ledger = json.loads(Path(__file__).with_name("viewport-macos-arm64.json").read_text())["real"]
    calls = []
    for row in json.loads((root / "reference/summary.json").read_text()):
        data = (root / "corpus" / row["path"]).read_bytes()
        assert sha256(data).hexdigest() == row["key"]
        params = row["options"]
        if params.get("size_hint") is not None:
            params["size_hint"] = tuple(params["size_hint"])
        expected = row["results"][fmt]["outcome"]
        if row["key"] in ledger:
            record = ledger[row["key"]]["outputs"][fmt]["reference" if variant == "before" else "rust"]
            expected = {"width": record["size"][0], "height": record["size"][1], "partial": record["partial"]}
        calls.append((data, params, expected))
    seconds = []
    for _ in range(rounds + 1):
        start = perf_counter()
        for data, params, expected in calls:
            try:
                res = mf.render_metafile(data, output_format=fmt, **params)
            except mf.MetafileError as err:
                assert expected["error"] == {"code": err.code, "message": str(err)}
            else:
                assert (res.width, res.height, res.partial) == (expected["width"], expected["height"], expected["partial"])
                assert res.data
                del res
        seconds.append(perf_counter() - start)
    rss = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
    return {
        "calls": len(calls),
        "interpreter": sys.version,
        "module": mf.__file__,
        "warmup": seconds[0],
        "seconds": seconds[1:],
        "median": statistics.median(seconds[1:]),
        "rss_bytes": rss if sys.platform == "darwin" else rss * 1024,
    }


def main() -> None:
    """两侧各使用全新进程，正序有超过 5% 的回退时自动反序复测。"""
    parser = argparse.ArgumentParser()
    parser.add_argument("--variant", choices=["before", "after"])
    parser.add_argument("--fmt", choices=["png", "svg", "jpeg", "webp"])
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--both-orders", action="store_true")
    args = parser.parse_args()
    if args.variant:
        print(json.dumps(sample(args.variant, args.fmt, args.rounds)))
        return
    env = Path((root / "current-stage").read_text().strip()) / "venv/bin/python"
    paths = {"before": sys.executable, "after": env}
    report = []
    for fmt in ("svg", "png", "jpeg", "webp"):
        for order in (("before", "after"), ("after", "before")):
            group = {}
            for variant in order:
                result = subprocess.check_output(
                    [str(paths[variant]), "-IB", __file__, "--variant", variant, "--fmt", fmt, "--rounds", str(args.rounds)],
                    text=True,
                )
                group[variant] = json.loads(result)
            assert group["before"]["interpreter"] == group["after"]["interpreter"]
            delta = {field: group["after"][field] / group["before"][field] - 1 for field in ("median", "rss_bytes")}
            row = {"format": fmt, "order": order, "samples": group, "relative_change": delta}
            report.append(row)
            print(fmt, order, delta, flush=True)
            (root / "performance.json").write_text(json.dumps(report, indent=2))
            if not args.both_orders and max(delta.values()) <= 0.05:
                break


if __name__ == "__main__":
    main()
