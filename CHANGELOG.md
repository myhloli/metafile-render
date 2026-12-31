# Changelog

## 1.0.0

- Use one Rust engine for WMF, EMF and EMF+ parsing and rendering in the standalone CLI, Rust SDK and Python binding. The Python wheel has no third-party runtime dependencies.
- Keep the public Python API, structured errors, canvas limits and SVG with embedded PNG fallback. The standalone CLI and SDK work offline without Python or Office.
- Improve viewport mapping, symbol and multibyte text, bitmap patterns and nested EMF replay. Review `partial` and `diagnostics` for approximated records.
- Windows users upgrading from 0.4.x should compare raster output for their documents. Both `auto` and `replay` now select Rust. The Pillow GDI path and its fallback diagnostic are retired. PNG and WebP retain transparency. Fonts, spacing, antialiasing and support for Windows-specific records can differ. Private Python renderer modules have been removed.
- The official wheels support GIL-enabled CPython 3.11–3.14 on macOS arm64, Linux x86-64 and arm64, and Windows x64 and arm64. The Rust SDK requires Rust 1.98 or newer.

## 0.4.2

- Fix WMF/EMF text containing paragraph separators failing with Pillow 13.0 / RAQM 0.11.0. Clean single-line text before measurement and drawing, and remove XML-invalid characters before SVG output.
- Preserve explicit character advances, current-position updates, background rectangles, and clipping when control characters are removed. Keep EMF+ line breaks and Unicode shaping controls intact.
- Isolate known RAQM layout failures to the affected text command, with matching SVG and embedded PNG output. Report `text_control_filtered` or `text_layout_failed` diagnostics and `partial=True`; unrelated errors and resource limits still propagate.
- Add 98 regression cases and a Linux/Python 3.12 CI job requiring Pillow 13.0.0, RAQM 0.11.0, and CJK fonts. Public APIs, native protocol, and wheel platform support are unchanged.

Local validation passed 838 tests with four Windows-only skips, all 98 new cases on Pillow 11.0.0, and 18 normal-text PNG/SVG comparisons with byte-identical output against 0.4.1. See [issue #3](https://github.com/myhloli/metafile-render/issues/3).

## 0.4.1

- Execute ROP byte operations in the bundled Rust extension, writing directly into the final Python bytes buffer while preserving clipping and RGBA composition.
- Allocate WMF object handles using an unused-slot frontier and recycled-slot min-heap, preserving first-free-slot and selected-object semantics.
- Extend native point decoding and transformation to ordinary 16/32-bit EMF polylines and polygons; preserve current position, diagnostics, and resource charging.
- Advance the private native protocol to 3; rebuild the extension when updating a source checkout.

On macOS arm64, independent-process paired comparisons against 0.4.0 reduced an XOR replay sample from about 184 ms to 20 ms (89%), an 8,000-object WMF sample from 399 ms to 25 ms (94%), and a 20,000-point ordinary EMF polyline from 31 ms to 21 ms (34%). The primary corpus and the original DOC workload remained approximately unchanged. These targeted results are not a production-weighted average.

The local regression suite passes 740 tests with four Windows-only skips. The same native wheel passes isolated CPython 3.11/3.14 API/CLI checks and all 180 frozen corpus combinations with no output, diagnostic, or rejection differences. See the [fourth-round report](docs/optimization-round4-report-2026-10-25.md) for measurements and the recorded single-case timing difference.

## 0.4.0

### Compatibility

- Require GIL-enabled CPython 3.11–3.14 and the bundled Rust extension.
- Publish `cp311-abi3` wheels for Linux x86-64/aarch64 (glibc 2.28+), Windows x64/ARM64, and macOS 14+ arm64.
- Stop publishing pure Python wheels and source distributions. Python 3.10, free-threaded CPython, PyPy, Intel macOS, and musl are outside this release policy. Building from the repository requires Rust.
- Keep the public rendering API and `backend="auto"` / `backend="replay"` choices unchanged.
- Require pyclipper 1.3.0.post6+ on CPython 3.11–3.13, and 1.4.0+ on 3.14; older generated extension sources do not support the selected Python range.

### Rendering and performance

- Decode and transform common EMF point batches in Rust while preserving GDI state, diagnostics, and resource limits.
- Reuse record-local mapping matrices, skip identity clip operations, and cache SVG number formatting within each render.
- Limit large-canvas composition, opaque solid fills, and opaque strokes to their coverage regions; bound temporary image storage.
- Preserve encoded outputs, fallback pixels, diagnostics, partial rendering, and rejection behavior against frozen references.

On macOS arm64, a paired comparison with the published 0.3.1 package reduced complete `docx_01.doc` parsing time from about 951 ms to 650 ms (31.7%). Its 39 metafiles took about 851 ms versus 539 ms (36.3% less time). The third optimization round reduced the expanded primary corpus time by 29.1% relative to the previous candidate, including 41.6% for WMF, and reduced the whole-corpus process RSS peak by 19.4%. These are separate comparisons and are not additive.

### Validation tools

- Add a pinned 90-input EMF/WMF corpus with source hashes and distinct primary, generated-control, and robustness groups.
- Add independent-process AB/BA timing, RSS, full-output verification, and strict five-platform native-wheel release checks.
- Validate 180 SVG/PNG combinations and isolated CPython 3.11/3.14 wheel installations. Local tests pass 619 cases; Windows GDI checks run in Windows CI.
