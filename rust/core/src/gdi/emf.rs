use super::*;
use crate::records::emf::*;

impl Player {
    /// 验证并回放 EMF 状态、对象、路径和绘制记录。
    pub(crate) fn emf(&mut self, k: u32, r: Reader<'_>) -> Result<()> {
        match k {
            HEADER | EOF | GDICOMMENT => {}
            POLYBEZIER..=POLYPOLYGON | POLYBEZIER16..=POLYPOLYGON16 => self.emf_poly(k, r)?,
            SETWINDOWEXTEX => self.state.window_extent = r.point32(8)?,
            SETWINDOWORGEX => self.state.window_origin = r.point32(8)?,
            SETVIEWPORTEXTEX => self.state.viewport_extent = r.point32(8)?,
            SETVIEWPORTORGEX => self.state.viewport_origin = r.point32(8)?,
            SETBRUSHORGEX => self.state.brush_origin = r.point32(8)?,
            SETMAPMODE => self.state.map_mode = r.i32(8)?,
            SETBKMODE => self.state.background_mode = r.u32(8)?,
            SETPOLYFILLMODE => self.state.fill_mode = r.u32(8)?,
            SETROP2 => self.rop2(r.u32(8)?, false),
            SETSTRETCHBLTMODE => self.state.stretch_mode = r.u32(8)?,
            SETTEXTALIGN => self.state.text_align = r.u32(8)?,
            SETTEXTCOLOR => self.state.text_color = Color::colorref(r.u32(8)?),
            SETBKCOLOR => self.state.background_color = Color::colorref(r.u32(8)?),
            SCALEVIEWPORTEXTEX | SCALEWINDOWEXTEX => {
                self.scale(k == SCALEWINDOWEXTEX, r.point32(8)?, r.point32(16)?, false)
            }
            SAVEDC => self.save()?,
            RESTOREDC => self.restore(r.i32(8)?),
            SETWORLDTRANSFORM | MODIFYWORLDTRANSFORM => {
                let m = r.xform(8)?;
                let mode = if k == SETWORLDTRANSFORM {
                    4
                } else {
                    r.u32(32)?
                };
                self.state.world = match mode {
                    1 => Matrix::IDENTITY,
                    2 => self.state.world.then(m),
                    3 => m.then(self.state.world),
                    4 => m,
                    _ => {
                        self.ctx.warn(
                            "unsupported_transform_mode",
                            format!("unsupported ModifyWorldTransform mode: {mode}"),
                        );
                        self.state.world
                    }
                }
            }
            SETARCDIRECTION => self.state.arc_direction = r.u32(8)?,
            SETMITERLIMIT => {
                let value = f64::from(r.f32(8)?);
                if value.is_finite() && value > 0. {
                    self.state.miter_limit = value;
                } else {
                    self.ctx.warn(
                        "invalid_miter_limit",
                        format!("invalid miter limit: {value:?}").to_ascii_lowercase(),
                    );
                }
            }
            OFFSETCLIPRGN => self.offset_clip(r.point32(8)?)?,
            SETMETARGN => self.state.clip = Arc::default(),
            EXCLUDECLIPRECT | INTERSECTCLIPRECT => {
                self.rect_clip(r.rect32(8)?, k == EXCLUDECLIPRECT)?
            }
            SELECTCLIPPATH => {
                let path = self.consume();
                if !path.segments.is_empty() {
                    self.clip(path, r.u32(8)?)?;
                }
            }
            EXTSELECTCLIPRGN => self.region(r)?,
            MOVETOEX => self.move_to(r.point32(8)?)?,
            LINETO => self.connected(vec![r.point32(8)?], false)?,
            SETPIXELV => self.pixel(r.point32(8)?, r.u32(16)?)?,
            ELLIPSE | RECTANGLE | ROUNDRECT => {
                let rect = r.rect32(8)?;
                let path = match k {
                    ELLIPSE => rect.ellipse(),
                    ROUNDRECT => rect.round_path(r.i32(24)? as f64 / 2., r.i32(28)? as f64 / 2.),
                    _ => rect.path(),
                };
                self.logical_path(path, true, true)?;
            }
            ARC | PIE | CHORD | ARCTO => {
                let mode = match k {
                    CHORD => ArcMode::Chord,
                    PIE => ArcMode::Pie,
                    _ => ArcMode::Open,
                };
                let path = r.rect32(8)?.arc(
                    r.point32(24)?,
                    r.point32(32)?,
                    self.state.arc_direction,
                    mode,
                );
                if k == ARCTO {
                    self.connected_arc(path)?;
                } else {
                    self.logical_path(path, true, mode != ArcMode::Open)?;
                }
            }
            ANGLEARC => {
                let (x, y) = r.point32(8)?;
                let radius = f64::from(r.u32(16)?);
                let (a, s) = (f64::from(r.f32(20)?), f64::from(r.f32(24)?));
                if !a.is_finite() || !s.is_finite() {
                    return Err(bad("EMF AngleArc contains non-finite angles"));
                }
                let point = |v: f64| {
                    (
                        x + radius * v.to_radians().cos(),
                        y - radius * v.to_radians().sin(),
                    )
                };
                let path = Rect::new(x - radius, y - radius, x + radius, y + radius).arc(
                    point(a),
                    point(a + s),
                    if s >= 0. { 1 } else { 2 },
                    ArcMode::Open,
                );
                self.connected_arc(path)?;
            }
            SELECTOBJECT => self.select(r.u32(8)?, false),
            DELETEOBJECT => {
                self.emf_objects.remove(&r.u32(8)?);
            }
            CREATEPEN
            | CREATEBRUSHINDIRECT
            | EXTCREATEFONTINDIRECTW
            | CREATEDIBPATTERNBRUSHPT
            | EXTCREATEPEN => self.emf_create(k, r)?,
            RESERVED_120 => self.state.brush.color = Color::colorref(r.u32(8)?),
            COLORMATCHTOTARGETW => self.state.pen.color = Color::colorref(r.u32(8)?),
            BEGINPATH | ENDPATH | CLOSEFIGURE | FILLPATH | STROKEANDFILLPATH | STROKEPATH
            | ABORTPATH => self.path_record(k)?,
            BITBLT | STRETCHBLT | SETDIBITSTODEVICE | STRETCHDIBITS | ALPHABLEND => {
                self.emf_bitmap(k, r)?
            }
            EXTTEXTOUTA | EXTTEXTOUTW => self.emf_text(k == EXTTEXTOUTW, r)?,
            16 | 23 | 48..=52 | 98..=101 | 104 | 107 | 109..=113 | 115 | 117 | 119 => {
                self.ctx.notice(
                    "ignored_state_record",
                    format!("EMF state/control record was ignored: {k}"),
                )
            }
            _ => self.ctx.warn(
                "unsupported_emf_record",
                format!("unsupported EMF record was skipped: {k}"),
            ),
        }
        Ok(())
    }

