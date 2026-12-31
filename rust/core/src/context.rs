//! 单次回放共享的诊断、预算与最终画布。
use crate::{limits::*, reader::Reader, *};

/// 同一根文档及其子图共用的累计计数。绘图状态和对象槽仍属于各自的回放器。
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Usage {
    points: usize,
    object_bytes: usize,
    decoded: usize,
    commands: usize,
    clips: usize,
    pub children: usize,
    pub nested_work: u64,
}

#[derive(Debug, Default)]
pub(crate) struct Context {
    pub fonts: fonts::FontCache,
    pub location: RecordLocation,
    pub commands: Vec<Command>,
    pub diagnostics: Vec<MetafileDiagnostic>,
    pub partial: bool,
    pub omitted: usize,
    pub usage: Usage,
    pub depth: usize,
    pub dpi: u32,
    clip_operations: usize,
}

impl Context {
    /// 记录影响可见结果的警告，达到上限后只保留累计数量。
    pub fn warn(&mut self, code: &'static str, message: impl Into<String>) {
        self.partial = true;
        self.report(code, message, DiagnosticLevel::Warning, self.location);
    }
    /// 仅提示近似映射或后端选项，不改变部分渲染标志。
    pub fn notice(&mut self, code: &'static str, message: impl Into<String>) {
        self.report(code, message, DiagnosticLevel::Warning, self.location);
    }
    /// 使用显式来源定位来自解析或编码端的诊断。
    pub fn report(
        &mut self,
        code: &'static str,
        message: impl Into<String>,
        level: DiagnosticLevel,
        location: RecordLocation,
    ) {
        if self.diagnostics.len() >= MAX_DIAGNOSTICS {
            self.omitted += 1;
            return;
        }
        self.diagnostics.push(MetafileDiagnostic {
            code,
            message: message.into(),
            level,
            location,
        });
    }
    /// 先验证单次记录的点数，再记入文档累计计费。
    pub fn points(&mut self, n: usize) -> Result<()> {
        if n > MAX_POINTS_PER_RECORD {
            return Err(limit(format!(
                "metafile record exceeds max_points_per_record={MAX_POINTS_PER_RECORD}"
            )));
        }
        self.usage.points += n;
        if self.usage.points > MAX_TOTAL_POINTS {
            return Err(limit(format!(
                "metafile exceeds max_total_points={MAX_TOTAL_POINTS}"
            )));
        }
        Ok(())
    }
    /// 对所有对象声明计费，包括随后被覆盖的对象。
    pub fn object(&mut self, n: usize) -> Result<()> {
        self.usage.object_bytes = self.usage.object_bytes.saturating_add(n);
        if self.usage.object_bytes > MAX_METAFILE_BYTES {
            return Err(limit("EMF+ cumulative objects exceed byte budget"));
        }
        Ok(())
    }
    /// 将位图的像素和编码数据一起记入文档限额。
    pub fn decoded(&mut self, n: usize) -> Result<()> {
        self.usage.decoded = self.usage.decoded.saturating_add(n);
        if self.usage.decoded > MAX_EMBEDDED_BITMAP_BYTES {
            return Err(limit("cumulative decoded images exceed byte budget"));
        }
        Ok(())
    }
    /// 在保留命令前完成命令数、裁剪总数与位图声明检查。
    pub fn emit(&mut self, drawing: Drawing, clip: ClipStack) -> Result<()> {
        if self.usage.commands >= MAX_COMMANDS {
            return Err(limit(format!(
                "metafile exceeds max_commands={MAX_COMMANDS}"
            )));
        }
        self.clip_operations += clip.len();
        self.usage.commands += 1;
        self.usage.clips += clip.len();
        if self.usage.clips > MAX_TOTAL_CLIP_OPERATIONS {
            return Err(limit(format!(
                "metafile exceeds max_total_clip_operations={MAX_TOTAL_CLIP_OPERATIONS}"
            )));
        }
        if let Drawing::Image(DrawImageCommand {
            image: ImagePayload::Dib { header, bits, .. },
            ..
        }) = &drawing
        {
            self.decoded(validate_dib(header, bits)?)?;
        }
        self.commands.push(Command {
            drawing,
            clip,
            location: self.location,
        });
        Ok(())
    }
    /// 只在取得最终快照时附加省略摘要，避免重复序列化改变计数。
    pub fn frozen(&self) -> Vec<MetafileDiagnostic> {
        let mut values = self.diagnostics.clone();
        if self.omitted > 0 {
            values.push(MetafileDiagnostic {
                code: "diagnostics_truncated",
                level: DiagnosticLevel::Warning,
                message: format!("omitted {} additional metafile diagnostics", self.omitted),
                location: Default::default(),
            });
        }
        values
    }
    /// 确定最终边界和输出分辨率，缩小画布仅标记诊断。
    pub fn finish(mut self, h: Header) -> Result<MetafileDocument> {
        let bounds = h
            .bounds
            .filter(Rect::usable)
            .or_else(|| {
                self.commands
                    .iter()
                    .filter_map(Command::bounds)
                    .map(Rect::normalized)
                    .reduce(Rect::union)
            })
            .filter(Rect::usable)
            .ok_or_else(|| Unsupported("metafile contains no visible output".into()))?
            .normalized();
        let request = h.pixel_size.unwrap_or_else(|| {
            (
                headers::pixels(bounds.width()),
                headers::pixels(bounds.height()),
            )
        });
        let (width, height) =
            bounded_canvas_size(request, self.commands.len() + self.clip_operations)?;
        if (u64::from(width), u64::from(height)) != request {
            self.report("canvas_downscaled",format!("metafile canvas was downscaled from {}x{} to {width}x{height} to satisfy canvas and render-work budgets",request.0,request.1),DiagnosticLevel::Warning,Default::default());
        }
        Ok(MetafileDocument {
            source_format: h.source_format,
            emfplus_mode: h.emfplus_mode,
            bounds,
            width,
            height,
            diagnostics: self.frozen(),
            omitted: self.omitted,
            commands: self.commands,
            partial: self.partial,
        })
    }
}

