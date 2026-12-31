//! EMF+ 的对象槽、分段数据和对象声明解析。
use super::{cursor::Cursor, *};
use crate::context::Context;
use crate::reader::Reader;

#[derive(Clone, Debug)]
pub(super) struct PlusPen {
    pub pen: Pen,
    pub unit: u32,
    pub miter: f64,
}
#[derive(Clone, Debug, Default)]
pub(super) struct Format {
    pub flags: u32,
    pub align: u32,
    pub vertical: u32,
}
#[derive(Clone, Debug)]
pub(super) enum Object {
    Brush(Option<Paint>),
    Pen(PlusPen),
    Path(Arc<Path>),
    Image(Arc<[u8]>, Matrix),
    Region(Option<Rect>),
    Font(Font, u32),
    Format(Format),
    Attributes,
    Unsupported,
}

struct Partial {
    slot: usize,
    kind: u16,
    size: usize,
    data: Vec<u8>,
}
pub(super) struct Table {
    values: [Option<Object>; 64],
    partial: Option<Partial>,
}
impl Default for Table {
    /// 固定大小对象表，未定义的槽不得当作空对象引用。
    fn default() -> Self {
        Self {
            values: std::array::from_fn(|_| None),
            partial: None,
        }
    }
}
impl Table {
    /// 判断是否正在重组跨记录的对象。
    pub fn pending(&self) -> bool {
        self.partial.is_some()
    }

    /// 不支持的声明占据原有槽并上报局部跳过；类型或编号错配则中止。
    pub fn get(&self, slot: u32, ctx: &mut Context) -> Result<&Object> {
        let v = self
            .values
            .get(slot as usize)
            .and_then(Option::as_ref)
            .ok_or_else(|| bad(format!("undefined EMF+ object: {slot}")))?;
        if matches!(v, Object::Unsupported) {
            ctx.warn(
                "emfplus_object_skipped",
                format!("drawing references unsupported object {slot}"),
            );
        }
        Ok(v)
    }
    /// 校验续块的类型、槽号和累计长度，只有完整对象允许替换旧声明。
    pub fn define(&mut self, flags: u16, c: &mut Cursor<'_>, ctx: &mut Context) -> Result<()> {
        let slot = usize::from(flags & 255);
        let kind = (flags >> 8) & 127;
        let more = flags & 0x8000 != 0;
        if slot >= 64 || kind == 0 {
            return Err(bad("invalid EMF+ object slot or type"));
        }
        let total = if more {
            let n = c.u32()? as usize;
            if n == 0 || n > MAX_METAFILE_BYTES {
                return Err(limit("EMF+ continued object exceeds byte budget"));
            }
            Some(n)
        } else {
            None
        };
        let chunk = c.rest()?;
        ctx.object(chunk.len())?;
        if let Some(part) = &self.partial {
            if part.slot != slot || part.kind != kind || total.is_some_and(|n| n != part.size) {
                return Err(bad("mismatched EMF+ continued object"));
            }
        } else {
            self.values[slot] = Some(Object::Unsupported);
            if let Some(size) = total {
                self.partial = Some(Partial {
                    slot,
                    kind,
                    size,
                    data: vec![],
                });
            }
        }
        let owned;
        let data = if let Some(part) = &mut self.partial {
            let remaining = part.size - part.data.len();
            if chunk.len() > remaining && (more || chunk.len() - remaining > 3) {
                return Err(bad("EMF+ continued object exceeds declared length"));
            }
            part.data
                .extend_from_slice(&chunk[..chunk.len().min(remaining)]);
            // 部分生成器在最后一片仍置 C 位。收到 TotalObjectSize 指定的全部字节即完成。
            if more && part.data.len() < part.size {
                return Ok(());
            }
            if part.data.len() != part.size {
                return Err(bad("incomplete EMF+ object data"));
            }
            owned = self.partial.take().expect("continued object").data;
            &owned[..]
        } else {
            chunk
        };
        let obj = parse(
            kind,
            &mut Cursor::new(Reader {
                data,
                base: c.r.base,
            }),
            ctx,
        )?;
        if let Object::Path(path) = &obj {
            ctx.points(path.point_count())?;
        }
        self.values[slot] = Some(obj);
        Ok(())
    }
}

