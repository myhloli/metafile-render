<div align="center">

<img src="https://raw.githubusercontent.com/myhloli/metafile-render/main/assets/metafile-render-overview.jpg" alt="Metafile Render — WMF and EMF to SVG, PNG, JPEG, and WebP" width="100%">

# Metafile Render

**Windows metafiles, ready for the modern web.**

[![PyPI](https://img.shields.io/pypi/v/metafile-render)](https://pypi.org/project/metafile-render/)
[![Downloads](https://static.pepy.tech/badge/metafile-render)](https://pepy.tech/projects/metafile-render)
[![Downloads/month](https://img.shields.io/pypi/dm/metafile-render)](https://pypi.org/project/metafile-render/)
[![Python](https://img.shields.io/pypi/pyversions/metafile-render)](https://pypi.org/project/metafile-render/)
[![CI](https://github.com/myhloli/metafile-render/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/myhloli/metafile-render/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](https://github.com/myhloli/metafile-render/blob/main/LICENSE)

**English** · [简体中文](https://github.com/myhloli/metafile-render/blob/main/README_zh-CN.md)

[Quick start](#quick-start) · [Usage](#usage) · [Reference](https://github.com/myhloli/metafile-render/blob/main/docs/reference.md)

</div>

## Overview

Metafile Render converts Windows Metafile (**WMF**) and Enhanced Metafile (**EMF**)
graphics into **SVG, PNG, JPEG, and WebP**. Use it to display legacy graphics in a
browser or process metafile images extracted from Office documents.

- **Offline conversion** — extract document graphics in a Rust application or run the standalone executable.
- **Shared output** — use the same parser, drawing engine and encoders from Rust, the CLI and Python.
- **Small runtime** — run Rust without Python or install the Python binding without Pillow, pyclipper or Office.
- **Visible diagnostics** — inspect partial rendering, approximations, and skipped content.

## Quick start

Download the [standalone CLI or offline Rust SDK](https://github.com/myhloli/metafile-render/releases/tag/v1.0.0) for version 1.0.0.
Extract the CLI archive and run `./metafile-render input.emf -o output.svg` (on Windows, `.\metafile-render.exe`).

To build from source, run these commands in the repository root with Rust 1.98 or newer.

```bash
cargo build --manifest-path rust/Cargo.toml --locked --release -p metafile-render
rust/target/release/metafile-render input.emf -o output.svg
```

Rust applications can use the [library](https://github.com/myhloli/metafile-render/blob/v1.0.0/rust/core/README.md) with default features disabled.
For Python, install the binding in a GIL-enabled CPython 3.11–3.15 environment.

```bash
python -m pip install "metafile-render>=1,<2"
python -m metafile_render input.emf -o output.svg
```

WMF files use the same command. The output extension selects the format.

## Usage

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
    print("Partial rendering.")
for item in result.diagnostics:
    print(item.code, item.message)
```

`render_metafile()` takes bytes and returns image bytes, dimensions, format
information, and diagnostics. Its default output is PNG at **200 DPI**.

| Python option | Default | Purpose |
| :--- | :--- | :--- |
| `output_format` | `"png"` | `svg`, `png`, `jpeg`, or `webp` |
| `dpi` | `None` → `200` | Resolution for all outputs, including SVG; integer from 1 to 1200 |
| `size_hint` | `None` | Pixel dimensions `(width, height)`; useful for WMF without physical dimensions |
| `backend` | `"auto"` | Both `"auto"` and `"replay"` use the Rust engine |

Canvas limits may reduce the requested dimensions. See the
[API reference](https://github.com/myhloli/metafile-render/blob/main/docs/reference.md#python-api)
for result fields and error handling.

### Command line

```bash
metafile-render input.emf -o output.png --dpi 300
metafile-render input.emf -o output.webp
metafile-render input.emf -o transparent.png --backend replay
metafile-render input.wmf -o sized.png --size 800 600
python -m metafile_render input.emf -o output.jpg --force
```

Supported extensions: `.svg`, `.png`, `.jpg`, `.jpeg`, and `.webp`.
The output directory must exist. Use `--force` to replace an existing output;
input and output must be different files. Diagnostics are printed to stderr.

## Rendering notes

| Topic | What to expect |
| :--- | :--- |
| Backends | All platforms run the same Rust engine. The Pillow GDI path on Windows has been retired. |
| Transparency | PNG and WebP preserve transparency. JPEG uses a white background. |
| SVG | Output is self-contained, including embedded images. Some operations use a raster image inside SVG. |
| WMF | Window and frame scaling, source-free PATCOPY fills, common 8×8 two-color brushes, multibyte spacing and Symbol math glyphs are supported. |
| EMF+ | Common Only graphics, bounded embedded EMFs and centered elliptical gradients are supported. Dual files use the EMF stream unless they contain only comments with EMF+ drawing. Some GDI+ effects are approximated. |
| Fonts | System fonts are used and may be substituted. Install the source document's fonts for closer text fidelity. |

The Python binding uses a `cp311-abi3` extension. Build targets include Linux
x86-64/aarch64, Windows x64/ARM64 and macOS 14+ arm64. See the
[migration report](https://github.com/myhloli/metafile-render/blob/v1.0.0/docs/rust-migration.md) for local validation scope.

Approximated or skipped content is reported through `partial=True` and
`diagnostics`. Font substitution alone does not mark a
result as partial. Malformed, unsupported, or over-budget inputs can raise
`MetafileError`; the CLI reports conversion errors with a nonzero exit code.
A completed partial conversion exits with code `0`.

Text cleanup reports `text_control_filtered` when paragraph separators or
XML-invalid characters are removed from a single-line text run. This sets `partial=True`.
Explicit character advances, background rectangles and unrelated drawing
commands are preserved. Glyph coverage and text layout depend on installed fonts.

## Documentation and support

- [Agent skill](skills/metafile-render/SKILL.md) — conversion workflows and diagnostic handling for agents. Copy the `skills/metafile-render` directory into your agent's supported skills directory to use it.
- [Technical reference](https://github.com/myhloli/metafile-render/blob/main/docs/reference.md) — full API and CLI contracts, formats, fonts, and resource limits.
- [Development guide](https://github.com/myhloli/metafile-render/blob/main/docs/reference.md#development) — local checks, architecture, benchmarks, and publishing.
- [Report an issue](https://github.com/myhloli/metafile-render/issues) — include a sample file, conversion options, and diagnostics when possible.

## License

[MIT](https://github.com/myhloli/metafile-render/blob/main/LICENSE) · Copyright © 2026 Xiaomeng Zhao (myhloli).
