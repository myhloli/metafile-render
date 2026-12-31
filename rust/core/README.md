# metafile-render

Embed WMF, EMF and EMF+ graphics in a viewer or export them to SVG, PNG,
JPEG and WebP. This crate implements parsing, drawing, text, clipping and
image encoding in Rust. The library and standalone CLI run without Office,
a script interpreter, a system GDI renderer or an external executable.

Use Rust 1.98 or newer. The optional `cli` feature
enables the executable and its command-line dependencies.

```toml
[dependencies]
metafile-render = { git = "https://github.com/myhloli/metafile-render", tag = "v1.0.0", default-features = false }
```

```rust
use metafile_render::{MetafileOutputFormat, RenderOptions, render_metafile};

/// 读取二进制输入并导出带内嵌后备图的 SVG。
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let input = std::fs::read("input.emf")?;
    let result = render_metafile(&input, RenderOptions {
        output_format: MetafileOutputFormat::Svg,
        ..Default::default()
    })?;
    for item in &result.diagnostics {
        eprintln!("{} {:?}", item.code, item.location);
    }
    std::fs::write("output.svg", result.data)?;
    Ok(())
}
```

From the repository root, run the standalone command with

```sh
cargo run --locked --release --manifest-path rust/Cargo.toml -p metafile-render -- input.wmf -o result.png --size 800 600
```

`render_metafile` defaults to a transparent PNG at 200 DPI. `prepare_metafile`
reads the header. `parse_metafile` returns the bounded drawing commands and
diagnostics. Check `partial` for approximations, `width` and `height` for the
actual canvas, and `MetafileError::code()` on failure. Both `Auto` and `Replay`
use the same engine. Dual files normally use the EMF stream. Comment-only
Dual files with drawing records use EMF+ once. Only files replay the
supported EMF+ operations and GetDC drawing. System fonts influence text
layout. The final fallback font is embedded. See [the reference](https://github.com/myhloli/metafile-render/blob/v1.0.0/docs/reference.md)
for supported records and limits, and [notices](fonts/NOTICE) for attribution.