/// 返回具体对象槽类型错误。
pub(super) fn wrong_type(slot: u32) -> MetafileError {
    bad(format!("EMF+ object {slot} has unexpected type"))
}

/// 画刷按明确定义的代表色退化，纹理没有代表色时跳过对应填充。
fn brush(c: &mut Cursor<'_>, ctx: &mut Context) -> Result<Option<Color>> {
    c.version()?;
    let kind = c.u32()?;
    let color = match kind {
        0 => return Ok(Some(Color::argb(c.u32()?))),
        1 => {
            c.u32()?;
            let color = c.u32()?;
            c.u32()?;
            color
        }
        4 => {
            c.u32()?;
            c.u32()?;
            c.rect(false)?;
            let color = c.u32()?;
            c.take(12)?;
            color
        }
        3 => {
            c.u32()?;
            c.u32()?;
            let color = c.u32()?;
            c.point(false)?;
            let n = c.count()?;
            c.take(n * 4)?;
            color
        }
        _ => {
            ctx.warn(
                "emfplus_unsupported_brush",
                format!("brush type {kind} has no supported representative color; drawing skipped"),
            );
            return Ok(None);
        }
    };
    ctx.warn(
        "emfplus_brush_approximation",
        format!("brush type {kind} uses a representative solid color"),
    );
    Ok(Some(Color::argb(color)))
}

/// 解码带 RLE 或逐点类型的路径，并验证所有三次曲线均有完整控制点。
pub(super) fn path(c: &mut Cursor<'_>) -> Result<Path> {
    let n = c.count()?;
    let flags = c.u32()?;
    let p = c.points(n, flags)?;
    let types = if flags & 0x0800 != 0 {
        let mut types = Vec::with_capacity(n);
        while types.len() < n {
            let run = c.u8()?;
            let ty = c.u8()?;
            let repeat = (run & 63) as usize;
            if repeat == 0 || types.len() + repeat > n || run & 64 == 0 {
                return Err(bad("invalid EMF+ path type run"));
            }
            types.resize(types.len() + repeat, ty);
        }
        types
    } else {
        c.take(n)?.to_vec()
    };
    let mut path = Path::default();
    let mut i = 0;
    while i < n {
        match types[i] & 7 {
            0 => path.move_to(p[i]),
            1 if path.current.is_some() => path.line_to(p[i]),
            3 if path.current.is_some() => {
                if i + 2 >= n || types[i..i + 3].iter().any(|v| v & 7 != 3) {
                    return Err(bad("incomplete EMF+ Bezier path segment"));
                }
                path.cubic_to(p[i], p[i + 1], p[i + 2]);
                i += 2;
            }
            _ => return Err(bad("invalid EMF+ path point type or missing start")),
        }
        if types[i] & 128 != 0 {
            path.close();
        }
        i += 1;
    }
    c.finish()?;
    Ok(path)
}

