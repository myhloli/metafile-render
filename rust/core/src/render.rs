//! 渲染所需的缓存在每次调用结束即释放，多个调用之间不共享图元状态。
use crate::{context::Context, fonts::Resolved, *};
use std::{collections::HashSet, sync::Arc};
mod bitmap;
mod composite;
mod flatten;
mod paths;
mod resample;
mod scan;

type ClipEntry = (ClipStack, Matrix, (u32, u32), Option<Arc<[u8]>>);

#[derive(Default)]
struct Session {
    ctx: Context,
    budget: flatten::Budget,
    last_clip: Option<ClipEntry>,
    last_image: Option<(ImagePayload, Arc<image::RgbaImage>)>,
    reported: HashSet<(String, String)>,
}
impl Session {
    /// 加载一次字体，并对每个请求名称和实际字体组合仅报告一次替换。
    fn font(&mut self, font: &Font, location: RecordLocation) -> Resolved {
        let resolved = self.ctx.fonts.get(font);
        if let Some(reason) = resolved.reason
            && self.reported.insert((
                font.face_name.clone(),
                format!("{}{}", resolved.family, resolved.style),
            ))
        {
            self.ctx.report(
                "font_substituted",
                format!(
                    "{} -> {} {}: {reason}",
                    font.face_name, resolved.family, resolved.style
                ),
                DiagnosticLevel::Info,
                location,
            );
        }
        resolved
    }
}
mod text;
use image::{Rgba, RgbaImage};
use limits::*;

impl Session {
    /// 为所有命令共用一次像素预算检查、安全画布和坐标映射。
    fn raster(&mut self, doc: &MetafileDocument, requested: u32) -> Result<RgbaImage> {
        let factor = if requested == 1 {
            doc.raster_scale(4)
        } else {
            requested
        };
        let (w, h) = (
            doc.width.saturating_mul(factor),
            doc.height.saturating_mul(factor),
        );
        let pixels = w as u64 * h as u64;
        if w == 0 || h == 0 || w.max(h) > MAX_CANVAS_DIMENSION || pixels > MAX_CANVAS_PIXELS {
            return Err(limit("metafile render dimensions exceed canvas budget"));
        }
        if pixels > MAX_RENDER_WORK_PIXELS / doc.work() {
            return Err(limit(format!(
                "metafile exceeds max_render_work_pixels={MAX_RENDER_WORK_PIXELS}"
            )));
        }
        let mut canvas = RgbaImage::from_pixel(w, h, Rgba([255, 255, 255, 0]));
        let m = doc.matrix(factor);
        for cmd in &doc.commands {
            match &cmd.drawing {
                Drawing::Clear { color, .. } => {
                    let mask = self.clip(&cmd.clip, m, (w, h))?;
                    for (i, p) in canvas.pixels_mut().enumerate() {
                        if mask.as_ref().is_none_or(|v| v[i] != 0) {
                            p.0 = color.rgba();
                        }
                    }
                }
                Drawing::Path(t) => self.path(&mut canvas, t, &cmd.clip, m, factor)?,
                Drawing::Text(t) => self.text(&mut canvas, t, cmd, m)?,
                Drawing::Image(t) => self.image(&mut canvas, t, &cmd.clip, m)?,
            }
        }
        if requested == 1 && factor > 1 {
            Ok(resample::downsample(canvas, doc.width, doc.height))
        } else {
            Ok(canvas)
        }
    }
}
mod svg;

/// 按子图设备边界生成一份共享快照。分配画布前检查所有子图合计的像素工作量与位图占用。
pub(crate) fn embedded(doc: &MetafileDocument, ctx: &mut Context) -> Result<Arc<[u8]>> {
    let mut session = Session::default();
    let pixels = u64::from(doc.width) * u64::from(doc.height);
    let scale = u64::from(doc.raster_scale(4));
    let cost = pixels * scale * scale * doc.work();
    ctx.usage.nested_work = ctx.usage.nested_work.saturating_add(cost);
    if ctx.usage.nested_work > MAX_RENDER_WORK_PIXELS {
        return Err(limit(
            "nested metafile exceeds cumulative render work budget",
        ));
    }
    ctx.decoded(pixels as usize * 4)?;
    let png = encode::png(&session.raster(doc, 1)?, None)?;
    ctx.decoded(png.len())?;
    if doc.partial || session.ctx.partial {
        ctx.warn(
            "emfplus_nested_partial",
            "embedded metafile contains approximate or skipped operations",
        );
    }
    Ok(png.into())
}
/// 执行解码、回放、编码和同一上下文的诊断合并。两个后端选择均使用跨平台回放。
pub fn render_metafile(data: &[u8], options: RenderOptions) -> Result<MetafileRenderResult> {
    let mut doc = parse_metafile(data, options)?;
    let mut session = Session::default();
    session.ctx.partial = doc.partial;
    session.ctx.omitted = doc.omitted;
    session.ctx.diagnostics = std::mem::take(&mut doc.diagnostics);
    session.ctx.diagnostics.truncate(MAX_DIAGNOSTICS);
    let data = if options.output_format == MetafileOutputFormat::Svg {
        session.svg(&doc)?
    } else {
        encode::raster(&session.raster(&doc, 1)?, options)?
    };
    Ok(MetafileRenderResult {
        data,
        output_format: options.output_format,
        media_type: options.output_format.media_type(),
        width: doc.width,
        height: doc.height,
        source_format: doc.source_format,
        emfplus_mode: doc.emfplus_mode,
        partial: session.ctx.partial,
        diagnostics: session.ctx.frozen(),
    })
}
