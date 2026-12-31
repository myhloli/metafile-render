//! 文件头部、记录边界、EMF+ 模式及画布预算。
use crate::{
    EmfPlusMode as Mode, Invalid, MetafileSourceFormat as Format, Point, Rect, RenderOptions,
    Result, bad, limit,
    limits::*,
    reader::{Reader, comments, records},
};

#[derive(Debug, Clone, Copy)]
pub struct Header {
    pub source_format: Format,
    pub record_start: usize,
    pub record_end: usize,
    pub bounds: Option<Rect>,
    pub pixel_size: Option<(u64, u64)>,
    pub emfplus_mode: Mode,
    pub device_pixels_per_mm: Point,
    pub wmf_object_count: usize,
}
const PLACEABLE: u32 = 0x9ac6cdd7;

/// 校验容器及所有 EMF+ 子记录的结构，不由文件扩展名决定格式。
pub fn prepare_metafile(data: &[u8], options: RenderOptions) -> Result<Header> {
    playback_header(data, options, false).map(|(header, _)| header)
}

/// 在既有记录预扫描中确定播放路径，保留声明的 Only / Dual 类型供调用者查询。
pub(crate) fn playback_header(
    data: &[u8],
    options: RenderOptions,
    force_plus: bool,
) -> Result<(Header, bool)> {
    if data.is_empty() {
        return Err(bad("metafile data must not be empty"));
    }
    if data.len() > MAX_METAFILE_BYTES {
        return Err(limit(format!(
            "metafile exceeds max_metafile_bytes={MAX_METAFILE_BYTES}"
        )));
    }
    if !(1..=1200).contains(&options.dpi) {
        return Err(Invalid("dpi must be an integer between 1 and 1200".into()));
    }
    if matches!(options.size_hint, Some((0, _) | (_, 0))) {
        return Err(Invalid(
            "size_hint must contain two positive integers".into(),
        ));
    }
    let r = Reader::new(data);
    let dpi = f64::from(options.dpi);
    let size = options.size_hint;
    if data.len() >= 44 && r.u32(0)? == 1 && r.u32(40)? == 0x464d4520 {
        return emf(r, dpi, size, force_plus);
    }
    let off = if data.len() >= 22 && r.u32(0)? == PLACEABLE {
        22
    } else {
        0
    };
    if data.len() >= off + 18 && matches!(r.u16(off)?, 1 | 2) && r.u16(off + 2)? == 9 {
        return Ok((wmf(r, off, dpi, size)?, false));
    }
    Err(bad("input does not contain a valid WMF or EMF signature"))
}

/// 预扫描 EMF+ Header 和 EndOfFile，避免将损坏的单流误判为普通 EMF。
fn mode(r: Reader<'_>) -> Result<(Mode, bool)> {
    use crate::records::{emf, plus};
    let mut comments_only = true;
    let mut drawing = false;
    let mut mode = Mode::None;
    let mut count = 0;
    let mut eof = false;
    records(r, 0, Format::Emf, |rec| {
        if rec.kind != emf::GDICOMMENT {
            comments_only &= matches!(rec.kind, emf::HEADER | emf::EOF);
            return Ok(());
        }
        comments(rec.data, |item| {
            drawing |= matches!(
                item.kind,
                plus::CLEAR..=plus::DRAW_STRING | plus::DRAW_DRIVER_STRING | plus::STROKE_FILL_PATH
            );
            count += 1;
            if count > MAX_RECORDS {
                return Err(limit("EMF+ exceeds record budget"));
            }
            if eof || (mode == Mode::None && item.kind != 0x4001) {
                return Err(bad("EMF+ record outside Header/EOF boundaries"));
            }
            if item.kind == 0x4001 {
                if mode != Mode::None || item.data.len() != 16 {
                    return Err(bad("invalid or duplicate EMF+ Header"));
                }
                if item.data.u32(0)? >> 12 != 0xdbc01 {
                    return Err(bad("invalid EMF+ graphics version signature"));
                }
                if !(1..=100000).contains(&item.data.u32(8)?)
                    || !(1..=100000).contains(&item.data.u32(12)?)
                {
                    return Err(bad("invalid EMF+ logical DPI"));
                }
                mode = if item.flags & 1 == 1 {
                    Mode::Dual
                } else {
                    Mode::Only
                };
            } else if item.kind == 0x4002 {
                if item.data.len() != 0 {
                    return Err(bad("EMF+ EndOfFile must be empty"));
                }
                eof = true;
            }
            Ok(())
        })
    })?;
    if mode != Mode::None && !eof {
        return Err(bad("EMF+ stream has no EndOfFile"));
    }
    // 正常 Dual 始终回放普通 EMF。仅有注释且含绘制指令的文件没有备用绘制流。
    Ok((
        mode,
        mode == Mode::Only || (mode == Mode::Dual && comments_only && drawing),
    ))
}

/// 按偶数舍入策略计算正像素，避免物理尺寸恰好半点时偏大。
pub(crate) fn pixels(value: f64) -> u64 {
    value.abs().round_ties_even().max(1.) as u64
}

impl Reader<'_> {
    /// 解码四个有符号长整型的 EMF 逻辑边界。
    pub fn rect32(self, at: usize) -> Result<Rect> {
        Ok(Rect::new(
            self.i32(at)?.into(),
            self.i32(at + 4)?.into(),
            self.i32(at + 8)?.into(),
            self.i32(at + 12)?.into(),
        ))
    }
    /// 读取二维有符号长整型坐标。
    pub fn point32(self, at: usize) -> Result<Point> {
        Ok((self.i32(at)?.into(), self.i32(at + 4)?.into()))
    }
    /// 读取按横纵顺序编码的短坐标。
    pub fn point16(self, at: usize) -> Result<Point> {
        Ok((self.i16(at)?.into(), self.i16(at + 2)?.into()))
    }
}

