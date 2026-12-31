//! 字符级位置、字体布局及轮廓共享，光栅端额外处理旋转与修饰线。
use super::{Session, composite::over};
use crate::{fonts::Resolved, *};
use image::RgbaImage;
use skrifa::{
    FontRef, GlyphId, MetadataProvider,
    instance::{LocationRef, Size},
    outline::{DrawSettings, HintingInstance, OutlineGlyphCollection, OutlinePen, Target},
};
use tiny_skia_path::{PathBuilder, Transform};

/// 将带显式间距的整段文本按累计前进量对齐，保持原记录的字符边界。
pub(super) fn runs(t: &DrawTextCommand, m: Matrix) -> (Vec<(Point, &str)>, bool) {
    if t.positions.is_empty() {
        return (vec![(m.apply(t.origin), t.text.as_str())], false);
    }
    let base = m.apply(t.origin);
    let end = t.advance_end.map(|e| m.apply(e)).unwrap_or(base);
    let k = t.alignment.factor();
    let offset = ((end.0 - base.0) * k, (end.1 - base.1) * k);
    let runs = t
        .positions
        .iter()
        .zip(t.text.char_indices())
        .map(|(&p, (i, ch))| {
            let (x, y) = m.apply(p);
            ((x - offset.0, y - offset.1), &t.text[i..i + ch.len_utf8()])
        })
        .collect();
    (runs, t.advance_end.is_some())
}

struct Outline<'a> {
    path: &'a mut PathBuilder,
    x: f32,
    y: f32,
}
impl OutlinePen for Outline<'_> {
    /// 轮廓从字形坐标系映射到向下的像素坐标系。
    fn move_to(&mut self, x: f32, y: f32) {
        self.path.move_to(self.x + x, self.y - y);
    }
    /// 追加直线轮廓。
    fn line_to(&mut self, x: f32, y: f32) {
        self.path.line_to(self.x + x, self.y - y);
    }
    /// 转换 TrueType 二次控制点。
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.path
            .quad_to(self.x + a, self.y - b, self.x + x, self.y - y);
    }
    /// 转换 CFF 三次控制点。
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.path.cubic_to(
            self.x + a,
            self.y - b,
            self.x + c,
            self.y - d,
            self.x + x,
            self.y - y,
        );
    }
    /// 闭合当前轮廓，保留字形内部的孔洞。
    fn close(&mut self) {
        self.path.close();
    }
}

struct Scaler<'a> {
    outlines: OutlineGlyphCollection<'a>,
    hint: Option<HintingInstance>,
    ppem: Size,
}
impl<'a> Scaler<'a> {
    /// 在相同字号的一条文字记录内复用字节码与网格拟合状态。
    fn new(resolved: &'a Resolved, size: f64) -> Result<Self> {
        let face =
            FontRef::from_index(&resolved.bytes, 0).map_err(|_| bad("font cannot be decoded"))?;
        let outlines = face.outline_glyphs();
        let ppem = Size::new(size.clamp(1., 4096.) as f32);
        let hint =
            HintingInstance::new(&outlines, ppem, LocationRef::default(), Target::default()).ok();
        Ok(Self {
            outlines,
            hint,
            ppem,
        })
    }
    /// 缺少可用提示时仍使用相同字体的无提示轮廓。
    fn outline(&self, gid: u16, x: f32, y: f32) -> Option<tiny_skia_path::Path> {
        let g = self.outlines.get(GlyphId::new(gid as u32))?;
        let mut path = PathBuilder::new();
        let mut pen = Outline {
            path: &mut path,
            x,
            y,
        };
        if self
            .hint
            .as_ref()
            .is_none_or(|h| g.draw(DrawSettings::hinted(h, false), &mut pen).is_err())
        {
            let mut path = PathBuilder::new();
            g.draw(
                DrawSettings::unhinted(self.ppem, LocationRef::default()),
                &mut Outline {
                    path: &mut path,
                    x,
                    y,
                },
            )
            .ok()?;
            return path.finish();
        }
        path.finish()
    }
}