/// 按标志的位序读取画笔扩展字段，分别报告不支持的端帽、复合笔和变换。
fn pen(c: &mut Cursor<'_>, ctx: &mut Context) -> Result<PlusPen> {
    const WARN: &str = "emfplus_pen_approximation";
    if c.u32()? != 0 {
        return Err(bad("invalid EMF+ pen type"));
    }
    let (flags, unit, width) = (c.u32()?, c.u32()?, c.float()?);
    if flags & !0x1fff != 0 || width < 0. || unit > 6 {
        return Err(bad("invalid EMF+ pen flags, unit or width"));
    }
    if flags & 1 != 0 {
        c.matrix()?;
        ctx.warn(WARN, "pen-specific transform ignored");
    }
    let start = if flags & 2 != 0 { c.u32()? } else { 0 };
    let end = if flags & 4 != 0 { c.u32()? } else { 0 };
    let join = if flags & 8 != 0 { c.u32()? } else { 0 };
    let miter = if flags & 16 != 0 {
        c.float()?.max(1.)
    } else {
        10.
    };
    let style = if flags & 32 != 0 { c.u32()? } else { 0 };
    if flags & 64 != 0 && c.u32()? != 0 {
        ctx.warn(WARN, "dash caps use the standard stroke caps");
    }
    if flags & 128 != 0 && c.float()? != 0. {
        ctx.warn(WARN, "dash offset ignored");
    }
    let mut dashes = Vec::new();
    if flags & 256 != 0 {
        for _ in 0..c.count()? {
            dashes.push(c.float()?);
        }
        if dashes.iter().any(|v| *v <= 0.) {
            return Err(bad("EMF+ dash lengths must be positive"));
        }
    }
    if flags & 512 != 0 && c.u32()? != 0 {
        ctx.warn(WARN, "pen alignment uses centered strokes");
    }
    if flags & 1024 != 0 {
        let n = c.count()?;
        c.take(n * 4)?;
        ctx.warn(WARN, "compound pen uses a single stroke");
    }
    for flag in [2048, 4096] {
        if flags & flag != 0 {
            let n = c.u32()? as usize;
            c.take(n)?;
            ctx.warn(WARN, "custom line cap ignored");
        }
    }
    let fill = brush(c, ctx)?;
    if start != end || start > 2 || join > 2 {
        ctx.warn(
            WARN,
            "unsupported or asymmetric caps/joins use standard strokes",
        );
    }
    if dashes.is_empty() {
        dashes = match style {
            0 => vec![],
            1 => vec![3., 1.],
            2 => vec![1., 1.],
            3 => vec![3., 1., 1., 1.],
            4 => vec![3., 1., 1., 1., 1., 1.],
            _ => {
                ctx.warn(WARN, "unknown dash style uses a solid stroke");
                vec![]
            }
        };
    }
    Ok(PlusPen {
        pen: Pen {
            color: fill.unwrap_or(Color::argb(0)),
            width,
            style: 0,
            cosmetic: false,
            null: fill.is_none(),
            cap: match start {
                1 => "square",
                2 => "round",
                _ => "flat",
            },
            join: match join {
                1 => "bevel",
                2 => "round",
                _ => "miter",
            },
            dashes,
        },
        unit,
        miter,
    })
}

/// 分派各类有界图形对象，跳过的对象也占用对应槽。
fn parse(kind: u16, c: &mut Cursor<'_>, ctx: &mut Context) -> Result<Object> {
    if kind == 1 {
        if c.r.u32(4).ok() == Some(3)
            && let Ok(g) = gradient::Gradient::read(Cursor::new(c.r))
        {
            ctx.points(13)?;
            return Ok(Object::Brush(Some(Paint::Gradient(Arc::new(g)))));
        }
        return Ok(Object::Brush(brush(c, ctx)?.map(Paint::Solid)));
    }
    c.version()?;
    Ok(match kind {
        2 => Object::Pen(pen(c, ctx)?),
        3 => Object::Path(Arc::new(path(c)?)),
        4 => return region(c, ctx),
        5 => return bitmap(c, ctx),
        6 => {
            let (size, unit, style) = (c.float()?, c.u32()?, c.u32()?);
            c.u32()?;
            let len = c.count()?;
            let face_name = c.text(len)?.trim_end_matches('\0').to_string();
            if size <= 0. || unit > 6 {
                return Err(bad("invalid EMF+ font size or unit"));
            }
            c.finish()?;
            Object::Font(
                Font {
                    face_name,
                    height: -size,
                    weight: if style & 1 != 0 { 700 } else { 400 },
                    italic: style & 2 != 0,
                    underline: style & 4 != 0,
                    strikeout: style & 8 != 0,
                    ..Default::default()
                },
                unit,
            )
        }
        7 => {
            let flags = c.u32()?;
            c.u32()?;
            let (align, vertical) = (c.u32()?, c.u32()?);
            c.take(12)?;
            let hotkey = c.u32()?;
            c.float()?;
            c.float()?;
            let (tracking, trimming) = (c.float()?, c.u32()?);
            if hotkey != 0 || (tracking - 1.).abs() > 1e-6 || trimming != 0 {
                ctx.warn(
                    "emfplus_text_approximation",
                    "advanced string formatting uses basic alignment and clipping",
                );
            }
            let (tabs, ranges) = (c.count()?, c.count()?);
            c.take(tabs * 4 + ranges * 8)?;
            c.finish()?;
            if align > 2 || vertical > 2 {
                return Err(bad("invalid EMF+ string alignment"));
            }
            if tabs != 0 || ranges != 0 {
                ctx.warn(
                    "emfplus_text_approximation",
                    "tab stops and character ranges use basic text layout",
                );
            }
            Object::Format(Format {
                flags,
                align,
                vertical,
            })
        }
        8 => {
            c.u32()?;
            c.u32()?;
            c.take(12)?;
            c.finish()?;
            Object::Attributes
        }
        _ => {
            ctx.warn(
                "emfplus_unsupported_object",
                format!("object type {kind} is not implemented"),
            );
            Object::Unsupported
        }
    })
}