/// EMF 的物理尺寸以百分之一毫米计，Only 流的参考设备像素由物理边界推回。
fn emf(
    r: Reader<'_>,
    dpi: f64,
    mut size: Option<(u64, u64)>,
    force_plus: bool,
) -> Result<(Header, bool)> {
    if r.len() < 88 {
        return Err(bad("EMF header is truncated or has the wrong record type"));
    }
    let n = r.size(4)?;
    if n < 88 || !n.is_multiple_of(4) || n > r.len() {
        return Err(bad(format!("invalid EMF header size: {n}")));
    }
    let end = r.size(48)?;
    let count = r.size(52)?;
    if end < n || end > r.len() {
        return Err(bad(format!("invalid EMF declared byte size: {end}")));
    }
    if count == 0 || count > MAX_RECORDS {
        return Err(limit(format!(
            "invalid or excessive EMF record count: {count}"
        )));
    }
    let mut bounds = r.rect32(8)?;
    let f = r.rect32(24)?;
    let (dx, dy) = r.point32(72)?;
    let (mx, my) = r.point32(80)?;
    let (sx, sy) = if dx > 0. && dy > 0. && mx > 0. && my > 0. {
        (dx / mx, dy / my)
    } else {
        (dpi / 25.4, dpi / 25.4)
    };
    if size.is_none() && f.usable() {
        size = Some((
            pixels(f.width() * dpi / 2540.),
            pixels(f.height() * dpi / 2540.),
        ));
    }
    if size.is_none() && bounds.usable() {
        size = Some((pixels(bounds.width()), pixels(bounds.height())));
    }
    let (plus, use_plus) = mode(r.sub(0, end)?)?;
    let use_plus = use_plus || (force_plus && plus != Mode::None);
    if use_plus && f.width() > 0. && f.height() > 0. {
        bounds = Rect::new(
            f.left * sx / 100.,
            f.top * sy / 100.,
            f.right * sx / 100.,
            f.bottom * sy / 100.,
        );
    }
    Ok((
        Header {
            source_format: Format::Emf,
            record_start: 0,
            record_end: end,
            bounds: Some(bounds),
            pixel_size: size,
            emfplus_mode: plus,
            device_pixels_per_mm: (sx, sy),
            wmf_object_count: 0,
        },
        use_plus,
    ))
}

/// 校验 placeable 校验和与标准 WMF 的字数，优先使用宿主尺寸。
fn wmf(r: Reader<'_>, off: usize, dpi: f64, mut size: Option<(u64, u64)>) -> Result<Header> {
    let mut bounds = None;
    if off > 0 {
        let mut checksum = 0u16;
        for i in (0..20).step_by(2) {
            checksum ^= r.u16(i)?;
        }
        if checksum != r.u16(20)? {
            return Err(bad("placeable WMF checksum does not match"));
        }
        let (x, y) = r.point16(6)?;
        let (x1, y1) = r.point16(10)?;
        let rect = Rect::new(x, y, x1, y1);
        let units = f64::from(r.u16(14)?);
        if units == 0. {
            return Err(bad("placeable WMF units-per-inch must be nonzero"));
        }
        if size.is_none() {
            size = Some((
                pixels(rect.width() * dpi / units),
                pixels(rect.height() * dpi / units),
            ));
        }
        bounds = Some(rect);
    }
    let n = r.size(off + 6)? * 2;
    if n < 18 || n > r.len() - off {
        return Err(bad(format!("invalid WMF declared byte size: {n}")));
    }
    Ok(Header {
        source_format: Format::Wmf,
        record_start: off + 18,
        record_end: off + n,
        bounds,
        pixel_size: size,
        emfplus_mode: Mode::None,
        device_pixels_per_mm: (dpi / 25.4, dpi / 25.4),
        wmf_object_count: r.u16(off + 10)? as usize,
    })
}

/// 限制长边、画布像素和按裁剪复杂度加权的渲染量，极窄画布保留一个像素。
pub fn bounded_canvas_size((width, height): (u64, u64), work: usize) -> Result<(u32, u32)> {
    if width == 0 || height == 0 {
        return Err(bad(format!(
            "metafile canvas must be positive: {width}x{height}"
        )));
    }
    let work = work.max(1) as u64;
    let budget = MAX_CANVAS_PIXELS.min(MAX_RENDER_WORK_PIXELS / work);
    if budget == 0 {
        return Err(limit(format!(
            "metafile exceeds max_render_work_pixels={MAX_RENDER_WORK_PIXELS}"
        )));
    }
    let (x, y) = (width as f64, height as f64);
    let mut scale = 1f64
        .min(MAX_CANVAS_DIMENSION as f64 / x)
        .min(MAX_CANVAS_DIMENSION as f64 / y);
    if x * y * scale * scale > MAX_CANVAS_PIXELS as f64 {
        scale = scale.min((MAX_CANVAS_PIXELS as f64 / (x * y)).sqrt());
    }
    let (mut w, mut h) = (pixels(x * scale), pixels(y * scale));
    if w * h > budget {
        let s = (budget as f64 / (w * h) as f64).sqrt();
        w = ((w as f64 * s) as u64).max(1);
        h = ((h as f64 * s) as u64).max(1);
        if w * h > budget {
            if w >= h {
                w = budget / h;
            } else {
                h = budget / w;
            }
        }
    }
    Ok((w as u32, h as u32))
}