/// 以像素基线和逻辑前进量确定文字矩形及轮廓，供两种后端共用。
fn layout(
    t: &DrawTextCommand,
    resolved: &Resolved,
    position: Point,
    text: &str,
    size: f64,
    positioned: bool,
    scaler: &Scaler<'_>,
) -> Result<(Rect, Option<tiny_skia_path::Path>)> {
    let glyphs = resolved.shape(text, size);
    let width: f64 = glyphs.iter().map(|g| g.1).sum();
    let (asc, desc) = resolved.metrics(size);
    let x = if positioned {
        0.
    } else {
        -(width * t.alignment.factor()).round()
    };
    let y = match t.alignment.vertical {
        "baseline" => 0.,
        "bottom" => -desc,
        _ => asc,
    };
    let mut left = x;
    let mut right = x + width.round();
    let (mut top, mut bottom) = (y, y);
    let mut cursor: f64 = 0.;
    let mut path = PathBuilder::new();
    for (gid, advance) in glyphs {
        let gx = x + cursor.round();
        let gy = y;
        if let Some(shape) = scaler.outline(gid, gx as f32, gy as f32) {
            let b = shape.bounds();
            left = left.min(b.left().floor() as f64);
            right = right.max(b.right().ceil() as f64);
            top = top.min(b.top().floor() as f64);
            bottom = bottom.max(b.bottom().ceil() as f64);
            path.push_path(&shape);
        }
        cursor += advance;
    }
    let (px, py) = position;
    let bounds = Rect::new(left + px, top + py, right + px, bottom + py);
    let height = (bottom - top).max(1.);
    let thickness = (height / 14.).round_ties_even().max(1.);
    let mut decoration = |line: f64| {
        if let Some(r) = tiny_skia_path::Rect::from_xywh(
            left as f32,
            (line - (thickness - 1.) * 0.5).trunc() as f32,
            (right - left + 1.) as f32,
            thickness as f32,
        ) {
            path.push_rect(r);
        }
    };
    if t.font.underline {
        decoration(bottom + thickness);
    }
    if t.font.strikeout {
        decoration((top + bottom) * 0.5);
    }
    // 光栅字形以 26.6 位置网格落到整像素，垂直坐标先切换到字体轴向。
    let snap = |v: f64| (((v * 64.).round() + 32.) / 64.).floor() as f32;
    let mut tr = Transform::from_translate(snap(px), -snap(-py));
    if t.rotation.abs() >= 1e-6 {
        let padding = (height.max(right - left) * 0.1).ceil().max(4.);
        let bottom = if t.font.underline {
            bottom + 2. * thickness
        } else {
            bottom
        };
        let radius = left
            .abs()
            .max(right.abs())
            .hypot(top.abs().max(bottom.abs()))
            .ceil()
            + padding;
        let side = 2. * radius + 1.;
        if side > limits::MAX_CANVAS_DIMENSION as f64
            || side * side > limits::MAX_CANVAS_PIXELS as f64
        {
            return Err(limit("metafile render dimensions exceed canvas budget"));
        }
        tr = Transform::from_rotate(t.rotation as f32)
            .post_translate(px.round_ties_even() as f32, py.round_ties_even() as f32);
    }
    Ok((bounds, path.finish().and_then(|p| p.transform(tr))))
}

/// 推断无显式背景矩形时的文字覆盖范围。
pub(super) fn text_bounds(
    t: &DrawTextCommand,
    m: Matrix,
    font: &Resolved,
    size: f64,
) -> Result<Option<Rect>> {
    if let Some(b) = t.bounds {
        return Ok(Some(m.bounds(b).normalized()));
    }
    let (runs, positioned) = runs(t, m);
    let mut bounds: Option<Rect> = None;
    let scaler = Scaler::new(font, size)?;
    for (position, text) in runs {
        let rect = layout(t, font, position, text, size, positioned, &scaler)?.0;
        bounds = Some(bounds.map_or(rect, |b| b.union(rect)));
    }
    Ok(bounds)
}

