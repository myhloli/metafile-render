use super::*;
impl Plus<'_> {
    /// 按当前页面单位、画笔单位和世界矩阵换算线宽及虚线长度。
    fn emit_path(
        &mut self,
        path: &Path,
        fill: Option<&Paint>,
        pen: Option<&PlusPen>,
    ) -> Result<()> {
        if path.segments.is_empty() {
            return Ok(());
        }
        let m = self.matrix()?;
        let transformed = path.mapped(m);
        for (x, y) in transformed.segments.iter().flat_map(|s| s.points()) {
            finite(*x)?;
            finite(*y)?;
        }
        let stroke = pen.is_some_and(|p| !p.pen.null);
        if fill.is_none() && !stroke {
            return Ok(());
        }
        self.player.ctx.points(path.point_count())?;
        let color = match fill {
            Some(Paint::Solid(c)) => Some(*c),
            Some(Paint::Gradient(g)) => {
                if let Some(rect) = path.bounds() {
                    return self.emit_gradient(g, rect, m, transformed);
                }
                return Ok(());
            }
            None => None,
        };
        let mut resolved = Pen {
            null: true,
            ..Default::default()
        };
        if let Some(p) = pen {
            let (x, y) = m.scales();
            let mut scale = (x + y) / 2.;
            if p.unit != 0 {
                let (u, v) = self.units(p.unit)?;
                let (a, b) = self.units(self.state.unit)?;
                scale *= (u + v) / (a + b);
            }
            let width = finite(p.pen.width * scale)?.max(1.);
            resolved = Pen {
                width,
                dashes: p.pen.dashes.iter().map(|v| v * width).collect(),
                ..p.pen.clone()
            };
        }
        let brush = if let Some(c) = color {
            Brush {
                color: c,
                ..Default::default()
            }
        } else {
            Brush::null()
        };
        self.player.ctx.emit(
            Drawing::Path(DrawPathCommand {
                path: Arc::new(transformed),
                pen: resolved,
                brush,
                stroke,
                fill: color.is_some(),
                fill_rule: "evenodd",
                rop2: 13,
                miter_limit: pen.map_or(10., |p| p.miter),
            }),
            self.state.clip.clone(),
        )
    }

    /// 回放 EMF+ 形状。源库明确未实现的记录只跳过自身并保留原始诊断。
    pub(super) fn shape(&mut self, k: u16, f: u16, c: &mut Cursor<'_>) -> Result<()> {
        if k == CLEAR {
            self.player.ctx.emit(
                Drawing::Clear {
                    color: Color::argb(c.u32()?),
                    bounds: self.bounds,
                },
                self.state.clip.clone(),
            )?;
            return c.finish();
        }
        if matches!(
            k,
            FILL_REGION | FILL_CLOSED_CURVE | DRAW_CLOSED_CURVE | DRAW_CURVE | STROKE_FILL_PATH
        ) {
            self.player.ctx.warn(
                "emfplus_drawing_skipped",
                format!("drawing record {k:#x} is not implemented"),
            );
            return Ok(());
        }
        let fill = matches!(
            k,
            FILL_RECTS | FILL_POLYGON | FILL_ELLIPSE | FILL_PIE | FILL_PATH
        );
        let brush = if fill { self.paint(c.u32()?, f)? } else { None };
        let slot = u32::from(f & 255);
        let pen = if fill {
            None
        } else {
            self.pen(if k == DRAW_PATH { c.u32()? } else { slot })?
        };
        let short = f & 0x4000 != 0;
        match k {
            FILL_PATH | DRAW_PATH => {
                if let Some(p) = self.path(slot)? {
                    self.emit_path(&p, brush.as_ref(), pen.as_ref())?;
                }
            }
            FILL_RECTS | DRAW_RECTS => {
                let n = c.count()?;
                self.player.ctx.points(n * 4)?;
                for _ in 0..n {
                    self.emit_path(&c.rect(short)?.path(), brush.as_ref(), pen.as_ref())?;
                }
            }
            FILL_ELLIPSE | DRAW_ELLIPSE => {
                self.emit_path(&c.rect(short)?.ellipse(), brush.as_ref(), pen.as_ref())?
            }
            FILL_PIE | DRAW_PIE | DRAW_ARC => {
                let (start, sweep, r) = (c.float()?, c.float()?, c.rect(short)?);
                let path = if sweep.abs() >= 360. {
                    r.ellipse()
                } else if sweep == 0. {
                    Path::default()
                } else {
                    let (x, y) = ((r.left + r.right) / 2., (r.top + r.bottom) / 2.);
                    let at = |v: f64| {
                        (
                            x + r.width() / 2. * v.to_radians().cos(),
                            y + r.height() / 2. * v.to_radians().sin(),
                        )
                    };
                    r.arc(
                        at(start),
                        at(start + sweep),
                        if sweep > 0. { 2 } else { 1 },
                        if k == DRAW_ARC {
                            ArcMode::Open
                        } else {
                            ArcMode::Pie
                        },
                    )
                };
                self.emit_path(&path, brush.as_ref(), pen.as_ref())?;
            }
            _ => {
                let n = c.count()?;
                let min = if k == DRAW_BEZIERS {
                    4
                } else if k == FILL_POLYGON {
                    3
                } else {
                    2
                };
                if n < min {
                    return Err(bad("EMF+ shape has too few points"));
                }
                let points = c.points(n, f.into())?;
                let mut path = Path::default();
                path.move_to(points[0]);
                if k == DRAW_BEZIERS {
                    if !(n - 1).is_multiple_of(3) {
                        return Err(bad("invalid EMF+ Bezier point count"));
                    }
                    for [a, b, d] in points[1..].as_chunks::<3>().0 {
                        path.cubic_to(*a, *b, *d);
                    }
                } else {
                    for &p in &points[1..] {
                        path.line_to(p);
                    }
                    if k == FILL_POLYGON || f & 0x2000 != 0 {
                        path.close();
                    }
                }
                self.emit_path(&path, brush.as_ref(), pen.as_ref())?;
            }
        }
        c.finish()
    }

    /// 读取图片的三个有向角点，恢复第四个角和对应的受限源矩形。
    pub(super) fn image(&mut self, k: u16, f: u16, c: &mut Cursor<'_>) -> Result<()> {
        let slot = u32::from(f & 255);
        let image = match self.objects.get(slot, &mut self.player.ctx)? {
            Object::Image(data, map) => Some((data.clone(), *map)),
            Object::Unsupported => None,
            _ => return Err(wrong_type(slot)),
        };
        let (attrs, unit, src) = (c.u32()?, c.u32()?, c.rect(false)?);
        if unit != 2 {
            return Err(bad("EMF+ image source unit must be Pixel"));
        }
        if attrs != u32::MAX {
            if !matches!(
                self.objects.get(attrs, &mut self.player.ctx)?,
                Object::Attributes | Object::Unsupported
            ) {
                return Err(wrong_type(attrs));
            }
            self.player.ctx.warn(
                "emfplus_image_approximation",
                "image attributes use standard bitmap sampling",
            );
        }
        let [a, b, d] = if k == DRAW_IMAGE {
            let [a, b, _, d] = c.rect(f & 0x4000 != 0)?.corners();
            [a, b, d]
        } else {
            if c.count()? != 3 {
                return Err(bad("EMF+ DrawImagePoints requires three points"));
            }
            let p = c.points(3, f.into())?;
            [p[0], p[1], p[2]]
        };
        c.finish()?;
        if f & 0x2000 != 0 {
            self.player
                .ctx
                .warn("emfplus_effect_ignored", "image effect ignored");
        }
        let Some((png, map)) = image else {
            return Ok(());
        };
        let (l, t) = Self::point(map, (src.left, src.top))?;
        let (r, bottom) = Self::point(map, (src.right, src.bottom))?;
        let src = Rect::new(l, t, r, bottom);
        let m = self.matrix()?;
        let (a, b, d) = (Self::point(m, a)?, Self::point(m, b)?, Self::point(m, d)?);
        let third = (finite(b.0 + d.0 - a.0)?, finite(b.1 + d.1 - a.1)?);
        self.player.ctx.emit(
            Drawing::Image(DrawImageCommand {
                image: ImagePayload::Encoded { png },
                destination: [a, b, third, d],
                source: Some(src),
                rop: 0,
                stretch_mode: 3,
                constant_alpha: 255,
            }),
            self.state.clip.clone(),
        )
    }
}