    /// 完成一次路径括号的状态迁移。子路径闭合仅修改当前活动路径。
    fn path_record(&mut self, k: u32) -> Result<()> {
        match k {
            BEGINPATH => {
                if self.active {
                    self.ctx.warn(
                        "begin_path_while_active",
                        "BeginPath replaced an already active path bracket",
                    );
                }
                self.path = Path::default();
                self.active = true;
                self.ready = false;
            }
            ENDPATH => {
                if !self.active {
                    self.ctx.warn(
                        "end_path_without_begin",
                        "EndPath ignored without a matching BeginPath",
                    );
                } else {
                    self.active = false;
                    self.ready = true;
                }
            }
            CLOSEFIGURE => {
                if self.active && self.path.open() {
                    self.path.close();
                } else {
                    self.ctx.warn(
                        "close_figure_without_path",
                        "CloseFigure ignored without an active path",
                    );
                }
            }
            ABORTPATH => {
                self.path = Path::default();
                self.active = false;
                self.ready = false;
            }
            _ => {
                let mut path = self.consume();
                if k == STROKEANDFILLPATH {
                    path = path.close_all();
                }
                self.emit_path(path, k != FILLPATH, k != STROKEPATH)?;
            }
        }
        Ok(())
    }

    /// 短坐标和长坐标的多点记录只在读取阶段区分，点数与累计长度均先检查。
    fn emf_poly(&mut self, k: u32, r: Reader<'_>) -> Result<()> {
        let short = k >= POLYBEZIER16;
        let kind = if short {
            k - POLYBEZIER16 + POLYBEZIER
        } else {
            k
        };
        let n = r.size(24)?;
        if matches!(kind, POLYPOLYGON | POLYPOLYLINE) {
            let total = r.size(28)?;
            if n > MAX_POINTS_PER_RECORD || n > r.tail(32)?.len() / 4 {
                return Err(bad(format!(
                    "EMF polygon count array exceeds record boundary: count={n}"
                )));
            }
            let counts = (0..n)
                .map(|i| r.size(32 + 4 * i))
                .collect::<Result<Vec<_>>>()?;
            if counts.iter().sum::<usize>() != total {
                return Err(bad(
                    "EMF poly-polygon counts do not equal total point count",
                ));
            }
            self.ctx.points(total)?;
            return self.polygons(
                r.points(32 + 4 * n, total, short, "EMF")?,
                &counts,
                kind == POLYPOLYGON,
            );
        }
        self.ctx.points(n)?;
        let mut points = r.points(28, n, short, "EMF")?;
        // 旧版在 PolylineTo 退化映射时先校验整批逻辑点，续接时再逐点映射。
        if kind == POLYLINETO
            && matches!(self.state.map_mode, 7 | 8)
            && (self.state.window_extent.0 == 0. || self.state.window_extent.1 == 0.)
        {
            for &point in &points {
                self.point(point)?;
            }
        }
        match kind {
            POLYLINETO | POLYBEZIERTO => self.connected(points, kind == POLYBEZIERTO),
            POLYBEZIER => {
                if points.is_empty() {
                    return Ok(());
                }
                let mut path = Path::default();
                path.move_to(self.point(points[0])?);
                if !(n - 1).is_multiple_of(3) {
                    self.ctx.warn(
                        "invalid_bezier_points",
                        "PolyBezier point count is not a multiple of three",
                    );
                }
                let end = 1 + (n - 1) / 3 * 3;
                self.points(&mut points[1..end])?;
                for [a, b, c] in points[1..].as_chunks::<3>().0 {
                    path.cubic_to(*a, *b, *c);
                }
                self.emit_path(path, true, false)
            }
            _ => self.polygons(points, &[n], kind == POLYGON),
        }
    }