/// 在实际字形矩形内生成局部抗锯齿覆盖率，避免每个字符分配整页画布。
fn paint_outline(
    canvas: &mut RgbaImage,
    path: &tiny_skia_path::Path,
    color: Color,
    clip: Option<&[u8]>,
) {
    let b = path.bounds();
    let (l, t) = (b.left().floor() as u32, b.top().floor() as u32);
    let (r, d) = (
        (b.right().ceil() as u32).min(canvas.width()),
        (b.bottom().ceil() as u32).min(canvas.height()),
    );
    if l >= r || t >= d {
        return;
    }
    use tiny_skia_path::PathSegment as S;
    use zeno::Command as Z;
    let point = |p: tiny_skia_path::Point| zeno::Point::new(p.x, p.y);
    let paths = path
        .segments()
        .map(|seg| match seg {
            S::MoveTo(p) => Z::MoveTo(point(p)),
            S::LineTo(p) => Z::LineTo(point(p)),
            S::QuadTo(a, b) => Z::QuadTo(point(a), point(b)),
            S::CubicTo(a, b, c) => Z::CurveTo(point(a), point(b), point(c)),
            S::Close => Z::Close,
        })
        .collect::<Vec<_>>();
    let (mask, _) = zeno::Mask::new(paths.as_slice())
        .size(r - l, d - t)
        .offset(zeno::Vector::new(-(l as f32), -(t as f32)))
        .render();
    for (i, &coverage) in mask.iter().enumerate() {
        if coverage == 0 {
            continue;
        }
        let (x, y) = (l + i as u32 % (r - l), t + i as u32 / (r - l));
        if clip.is_some_and(|v| v[(y * canvas.width() + x) as usize] == 0) {
            continue;
        }
        let mut c = color.rgba();
        c[3] = ((c[3] as u16 * coverage as u16 + 127) / 255) as u8;
        over(&mut canvas.get_pixel_mut(x, y).0, c);
    }
}

impl Session {
    /// 绘制背景后逐次输出字形，空字符串仍保留显式不透明背景。
    pub(super) fn text(
        &mut self,
        canvas: &mut RgbaImage,
        t: &DrawTextCommand,
        cmd: &Command,
        m: Matrix,
    ) -> Result<()> {
        let font = (!t.text.is_empty()).then(|| self.font(&t.font, cmd.location));
        let size = (t.font_height * m.d.abs().max(1e-9))
            .round_ties_even()
            .max(1.);
        let clip = self.clip(&cmd.clip, m, canvas.dimensions())?;
        if t.opaque {
            let background = match &font {
                Some(f) => text_bounds(t, m, f, size)?,
                None => t.bounds.map(|r| m.bounds(r).normalized()),
            };
            if let Some(rect) = background
                && rect.bottom >= 0.
                && rect.right >= 0.
            {
                for y in rect.top as u32..=(rect.bottom as u32).min(canvas.height() - 1) {
                    for x in rect.left as u32..=(rect.right as u32).min(canvas.width() - 1) {
                        if clip
                            .as_ref()
                            .is_none_or(|v| v[(y * canvas.width() + x) as usize] != 0)
                        {
                            over(&mut canvas.get_pixel_mut(x, y).0, t.background_color.rgba());
                        }
                    }
                }
            }
        }
        if let Some(f) = font {
            let scaler = Scaler::new(&f, size)?;
            let (runs, positioned) = runs(t, m);
            for (position, text) in runs {
                if let Some(path) = layout(t, &f, position, text, size, positioned, &scaler)?.1 {
                    paint_outline(canvas, &path, t.color, clip.as_deref());
                }
            }
        }
        Ok(())
    }
}
