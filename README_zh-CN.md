<div align="center">

<img src="https://raw.githubusercontent.com/myhloli/metafile-render/main/assets/metafile-render-overview.jpg" alt="Metafile Render — 将 WMF、EMF 转换为 SVG、PNG、JPEG 和 WebP" width="100%">

# Metafile Render

**让 Windows 图元文件轻松走进现代 Web。**

[![PyPI](https://img.shields.io/pypi/v/metafile-render)](https://pypi.org/project/metafile-render/)
[![Downloads](https://static.pepy.tech/badge/metafile-render)](https://pepy.tech/projects/metafile-render)
[![Downloads/month](https://img.shields.io/pypi/dm/metafile-render)](https://pypi.org/project/metafile-render/)
[![Python](https://img.shields.io/pypi/pyversions/metafile-render)](https://pypi.org/project/metafile-render/)
[![CI](https://github.com/myhloli/metafile-render/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/myhloli/metafile-render/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](https://github.com/myhloli/metafile-render/blob/main/LICENSE)

[English](https://github.com/myhloli/metafile-render/blob/main/README.md) · **简体中文**

[快速开始](#快速开始) · [使用方法](#使用方法) · [参考文档](https://github.com/myhloli/metafile-render/blob/main/docs/reference.md)

</div>

## 项目简介

Metafile Render 将 Windows 图元文件（**WMF**）和增强型图元文件（**EMF**）
转换为 **SVG、PNG、JPEG 和 WebP**，适合在浏览器中展示旧版矢量图，
或处理从 Office 文档中提取的图元文件。

- **离线转换** — 可直接在 Rust 应用中处理嵌入图元，也能在终端批量调用独立可执行文件。
- **跨语言复用** — Rust SDK、命令行和 Python 绑定共用同一套解析、绘制及编码逻辑。
- **轻量部署** — Rust 程序无需 Python。绑定只需要 CPython 和配套扩展，无需 Pillow、pyclipper 或 Office。
- **诊断清晰** — 可查看部分渲染、近似处理和跳过内容的详细信息。

## 快速开始

从 [1.0.0 发布页](https://github.com/myhloli/metafile-render/releases/tag/v1.0.0) 下载独立命令行或离线 Rust SDK。解压命令行压缩包后，运行 `./metafile-render input.emf -o output.svg`。Windows 使用 `.\metafile-render.exe`。

从源码构建时，安装 Rust 1.98 或更高版本，在仓库根目录运行以下命令。

```bash
cargo build --manifest-path rust/Cargo.toml --locked --release -p metafile-render
rust/target/release/metafile-render input.emf -o output.svg
```

Rust 应用可直接引入 [metafile-render 库](rust/core/README.md)，关闭默认特性后只构建库。使用 Python 时，在启用 GIL 的 CPython 3.11–3.15 环境执行以下命令。

```bash
python -m pip install "metafile-render>=1,<2"
python -m metafile_render input.emf -o output.svg
```

WMF 文件使用相同的命令，输出格式由文件扩展名决定。

## 使用方法

### Python

```python
from pathlib import Path
from metafile_render import render_metafile

result = render_metafile(
    Path("input.emf").read_bytes(),
    output_format="svg",
)
Path("output.svg").write_bytes(result.data)

print(result.width, result.height, result.media_type)
if result.partial:
    print("部分内容未完整渲染。")
for item in result.diagnostics:
    print(item.code, item.message)
```

`render_metafile()` 接收文件字节，返回图像字节、尺寸、格式信息和诊断结果。
默认输出为 **200 DPI** 的 PNG。

| Python 参数 | 默认值 | 用途 |
| :--- | :--- | :--- |
| `output_format` | `"png"` | 可选 `svg`、`png`、`jpeg` 或 `webp` |
| `dpi` | `None` → `200` | 所有输出（含 SVG）的分辨率，取值为 1–1200 的整数 |
| `size_hint` | `None` | 像素尺寸 `(width, height)`，适用于缺少物理尺寸的 WMF 等场景 |
| `backend` | `"auto"` | `"auto"` 与 `"replay"` 均使用 Rust 回放引擎 |

画布限制可能使实际尺寸小于请求尺寸。完整返回字段和异常处理方式见
[API 参考](https://github.com/myhloli/metafile-render/blob/main/docs/reference.md#python-api)。

### 命令行

```bash
metafile-render input.emf -o output.png --dpi 300
metafile-render input.emf -o output.webp
metafile-render input.emf -o transparent.png --backend replay
metafile-render input.wmf -o sized.png --size 800 600
python -m metafile_render input.emf -o output.jpg --force
```

支持的扩展名：`.svg`、`.png`、`.jpg`、`.jpeg` 和 `.webp`。
输出目录须已存在，使用 `--force` 可覆盖已有输出文件；输入和输出必须为不同文件。
诊断信息写入 stderr。

## 渲染说明

| 主题 | 行为说明 |
| :--- | :--- |
| 后端 | 各平台统一使用纯 Rust 引擎，Windows 不再调用 Pillow 的原生 GDI 后端。 |
| 透明 | PNG 和 WebP 保留透明度，JPEG 使用白色背景。 |
| SVG | 输出自包含，图像直接嵌入文件；部分操作会以栅格图嵌入 SVG。 |
| WMF | 支持外框和窗口缩放、无源 PATCOPY、常用 8×8 双色图案、双字节文字间距及 Symbol 公式符号。 |
| EMF+ | 支持常见 Only 图形、受限嵌入 EMF 和同心椭圆渐变。Dual 通常选用 EMF 流，仅含注释且有 EMF+ 绘图时回放后者。部分 GDI+ 效果仍会降级。 |
| 字体 | 使用系统字体，缺失时可能替换；安装源文档所用字体可改善文字还原效果。 |

Python 绑定使用 `cp311-abi3` 扩展。构建目标覆盖 Linux x86-64/aarch64、Windows x64/ARM64 和 macOS 14+ arm64。当前迁移的本机验证范围见[验收记录](docs/rust-migration.md)。

内容被近似处理或跳过时，会通过 `partial=True` 和 `diagnostics` 报告。
仅字体替换不会使结果标记为部分渲染。
结构损坏、不支持或超出资源预算的输入可能抛出 `MetafileError`；
命令行转换出错时返回非零退出码，已完成的部分渲染返回 `0`。

单行文字中的段落分隔符和 XML 非法字符被清理时，报告 `text_control_filtered`。
此时设置 `partial=True`，保留显式字距、背景矩形和其他绘图命令。字形覆盖与文字排版受本地字体影响。

## 文档与支持

- [Agent skill（英文）](skills/metafile-render/SKILL.md) — 面向 agent 的转换流程与诊断处理指南。将 `skills/metafile-render` 目录复制到所用 agent 支持的技能目录即可使用。
- [技术参考（英文）](https://github.com/myhloli/metafile-render/blob/main/docs/reference.md) — 完整 API、命令行、输出格式、字体和资源限制。
- [开发指南（英文）](https://github.com/myhloli/metafile-render/blob/main/docs/reference.md#development) — 本地检查、内部架构、基准测试和发布流程。
- [问题反馈](https://github.com/myhloli/metafile-render/issues) — 请尽可能附上样本文件、转换参数和诊断信息。

## 许可证

[MIT](https://github.com/myhloli/metafile-render/blob/main/LICENSE) · Copyright © 2026 Xiaomeng Zhao (myhloli).