/// 只接受空域、全域、矩形及矩形交集。按节点计数和待填的子节点数核实整棵前缀树，无需递归。
fn region(c: &mut Cursor<'_>, ctx: &mut Context) -> Result<Object> {
    let nodes = c.u32()? as usize;
    let mut pending = 1;
    let mut area: Option<Rect> = None;
    if nodes <= 2 * MAX_CLIP_OPERATIONS {
        for _ in 0..=nodes {
            if pending == 0 {
                return Err(bad("too many EMF+ region nodes"));
            }
            pending -= 1;
            let rect = match c.u32()? {
                1 => {
                    pending += 2;
                    continue;
                }
                0x10000000 => c.rect(false)?.normalized(),
                0x10000002 => Rect::default(),
                0x10000003 => continue,
                _ => {
                    ctx.warn(
                        "emfplus_unsupported_object",
                        "complex EMF+ regions are unsupported",
                    );
                    return Ok(Object::Unsupported);
                }
            };
            area = Some(if let Some(a) = area {
                let (l, t) = (a.left.max(rect.left), a.top.max(rect.top));
                Rect::new(
                    l,
                    t,
                    l.max(a.right.min(rect.right)),
                    t.max(a.bottom.min(rect.bottom)),
                )
            } else {
                rect
            });
        }
        if pending != 0 {
            return Err(bad("incomplete EMF+ region tree"));
        }
        c.finish()?;
        return Ok(Object::Region(area));
    }
    ctx.warn(
        "emfplus_unsupported_object",
        "complex EMF+ regions are unsupported",
    );
    Ok(Object::Unsupported)
}

/// 在图像对象声明的范围内复用同一个 EMF 回放器。源裁剪仍以子图的设备坐标表示。
fn nested(c: &mut Cursor<'_>, ctx: &mut Context) -> Result<Object> {
    let kind = c.u32()?;
    let len = c.u32()? as usize;
    let raw = c.take(len)?;
    c.finish()?;
    if !(3..=5).contains(&kind) || identify_metafile(raw) != Some(MetafileSourceFormat::Emf) {
        ctx.warn(
            "emfplus_unsupported_image",
            "unsupported embedded metafile type",
        );
        return Ok(Object::Unsupported);
    }
    let options = RenderOptions {
        dpi: ctx.dpi,
        ..Default::default()
    };
    let doc = crate::parse_document(raw, options, Some(ctx), kind == 4)?;
    let pixels = crate::render::embedded(&doc, ctx)?;
    Ok(Object::Image(pixels, doc.matrix(1)))
}

