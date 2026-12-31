"""构建独立 Rust 源码包，包含可直接编译的示例、依赖、声明和摘要。"""

from __future__ import annotations

import base64
import gzip
import hashlib
import json
import shutil
import subprocess
import tarfile
import tomllib
from argparse import ArgumentParser
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
EXAMPLE = Path(__file__).with_name("sdk-example")
RUST = ROOT / "rust"


def digest(file: Path) -> str:
    """计算归档、依赖和源码的 SHA-256，避免将整个文件载入内存。"""
    with file.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def cargo(cwd: Path, *args: str) -> str:
    """强制使用本机已有的 Cargo 缓存，不联网拉取或刷新发行依赖。"""
    return subprocess.check_output(["cargo", "--offline", *args], cwd=cwd, text=True)


def checksums(lockfile: Path) -> dict[tuple[str, str, str], str]:
    """按名称、版本和来源核对依赖，允许同名不同版本并存。"""
    packages = tomllib.loads(lockfile.read_text())["package"]
    return {(p["name"], p["version"], p["source"]): p["checksum"] for p in packages if "source" in p}


def vendor(sdk: Path) -> int:
    """只保留 Rust 核心、CLI 和测试需要的依赖。确认锁文件未引入版本漂移。"""
    expected = checksums(RUST / "Cargo.lock")
    core = sdk / "rust/core"
    shutil.copytree(RUST / "core", core, ignore=shutil.ignore_patterns("target", ".DS_Store", "Cargo.lock"))
    shutil.copy2(RUST / "Cargo.lock", core / "Cargo.lock")
    cargo(core, "tree", "--no-default-features", "--edges", "normal,build")
    (core / "Cargo.lock").rename(sdk / "rust/Cargo.lock")
    (sdk / "rust/Cargo.toml").write_text('[workspace]\nmembers=["core"]\nresolver="3"\n')
    packages = checksums(sdk / "rust/Cargo.lock")
    if not packages.items() <= expected.items():
        raise ValueError("有依赖与主工作区的锁定版本或校验值不同")
    metadata = json.loads(cargo(core, "metadata", "--locked", "--format-version", "1"))
    config = cargo(sdk, "vendor", "--locked", "--versioned-dirs", "--manifest-path", "rust/core/Cargo.toml", "registry")
    (sdk / ".cargo").mkdir()
    (sdk / ".cargo/config.toml").write_text(config)
    rows = []
    for package in metadata["packages"]:
        if not package["source"]:
            if package["name"] != "metafile-render":
                raise ValueError(package["name"])
            continue
        name, version, source = package["name"], package["version"], package["source"]
        path = f"registry/{name}-{version}"
        checksum = packages[name, version, source]
        if not package["license"] or json.loads((sdk / path / ".cargo-checksum.json").read_bytes())["package"] != checksum:
            raise ValueError(path)
        rows.append(
            {
                "name": name,
                "version": version,
                "source": source,
                "project": package["repository"],
                "license": package["license"],
                "package": path,
                "sha256": checksum,
            }
        )
    if len(rows) != len(packages):
        raise ValueError("依赖清单不全")
    (sdk / "dependencies.json").write_text(json.dumps(rows, indent=2, ensure_ascii=False) + "\n")
    return len(rows)


def example(sdk: Path) -> None:
    """从首条独立生成的 WMF 测试样本建立应用，校验只引入库功能。"""
    app = sdk / "example"
    (app / "src").mkdir(parents=True)
    shutil.copy2(EXAMPLE / "main.rs", app / "src/main.rs")
    shutil.copy2(EXAMPLE / "Cargo.toml.in", app / "Cargo.toml")
    with (sdk / "rust/core/tests/v042.jsonl").open() as stream:
        (app / "rectangle.wmf").write_bytes(base64.b64decode(json.loads(next(stream))["data"], validate=True))
    shutil.copy2(sdk / "rust/Cargo.lock", app / "Cargo.lock")
    tree = cargo(app, "tree", "--edges", "normal,build")
    if any(term in tree.lower() for term in ("pyo3 v", "python v", "clap v", "docvortex v")):
        raise ValueError("示例间接依赖了宿主应用、CLI 或 Python")
    if not checksums(app / "Cargo.lock").items() <= checksums(sdk / "rust/Cargo.lock").items():
        raise ValueError("示例依赖不在独立工作区锁文件内")


def normalize(info: tarfile.TarInfo) -> tarfile.TarInfo:
    """剔除本机用户、时间和扩展属性，只保留编译所需的可执行权限。"""
    info.mtime = info.uid = info.gid = 0
    info.uname = info.gname = ""
    info.pax_headers = {}
    info.mode = 0o755 if info.isdir() or info.mode & 0o111 else 0o644
    return info


def archive(sdk: Path) -> None:
    """生成目录文件清单以及外部归档摘要，已有同名产物时拒绝覆盖。"""
    files = sorted(sdk.rglob("*"))
    if any(p.is_symlink() or p.name == ".DS_Store" for p in files):
        raise ValueError("SDK 必须只含自包含的文件和目录")
    (sdk / "SHA256SUMS").write_text("".join(f"{digest(p)}  {p.relative_to(sdk).as_posix()}\n" for p in files if p.is_file()))
    dest = sdk.parent / (sdk.name + ".tar.gz")
    with dest.open("xb") as stream, gzip.GzipFile(filename="", fileobj=stream, mode="wb", mtime=0, compresslevel=6) as data:
        with tarfile.open(fileobj=data, mode="w|") as out:
            out.add(sdk, arcname=sdk.name, filter=normalize)
    checksum = f"{digest(dest)}  {dest.name}\n"
    with dest.with_suffix(".gz.sha256").open("x") as output:
        output.write(checksum)
    print(checksum, end="")


def main() -> None:
    """使用单独的新目录组装离线包，打包步骤不改动产品和主工作区锁文件。"""
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    version = tomllib.loads((RUST / "core/Cargo.toml").read_text())["package"]["version"]
    sdk = parser.parse_args().output.resolve() / f"metafile-render-sdk-{version}"
    sdk.mkdir(parents=True)
    count = vendor(sdk)
    example(sdk)
    shutil.copy2(ROOT / "LICENSE", sdk / "LICENSE")
    readme = (EXAMPLE / "README.md.in").read_text()
    (sdk / "README.md").write_text(readme.replace("@VERSION@", version).replace("@COUNT@", str(count)))
    archive(sdk)


if __name__ == "__main__":
    main()
