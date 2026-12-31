//! WMF、EMF 及 EMF+ 图元的有界解析与跨平台回放。
//! 按文件签名识别类型，路径、图像、文字和画布共享同一份图形指令。
#![forbid(unsafe_code)]
mod geometry;
mod headers;
mod model;
mod reader;
pub use geometry::*;
pub use headers::{Header, bounded_canvas_size, prepare_metafile};
pub use model::*;

pub mod limits {
    pub const MAX_GENERATED_SVG_BYTES: usize = 64 * 1024 * 1024;
    pub const MAX_METAFILE_BYTES: usize = 128 * 1024 * 1024;
    pub const MAX_EMF_DEPTH: usize = 4;
    pub const MAX_CHILDREN: usize = 64;
    pub const MAX_RECORDS: usize = 1_000_000;
    pub const MAX_POINTS_PER_RECORD: usize = 1_000_000;
    pub const MAX_TOTAL_POINTS: usize = 5_000_000;
    pub const MAX_COMMANDS: usize = 100_000;
    pub const MAX_OBJECTS: usize = 65_536;
    pub const MAX_STATE_DEPTH: usize = 64;
    pub const MAX_CLIP_OPERATIONS: usize = 64;
    pub const MAX_TOTAL_CLIP_OPERATIONS: usize = 100_000;
    pub const MAX_DIAGNOSTICS: usize = 256;
    pub const MAX_CANVAS_DIMENSION: u32 = 8192;
    pub const MAX_CANVAS_PIXELS: u64 = 16_000_000;
    pub const MAX_RENDER_WORK_PIXELS: u64 = 512_000_000;
    pub const MAX_EMBEDDED_BITMAP_BYTES: usize = 128 * 1024 * 1024;
    pub const MAX_FLATTENED_POINTS: usize = 5_000_000;
}

pub use MetafileError::{Invalid, Malformed, ResourceLimit, Unsupported};
/// 使用一致的格式错误，避免暴露内部借用或第三方库类型。
fn bad(message: impl Into<String>) -> MetafileError {
    Malformed(message.into())
}
/// 在分配目标或生成指令前报告超额。
fn limit(message: impl Into<String>) -> MetafileError {
    ResourceLimit(message.into())
}
mod commands;
mod context;
pub use commands::*;
mod fonts;
mod gdi;
pub mod records;

/// 将原始图元解码为带来源位置、尺寸及诊断的跨后端绘制指令。
pub fn parse_metafile(data: &[u8], options: RenderOptions) -> Result<MetafileDocument> {
    parse_document(data, options, None, false)
}

/// 子图有独立的状态、字体和画布。按值传入累计预算，失败时也向上一层结算已消耗的资源。
fn parse_document(
    data: &[u8],
    options: RenderOptions,
    parent: Option<&mut context::Context>,
    only: bool,
) -> Result<MetafileDocument> {
    if let Some(owner) = parent.as_ref()
        && (owner.depth >= limits::MAX_EMF_DEPTH || owner.usage.children >= limits::MAX_CHILDREN)
    {
        return Err(limit("nested metafile exceeds depth or count budget"));
    }
    let (header, use_plus) = headers::playback_header(data, options, only)?;
    let input = reader::Reader::new(data).sub(0, header.record_end)?;
    let mut player = gdi::Player::new(header);
    player.ctx.dpi = options.dpi;
    if let Some(owner) = parent.as_ref() {
        player.ctx.depth = owner.depth + 1;
        player.ctx.usage = owner.usage;
        player.ctx.usage.children += 1;
    }
    let result = if use_plus {
        plus::replay(&mut player, input)
    } else {
        reader::records(input, header.record_start, header.source_format, |record| {
            player.ctx.location = record.location();
            match header.source_format {
                MetafileSourceFormat::Emf => player.emf(record.kind, record.data),
                MetafileSourceFormat::Wmf => player.wmf(record.kind, record.data.tail(6)?),
            }
        })
    };
    if let Some(owner) = parent {
        owner.usage = player.ctx.usage;
    }
    result?;
    player.ctx.finish(player.header)
}
mod encode;
mod plus;
mod render;
pub use render::render_metafile;
pub mod kernels;
pub use reader::{identify_metafile, wmf_comments};