/// 验证核心和扩展 DIB 头部、像素预算及按 DWORD 对齐的未压缩行长度。
pub(crate) fn validate_dib(header: &[u8], bits: &[u8]) -> Result<usize> {
    let n = header.len() + bits.len();
    if n > MAX_EMBEDDED_BITMAP_BYTES {
        return Err(limit("embedded bitmap exceeds byte budget"));
    }
    let r = Reader::new(header);
    let size = r.size(0)?;
    let (w, h) = match size {
        12 => {
            r.bytes(0, 12)?;
            (i64::from(r.u16(4)?), i64::from(r.u16(6)?))
        }
        40.. => {
            r.bytes(0, size)?;
            (i64::from(r.i32(4)?), i64::from(r.i32(8)?).abs())
        }
        _ => {
            return Err(bad(format!(
                "unsupported or truncated DIB header size: {size}"
            )));
        }
    };
    if w <= 0 || h <= 0 || w * h > MAX_CANVAS_PIXELS as i64 {
        return Err(limit(format!(
            "DIB dimensions exceed pixel budget: {w}x{h}"
        )));
    }
    let depth = r.u16(if size == 12 { 10 } else { 14 })?;
    if size == 12 || matches!(r.u32(16)?, 0 | 3 | 6) {
        if !matches!(depth, 1 | 4 | 8 | 16 | 24 | 32) {
            return Err(bad(format!("invalid uncompressed DIB bit depth: {depth}")));
        }
        let required = (w as usize * depth as usize).div_ceil(32) * 4 * h as usize;
        if required > bits.len() {
            return Err(bad("uncompressed DIB pixel data is truncated"));
        }
    }
    Ok((w * h * 4) as usize + n)
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 重复读取诊断快照不能额外计费，截断数量须反映真实事件数。
    #[test]
    fn truncation_is_idempotent() {
        let mut c = Context::default();
        for i in 0..MAX_DIAGNOSTICS + 7 {
            c.warn("test", i.to_string());
        }
        let before = c.frozen();
        assert_eq!(c.frozen(), before);
        assert_eq!(before.len(), MAX_DIAGNOSTICS + 1);
        assert_eq!(
            before.last().unwrap().message,
            "omitted 7 additional metafile diagnostics"
        );
        assert!(c.partial);
    }
    /// 点数、原始对象、解码像素独立累计，在等值时成功，超出一单位即失败。
    #[test]
    fn cumulative_limits() {
        let mut c = Context::default();
        for _ in 0..MAX_TOTAL_POINTS / MAX_POINTS_PER_RECORD {
            c.points(MAX_POINTS_PER_RECORD).unwrap();
        }
        assert!(matches!(c.points(1), Err(ResourceLimit(_))));
        c.object(MAX_METAFILE_BYTES).unwrap();
        c.decoded(MAX_EMBEDDED_BITMAP_BYTES).unwrap();
        assert!(matches!(c.object(1), Err(ResourceLimit(_))));
        assert!(matches!(c.decoded(1), Err(ResourceLimit(_))));
    }
}
