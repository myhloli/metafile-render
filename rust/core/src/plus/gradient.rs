//! EMF+ 的同心椭圆路径渐变。其他形状继续使用带诊断的代表色，不依据外接框猜测形状。
use super::*;

#[derive(Debug, Clone)]
pub(super) struct Gradient {
    center: Point,
    radius: Point,
    pub color: Color,
    edge: Color,
    blend: Vec<(f64, f64)>,
}

/// 比对起点、方向和四段三次曲线的全部控制点，允许单精度坐标的舍入误差。
fn ellipse_radius(path: &Path, center: Point) -> Option<Point> {
    use Segment::{Close, Cubic, Move};
    if !matches!(
        path.segments.as_slice(),
        [Move(_), Cubic(_), Cubic(_), Cubic(_), Cubic(_), Close]
    ) {
        return None;
    }
    let r = path.bounds()?;
    let (rx, ry) = (r.width() / 2., r.height() / 2.);
    if rx <= 0.
        || ry <= 0.
        || ((r.left + rx - center.0) / rx).abs() > 0.0005
        || ((r.top + ry - center.1) / ry).abs() > 0.0005
    {
        return None;
    }
    let expected = r
        .ellipse()
        .segments
        .iter()
        .flat_map(Segment::points)
        .copied()
        .collect::<Vec<_>>();
    for start in [0, 3, 6, 9] {
        for step in [1, 11] {
            if path
                .segments
                .iter()
                .flat_map(Segment::points)
                .enumerate()
                .all(|(i, &(x, y))| {
                    let (u, v) = expected[(start + i * step) % 12];
                    ((x - u) / rx).abs() <= 0.0005 && ((y - v) / ry).abs() <= 0.0005
                })
            {
                return Some((rx, ry));
            }
        }
    }
    None
}

impl Gradient {
    /// 探测仅有单一边缘色、可平铺、可选混合因子的路径画刷。失败时交还原解析器处理。
    pub fn read(mut c: Cursor<'_>) -> Result<Self> {
        c.version()?;
        if c.u32()? != 3 {
            return Err(bad("not a path gradient"));
        }
        let (flags, wrap) = (c.u32()?, c.u32()?);
        if flags & 1 == 0 || flags & !0x89 != 0 || wrap > 3 {
            return Err(bad("unsupported path gradient options"));
        }
        let color = Color::argb(c.u32()?);
        let center = c.point(false)?;
        if c.u32()? != 1 {
            return Err(bad("multiple gradient edges"));
        }
        let edge = Color::argb(c.u32()?);
        let size = c.u32()? as usize;
        let mut boundary = Cursor::new(Reader::new(c.take(size)?));
        boundary.version()?;
        if boundary.r.u32(4)? != 13 {
            return Err(bad("not a four-quadrant path"));
        }
        let path = objects::path(&mut boundary)?;
        let radius = ellipse_radius(&path, center).ok_or_else(|| bad("non-elliptical gradient"))?;
        let mut blend = vec![];
        if flags & 8 != 0 {
            let n = c.count()?;
            if !(2..=4096).contains(&n) {
                return Err(bad("unsupported gradient stop count"));
            }
            for _ in 0..n {
                let x = c.float()?;
                if !(0.0..=1.0).contains(&x) || blend.last().is_some_and(|&(last, _)| last >= x) {
                    return Err(bad("invalid gradient position"));
                }
                blend.push((x, 0.));
            }
            if blend[0].0 != 0. || blend[n - 1].0 != 1. {
                return Err(bad("incomplete gradient range"));
            }
            for (_, y) in &mut blend {
                *y = c.float()?;
                if !(0.0..=1.0).contains(y) {
                    return Err(bad("invalid gradient factor"));
                }
            }
        }
        c.finish()?;
        Ok(Self {
            center,
            radius,
            color,
            edge,
            blend,
        })
    }

    /// 从边缘到中心按相邻两项插值，平铺翻转对同心、双色椭圆完全对称。
    fn sample(&self, x: f64, y: f64) -> image::Rgba<u8> {
        let dx = ((x - self.center.0) / self.radius.0 + 1.).rem_euclid(2.) - 1.;
        let dy = ((y - self.center.1) / self.radius.1 + 1.).rem_euclid(2.) - 1.;
        let t = 1. - dx.hypot(dy);
        if t < 0. {
            return image::Rgba([0; 4]);
        }
        let weight = if self.blend.is_empty() {
            t
        } else {
            let idx = self.blend.partition_point(|p| p.0 < t).max(1);
            let (a, lo) = self.blend[idx - 1];
            let (b, hi) = self.blend[idx];
            lo + (hi - lo) * (t - a) / (b - a)
        };
        let (lo, hi) = (self.edge.rgba(), self.color.rgba());
        image::Rgba(std::array::from_fn(|i| {
            (lo[i] as f64 * (1. - weight) + hi[i] as f64 * weight).round() as u8
        }))
    }
}

impl Plus<'_> {
    /// 在逻辑坐标内生成纹理，再交给原有图片、仿射和裁剪管线；分配前扣除累计像素预算。
    pub(super) fn emit_gradient(
        &mut self,
        g: &Gradient,
        rect: Rect,
        m: Matrix,
        outline: Path,
    ) -> Result<()> {
        if !rect.usable() {
            return Ok(());
        }
        let (sx, sy) = m.scales();
        let (w, h) = bounded_canvas_size(
            (
                headers::pixels(rect.width() * sx),
                headers::pixels(rect.height() * sy),
            ),
            1,
        )?;
        let clip = append_clip(
            &self.state.clip,
            ClipOperation {
                path: Arc::new(outline),
                mode: "and",
                fill_rule: "evenodd",
            },
        )?;
        let destination = rect.corners().map(|p| m.apply(p));
        for (x, y) in destination {
            finite(x)?;
            finite(y)?;
        }
        self.player.ctx.decoded((w * h) as usize * 4)?;
        let image = image::RgbaImage::from_fn(w, h, |x, y| {
            g.sample(
                rect.left + (x as f64 + 0.5) * rect.width() / w as f64,
                rect.top + (y as f64 + 0.5) * rect.height() / h as f64,
            )
        });
        let png = encode::png(&image, None)?;
        self.player.ctx.decoded(png.len())?;
        self.player.ctx.emit(
            Drawing::Image(DrawImageCommand {
                image: ImagePayload::Encoded { png: png.into() },
                destination,
                source: None,
                rop: 0,
                stretch_mode: 3,
                constant_alpha: 255,
            }),
            clip,
        )
    }
}