    /// 解析矩形区域集合，检查 RGNDATAHEADER 及每个矩形所在的声明边界。
    fn region(&mut self, r: Reader<'_>) -> Result<()> {
        let size = r.size(8)?;
        let mode = r.u32(12)?;
        if size == 0 {
            if mode == 5 {
                self.state.clip = Arc::default();
            } else {
                self.ctx.warn(
                    "empty_clip_region",
                    format!("empty clip region used with combine mode {mode}"),
                );
            }
            return Ok(());
        }
        if size > r.tail(16)?.len() || size < 32 {
            return Err(bad(format!(
                "EMF region data exceeds record boundary: size={size}"
            )));
        }
        let region = r.sub(16, size)?;
        let header = region.size(0)?;
        let n = region.size(8)?;
        if header < 32 || region.u32(4)? != 1 {
            return Err(bad("EMF region header is invalid"));
        }
        if n > MAX_POINTS_PER_RECORD || region.size(12)? > region.tail(header)?.len() {
            return Err(bad(
                "EMF region rectangle data exceeds its declared boundary",
            ));
        }
        if n > region.tail(header)?.len() / 16 {
            return Err(bad("EMF region rectangle count exceeds record boundary"));
        }
        self.ctx.points(n * 4)?;
        let mut path = Path::default();
        for i in 0..n {
            path.extend(
                &region
                    .rect32(header + i * 16)?
                    .path()
                    .mapped(self.matrix()?),
            );
        }
        if !path.segments.is_empty() {
            self.clip(path, mode)?;
        }
        Ok(())
    }
}

impl Reader<'_> {
    /// 读取 XFORM 并拒绝无限和超出预算的变换。
    fn xform(self, at: usize) -> Result<Matrix> {
        let mut v = [0.; 6];
        for (i, value) in v.iter_mut().enumerate() {
            *value = f64::from(self.f32(at + 4 * i)?);
        }
        if !v.iter().all(|x| x.abs() <= 1e12) {
            return Err(bad(
                "EMF XForm contains non-finite or unreasonably large values",
            ));
        }
        let [a, b, c, d, e, f] = v;
        Ok(Matrix::new(a, b, c, d, e, f))
    }
}
