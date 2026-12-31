# Technical reference

API contracts, rendering behavior, and contributor workflows for Metafile Render.
For installation and a first conversion, start with the
[English README](https://github.com/myhloli/metafile-render/blob/main/README.md) or
[中文 README](https://github.com/myhloli/metafile-render/blob/main/README_zh-CN.md).

## Contents

- [Requirements](#requirements)
- [Python API](#python-api)
- [Command line](#command-line)
- [Output formats](#output-formats)
- [Backend selection](#backend-selection)
- [Rendering and fonts](#rendering-and-fonts)
- [Resource limits](#resource-limits)
- [Development](#development)
- [Internal architecture](#internal-architecture)
- [Benchmarks and fixtures](#benchmarks-and-fixtures)
- [Publishing](#publishing)

## Requirements

The [Rust library and CLI](../rust/core/README.md) require Rust 1.98 or newer
to build. The standalone executable has no Python dependency. The optional
binding targets GIL-enabled CPython 3.11–3.15 and has no third-party Python
runtime dependencies. Source builds require Rust. Pillow and the original
clipping implementation are used only by developer tests and reference tools.

The five wheels target `cp311-abi3` and run on standard CPython 3.11 through
3.15. Free-threaded builds such as `3.15t` require a different ABI and are
outside this release.

## Python API

```python
from pathlib import Path
from metafile_render import MetafileError, render_metafile

try:
    result = render_metafile(
        Path("input.emf").read_bytes(),
        output_format="svg",
        dpi=None,  # defaults to 200 for every output format
        size_hint=None,
        backend="auto",  # "replay" selects the same portable engine
    )
except MetafileError as error:
    print(error.code, str(error))
else:
    Path("output.svg").write_bytes(result.data)
    print(result.width, result.height, result.media_type, result.partial)
    for diagnostic in result.diagnostics:
        print(diagnostic.code, diagnostic.message)
```

`render_metafile(data: bytes, *, output_format="png", dpi=None, size_hint=None, backend="auto")`
returns a `MetafileRenderResult`. Omitted or `None` DPI means **200 DPI for SVG,
PNG, JPEG, and WebP**. An explicit `dpi` must be an integer from 1 through 1200;
`size_hint`, when supplied, is a pair of positive unsigned 64-bit pixel dimensions, useful
for standard WMF images without physical dimensions. Resource limits may reduce
the actual canvas size.

`data` must be `bytes`. A supplied `size_hint` takes precedence over dimensions
derived from the file and DPI, subject to canvas and render-work limits.

When the requested canvas exceeds the render-work budget, it is proportionally
downscaled (rounding down to whole pixels, with a minimum of one pixel per side).
Work units count drawing commands plus their clip operations. The actual canvas
satisfies both the canvas limits and `width * height * work_units <= 512_000_000`.
The `canvas_downscaled` warning reports requested and actual dimensions and the
budget reason. Downscaling alone does not set `partial`; existing content warnings
remain. All formats use this sizing policy. DPI metadata
keeps the requested value, as with existing canvas downscaling. Input limits and
workloads that cannot fit even a 1×1 canvas still raise resource-limit errors.

The returned `MetafileRenderResult` is an immutable dataclass:

| Field | Value |
| :--- | :--- |
| `data` | Encoded image bytes |
| `output_format` | `svg`, `png`, `jpeg`, or `webp` |
| `media_type` | `image/svg+xml`, `image/png`, `image/jpeg`, or `image/webp` |
| `width`, `height` | Actual output dimensions in pixels |
| `source_format` | `wmf` or `emf` |
| `emfplus_mode` | `none`, `only`, or `dual` |
| `partial` | Whether content was approximated or skipped |
| `diagnostics` | Tuple of immutable `MetafileDiagnostic` objects |

Each diagnostic has `code`, `level` (`info`, `warning`, or `error`), and `message`.
Its optional `record_type`, `record_index`, and byte `offset` locate the source
record; unavailable locations are `None`.

Public exports are `render_metafile`, `MetafileOutputFormat`,
`MetafileBackend`, `MetafileRenderResult`, `MetafileDiagnostic`, `MetafileError`,
`MetafileMalformedError`, `MetafileResourceLimitError`, and `MetafileUnsupportedError`.
The parser, drawing models, and renderer internals are not a stable public API.
Invalid API arguments raise `TypeError` or `ValueError`; malformed, unsupported,
and over-budget images raise the corresponding `MetafileError` subclass.

| Exception | `code` | Meaning |
| :--- | :--- | :--- |
| `MetafileMalformedError` | `malformed` | Invalid metafile structure |
| `MetafileUnsupportedError` | `unsupported` | Unsupported input or unavailable output encoder |
| `MetafileResourceLimitError` | `resource_limit` | Input or rendering exceeds a fixed resource budget |

Catch `MetafileError` to handle all three; file reads and writes may separately
raise `OSError`. API format names use `jpeg`; `jpg` is only a CLI file extension.

## Command line

```bash
metafile-render input.emf -o output.svg
metafile-render input.wmf -o output.png --dpi 200 --size 800 600
metafile-render input.emf -o output.webp
python -m metafile_render input.emf -o output.jpg --force
metafile-render input.emf -o transparent.png --backend replay
metafile-render --version
```

| Argument | Meaning |
| :--- | :--- |
| `input` | Required source WMF or EMF path |
| `-o`, `--output` | Required destination path; its extension selects the format |
| `--dpi` | Integer from 1 to 1200; defaults to 200 |
| `--size WIDTH HEIGHT` | Two positive unsigned 64-bit pixel dimensions, subject to canvas limits |
| `--backend` | `auto` (default) or `replay` |
| `--force` | Replace an existing output file |
| `--version` | Print the installed package version and exit |
| `-h`, `--help` | Print usage and exit |

The output extension selects the format: `.svg`, `.png`, `.jpg`, `.jpeg`, or `.webp`
(case-insensitive). The output directory must exist. Existing output files are
preserved unless `--force` is supplied; input and output must be different files.
Completed outputs are published atomically. Input reads are bounded.

Exit codes: `0` for a completed conversion (including partial rendering), `1` for
conversion or filesystem errors, and `2` for invalid arguments. Diagnostics go to
stderr. Partial rendering is explicitly reported. Use the Python API to inspect
individual diagnostic fields.

## Output formats

Supported output format strings are `svg`, `png`, `jpeg`, and `webp`.
Replay preserves transparency in PNG and WebP; JPEG uses a white background at
quality 90. WebP uses lossy
quality 90. PNG/JPEG include the selected DPI metadata; WebP uses DPI
for pixel dimensions without adding EXIF resolution metadata.
SVG is self-contained, with embedded images and a PNG fallback in metadata.
Some raster operations and compound even-odd clips use a raster image wrapped in SVG to preserve transparent holes in older readers. SVG dimensions
also default to 200 DPI; embedded fallback images may use up to 2× sampling.
Their existing 96 × sampling-factor PNG display-density metadata is independent
of the API’s DPI-to-pixel calculation.

SVG uses `data-metafile-render="wmf-emf"`, PNG metadata ID
`metafile-render-raster-fallback`, and local clip IDs `metafile-render-clip-N`.
The generated-image marker is not authentication of an arbitrary SVG. Consumers
accepting externally supplied SVG should validate its structure independently.

## Backend selection

Both `backend="auto"` and `backend="replay"` select the Rust engine. The
options are retained for existing callers. Windows no longer invokes Pillow's
GDI backend. PNG and WebP now preserve transparency on Windows too. The
`native_backend_fallback` diagnostic belonged to the retired backend. A file
that previously depended on a Windows-specific record may produce a partial
render or a structured error. Check diagnostics before accepting the result.

## Rendering and fonts

Placeable and standard WMF and common EMF drawing records are supported.
For scalable WMF, the placeable frame supplies the playback viewport. Without
a frame or explicit viewport the first usable window supplies its dimensions.
Explicit viewports still win. The sign of the window controls axis direction.
Supported fills include PATCOPY in PATBLT and source-free DIBBITBLT, plus
uncompressed 8×8 two-color RGB and monochrome DIB brushes. SVG stores the
pattern area as a clipped PNG so labels and outlines remain vector elements.
GDI strings honor multibyte advance arrays. For Symbol and Euclid Symbol, narrow bytes
and wide F020–F0FF slots use the Adobe Symbol mapping bundled with the library.
Bracket pieces use their Unicode 3.2 code points. If strict Shift-JIS decoding
fails, valid Windows-31J text can supply additional Japanese characters.
When the requested East Asian face is missing on macOS, the font search includes
the system Arial Unicode file. Font availability still varies by machine.

EMF+ Only supports bounded object definitions (including continued objects), solid
brushes and pens, paths, basic shapes, world/page transforms, Save/Restore and
containers, rectangle/path clipping, compressed PNG/JPEG and common 24/32-bit
RGB/ARGB/PARGB bitmaps, and horizontal Unicode strings with basic alignment.
Unicode driver strings support explicit positions; glyph-index text is skipped.
Only files replay ordinary EMF drawing inside GetDC intervals in device
coordinates. Dual uses one stream. It normally uses the EMF fallback. When
the only records between the header and EOF are comments containing EMF+
drawing, the EMF+ stream is used with the physical frame. Embedded metafile
images honor their declared type including EMF+ Only and support source
cropping. Simple rectangular regions and intersections are supported.

The portable EMF+ engine prioritizes usable content over pixel-identical GDI+ reproduction:

- Tiled two-color path fills support centered, axis-aligned ellipses described
  by four cubic quadrants, including up to 4096 ordered blend positions.
  Other path gradients use the center color. Linear gradients use the start
  color. Hatch brushes use the foreground color. Texture fills without a
  representative color are skipped.
- Font substitutions, text spacing, antialiasing and bitmap sampling can differ
  from native GDI+. Advanced wrapping, trimming and text formatting are approximated.
- Complex regions, cardinal splines, embedded WMFs, glyph-index or
  vertical text, image effects and custom caps are not fully implemented.
- SourceCopy uses SourceOver. Non-default quality settings use the existing renderer.
- Unsupported objects replace their slots with an unavailable object; stale objects
  are never reused. Unsafe unsupported state changes stop later drawing while the
  remaining record boundaries are still checked.

Approximations and skipped features produce `partial=True` with diagnostic codes,
record types and source offsets. EMF+ Only files with no supported drawing operations
raise `MetafileUnsupportedError`. Malformed structures and resource overflows
continue to raise their specific errors. This is not complete GDI+ compatibility.

Font lookup uses installed system fonts and common aliases, trying matching
bold/italic styles before the regular face, then the embedded Aileron fallback.
`font_substituted` informational diagnostics identify replacements at their source
record; font substitution alone does not change `partial`. Install the fonts used by the source document for closer text fidelity;
glyph coverage and measurements can vary across systems. The fallback has limited glyph coverage.

## Resource limits

Fixed budgets bound input bytes, record and object counts, nesting, geometry,
embedded images, and rendering work. Input is limited to 128 MiB; generated SVG
is limited to 64 MiB. The canvas is limited to 8192 per side and 16 million pixels.
Nested EMFs allow four levels and at most 64 child documents in total.
The tree shares cumulative limits on object bytes, decoded images, commands,
points and clips. Nested raster work is also capped at 512 million pixel operations.

## Development

Run these commands from the repository root:

```bash
uv venv .venv
uv pip install --python .venv/bin/python -e ".[dev]"
.venv/bin/python -m pytest
.venv/bin/python -m ruff check .
.venv/bin/python -m ruff format --check .
.venv/bin/python -m mypy src/metafile_render
.venv/bin/python tools/build_distributions.py dist-native
.venv/bin/python -m twine check dist-native/*.whl
.venv/bin/python tools/check_distributions.py dist-native
```

On Windows, the virtual environment interpreter is `.venv\Scripts\python.exe`.
CI targets CPython 3.11–3.15 on Linux, macOS and Windows. It checks the Rust
library in isolation and verifies the installed extension and CLI in a clean
environment. The optional test dependencies provide image decoding and real
presentation icons.

```bash
cargo test --manifest-path rust/Cargo.toml --locked --release -p metafile-render
cargo check --manifest-path rust/Cargo.toml --locked -p metafile-render --no-default-features
cargo clippy --manifest-path rust/Cargo.toml --locked --workspace --all-targets -- -D warnings
```

## Internal architecture

`rust/core` contains a standalone Rust crate. Header validation selects WMF,
EMF, EMF+ Only or the EMF stream of Dual. A per-document context counts records,
coordinates, objects, clips, image bytes and work. Typed paths, text, images
and clear operations retain their input locations. Both vector serialization
and raster playback use those commands. Glyph outlines, scan conversion,
boolean operations, resampling and encoding run inside the crate. Font lookup
uses a shared read-only index and a bounded per-call cache.

`rust/src` provides the PyO3 extension using abi3-py311. Rebuild older
extensions after a source update. The private protocol is 4. The extension
releases the GIL during Rust parsing and rendering. The Python package maps
parameters, results, diagnostics and exceptions and provides its existing
command line. Private parser snapshots are intended for regression tooling.
The former Python renderer, state machine and platform-specific backends have
been removed. The Rust package has no binding dependency when used by itself.

## Benchmarks and fixtures

Native GDI+ Only/Dual fixtures and reference PNGs are included in the source tests
under `tests/fixtures/gdiplus`. They are part of this MIT-licensed project; font
files are not embedded. Regenerate them on Windows with
`./tools/generate_emfplus_fixtures.ps1` or the "Generate GDI+ fixtures" workflow.
Geometric semantics are tested independently of font-specific pixel differences.

For timing and memory measurements, run `python tools/benchmark_rendering.py --replay`.
The same script without `--replay` can benchmark pre-0.3 releases on non-Windows
with identical inputs, explicit 144 DPI and fixed target dimensions. It reports
median conversion time, Python allocation peak, and process RSS high-water mark
where available. CI also uploads Only/Dual review outputs from each platform.

`tools/benchmark_pair.py` compares frozen source trees against a captured real
DOC workload. It runs correctness, paired timing and independent-process RSS
checks separately. Use `--require-native-after` when measuring Rust so a missing,
unused or debug extension cannot pass as a native performance result. The
October 2026 input, batch boundaries and acceptance rules are documented in
[the optimization plan](optimization-plan-2026-10-25.md).

The broader corpus is defined by a pinned upstream source catalog at
`tests/corpus/upstream-metafiles.json` plus actual Office caller captures.
`collect_metafile_corpus.py` preserves aliases and distinguishes actual calls,
embedded-only assets, generated controls and robustness samples.
`benchmark_corpus.py --reference ...` checks real candidate output against a
separate baseline; its timing values alone do not establish a paired speedup.
See [the corpus report](real-corpus-report-2026-10-25.md) for coverage and commands.

`tools/benchmark_corpus_pair.py` compares two source snapshots against that
frozen corpus baseline. It checks the complete input/format matrix, IR, encoded
bytes, fallback pixels, diagnostics and stable rejections before timing. Fresh
processes alternate AB/BA order; whole-corpus warm-up, timed calls and independent
RSS runs are separate. The report keeps primary sources and generated/robustness
controls separate and records per-case samples and actual Release Rust execution.

```bash
python tools/benchmark_corpus_pair.py --corpus /path/to/corpus --reference /path/to/baseline --before-source /path/to/before --after-source /path/to/after --output /path/to/new/paired-results
```

For comparisons against v0.4.2 use the [migration procedure](rust-migration.md).
It checks parsed records, error behavior and SVG structure, then decodes the
raster outputs. The older timing tools above require identical encoded bytes
and are suitable for comparisons within a single encoder generation.

## Publishing

Push the reviewed commit to main and wait for all CI jobs to pass. Tag that
exact commit with the version shared by the Python binding, the extension and
the Rust core. Run the Publish workflow manually on the stable tag, for example
`gh workflow run publish.yml --ref v1.0.0`. It verifies the tag and takes the
five approved wheels directly from successful main CI for that commit. PyPI
Trusted Publishing uses the `myhloli/metafile-render` repository, `publish.yml`
and the `pypi` environment. Only the wheels go to PyPI.

Each platform downloads its public wheel, verifies it against the approved
bytes and installs it in isolation. Attach the five wheels, five CLI archives,
offline Rust SDK and SHA256SUMS to the GitHub Release after verification.
Publishing a GitHub Release by itself does not trigger a PyPI upload.