/// 在像素分配前同步限制维度和总面积。
fn image_size(w: i64, h: i64) -> Result<()> {
    if w <= 0 || h <= 0 {
        return Err(bad("invalid EMF+ bitmap dimensions"));
    }
    if w.max(h) > MAX_CANVAS_DIMENSION as i64 || w * h > MAX_CANVAS_PIXELS as i64 {
        return Err(limit("EMF+ bitmap dimensions exceed pixel budget"));
    }
    Ok(())
}

/// 解码压缩图片或带符号步长的 BGR(A) 数据，输出规范 RGBA PNG。
fn bitmap(c: &mut Cursor<'_>, ctx: &mut Context) -> Result<Object> {
    use image::{ImageFormat, Rgba, RgbaImage};
    let image_type = c.u32()?;
    if image_type == 2 {
        return nested(c, ctx);
    }
    if image_type != 1 {
        ctx.warn(
            "emfplus_unsupported_image",
            "nested metafile images are not supported",
        );
        return Ok(Object::Unsupported);
    }
    let (w, h, stride) = (c.i32()?, c.i32()?, c.i32()?);
    let (pixel_format, encoding) = (c.u32()?, c.u32()?);
    let bytes = c.rest()?;
    if bytes.len() > MAX_EMBEDDED_BITMAP_BYTES {
        return Err(limit("EMF+ image payload exceeds byte budget"));
    }
    let image = match encoding {
        1 => {
            let err = |_| bad("EMF+ bitmap cannot be decoded");
            let format = image::guess_format(bytes).map_err(err)?;
            if !matches!(format, ImageFormat::Png | ImageFormat::Jpeg) {
                ctx.warn(
                    "emfplus_unsupported_image",
                    format!(
                        "compressed image format {} skipped",
                        format!("{format:?}").to_uppercase()
                    ),
                );
                return Ok(Object::Unsupported);
            }
            let source = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
            let (width, height) = source.into_dimensions().map_err(err)?;
            image_size(width.into(), height.into())?;
            image::load_from_memory_with_format(bytes, format)
                .map_err(err)?
                .into_rgba8()
        }
        0 => {
            image_size(w.into(), h.into())?;
            let depth = (pixel_format >> 8) & 255;
            if pixel_format & 0x10000 != 0 || !matches!(depth, 24 | 32) {
                ctx.warn(
                    "emfplus_unsupported_image",
                    format!("raw pixel format {pixel_format:#x} skipped"),
                );
                return Ok(Object::Unsupported);
            }
            let row = stride.unsigned_abs() as usize;
            let pixel = (depth / 8) as usize;
            if row < w as usize * pixel || row * h as usize > bytes.len() {
                return Err(bad("EMF+ bitmap stride or pixel data is invalid"));
            }
            if row * h as usize > MAX_EMBEDDED_BITMAP_BYTES {
                return Err(limit("EMF+ raw bitmap exceeds byte budget"));
            }
            RgbaImage::from_fn(w as u32, h as u32, |x, y| {
                let y = if stride > 0 { y } else { h as u32 - y - 1 };
                let data = &bytes[y as usize * row + x as usize * pixel..];
                let a = if depth == 32 && pixel_format & 0x40000 != 0 {
                    data[3]
                } else {
                    255
                };
                let direct = |v: u8| {
                    if a != 0 && a != 255 && pixel_format & 0x80000 != 0 {
                        (u16::from(v) * 255 / u16::from(a)).min(255) as u8
                    } else {
                        v
                    }
                };
                Rgba([direct(data[2]), direct(data[1]), direct(data[0]), a])
            })
        }
        _ => return Err(bad("invalid EMF+ bitmap encoding")),
    };
    let data = crate::encode::png(&image, None)?;
    if data.len() > MAX_EMBEDDED_BITMAP_BYTES {
        return Err(limit("EMF+ normalized bitmap exceeds byte budget"));
    }
    ctx.decoded(image.as_raw().len() + data.len())?;
    Ok(Object::Image(data.into(), Matrix::IDENTITY))
}
