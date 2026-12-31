use super::*;

struct TextRun<'a> {
    text: String,
    font: &'a Font,
    unit: u32,
    color: Option<Color>,
    origin: Point,
    positions: Vec<Point>,
    alignment: u32,
    matrix: Matrix,
    clip: ClipStack,
}
impl Plus<'_> {
    /// 读取字体对象及度量单位，已知不支持的对象只跳过相关文字。
    fn font(&mut self, slot: u32) -> Result<Option<(Font, u32)>> {
        match self.objects.get(slot, &mut self.player.ctx)? {
            Object::Font(font, unit) => Ok(Some((font.clone(), *unit))),
            Object::Unsupported => Ok(None),
            _ => Err(wrong_type(slot)),
        }
    }
    /// 把字体字号转换为页面单位。
    fn em(&self, font: &Font, unit: u32) -> Result<f64> {
        Ok(font.height.abs() * self.units(unit)?.1 / self.units(self.state.unit)?.1)
    }
    /// 创建一行设备文字并携带旋转、逐字定位和字体替代所需的属性。
    fn text_command(&mut self, run: TextRun<'_>) -> Result<()> {
        let Some(color) = run.color.filter(|_| !run.text.is_empty()) else {
            return Ok(());
        };
        let m = run.matrix;
        let (sx, sy) = m.scales();
        let height = finite(self.em(run.font, run.unit)? * sy)?;
        if height <= 0. {
            return Ok(());
        }
        if (sx - sy).abs() > 1e-5 || (m.a * m.c + m.b * m.d).abs() > 1e-5 {
            self.player.ctx.warn(
                "emfplus_text_approximation",
                "nonuniform text transform uses rotated glyphs",
            );
        }
        let drawing = DrawTextCommand {
            text: run.text,
            origin: Self::point(m, run.origin)?,
            positions: run
                .positions
                .into_iter()
                .map(|p| Self::point(m, p))
                .collect::<Result<_>>()?,
            font: run.font.clone(),
            font_height: height,
            rotation: m.b.atan2(m.a).to_degrees(),
            alignment: TextAlignment::gdi(24 | run.alignment),
            color,
            background_color: color,
            opaque: false,
            bounds: None,
            advance_end: None,
        };
        self.player.ctx.emit(Drawing::Text(drawing), run.clip)
    }
    /// 按布局矩形计算显式换行、垂直对齐和基线，不对长行自行引入断行。
    pub(super) fn string(&mut self, f: u16, c: &mut Cursor<'_>) -> Result<()> {
        let font = self.font((f & 255).into())?;
        let color = self.brush(c.u32()?, f)?;
        let (id, n) = (c.u32()?, c.count()?);
        let (rect, text) = (c.rect(false)?, c.text(n)?);
        c.finish()?;
        let format = if id == u32::MAX {
            Format::default()
        } else {
            match self.objects.get(id, &mut self.player.ctx)? {
                Object::Format(v) => v.clone(),
                Object::Unsupported => return Ok(()),
                _ => return Err(wrong_type(id)),
            }
        };
        let Some((font, unit)) = font else {
            return Ok(());
        };
        if format.flags & 3 != 0 || text.contains('\t') {
            self.player.ctx.warn(
                "emfplus_text_skipped",
                "vertical, right-to-left or tabbed text is not supported",
            );
            return Ok(());
        }
        self.player.ctx.points(text.chars().count())?;
        let em = self.em(&font, unit)?;
        let size = em.round_ties_even().max(1.);
        let face = self.player.ctx.fonts.get(&font);
        let (ascent, descent) = face.metrics(size);
        let height = (ascent + descent) * em / size;
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let offset = (rect.height() - height * text.split('\n').count() as f64).max(0.)
            * (f64::from(format.vertical) / 2.);
        let mut baseline = rect.top + offset + ascent * em / size;
        let alignment = match format.align {
            1 => 6,
            2 => 2,
            _ => 0,
        };
        let x = rect.left + rect.width() * (f64::from(format.align) / 2.);
        let mut clip = self.state.clip.clone();
        let matrix = self.matrix()?;
        if format.flags & 0x4000 == 0 && rect.width() > 0. && rect.height() > 0. {
            if clip.len() >= MAX_CLIP_OPERATIONS {
                return Err(limit("EMF+ text clip exceeds budget"));
            }
            clip = append_clip(
                &clip,
                ClipOperation {
                    path: Arc::new(rect.path().mapped(matrix)),
                    mode: "and",
                    fill_rule: "evenodd",
                },
            )?;
        }
        for line in text.split('\n') {
            let mut value = line.to_owned();
            self.player.ctx.clean_text(&mut value, &mut vec![]);
            if format.flags & 0x1000 == 0
                && rect.width() > 0.
                && face.length(&value, size) > rect.width()
            {
                self.player.ctx.warn(
                    "emfplus_text_approximation",
                    "automatic line wrapping uses explicit line breaks only",
                );
            }
            self.text_command(TextRun {
                text: value,
                font: &font,
                unit,
                color,
                origin: (x, baseline),
                positions: vec![],
                alignment,
                matrix,
                clip: clip.clone(),
            })?;
            baseline += height;
        }
        Ok(())
    }

    /// DriverString 同时支持显式坐标与按字体前进，不能安全定位的字形索引单独报告。
    pub(super) fn driver(&mut self, f: u16, c: &mut Cursor<'_>) -> Result<()> {
        let font = self.font((f & 255).into())?;
        let color = self.brush(c.u32()?, f)?;
        let (options, has_matrix, n) = (c.u32()?, c.u32()?, c.count()?);
        if has_matrix > 1 {
            return Err(bad("invalid EMF+ driver string matrix flag"));
        }
        let raw = c.take(n * 2)?;
        let implied = options & 4 != 0;
        let mut points = c.points(if implied && n > 0 { 1 } else { n }, 0)?;
        let extra = if has_matrix == 1 {
            c.matrix()?
        } else {
            Matrix::IDENTITY
        };
        c.finish()?;
        if options & 1 == 0 || options & 2 != 0 {
            self.player.ctx.warn(
                "emfplus_text_skipped",
                "glyph-index or vertical driver strings are not supported",
            );
            return Ok(());
        }
        let Some((font, unit)) = font else {
            return Ok(());
        };
        let mut text = char::decode_utf16(
            raw.as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes),
        )
        .collect::<std::result::Result<String, _>>()
        .map_err(|_| bad("invalid EMF+ driver string UTF-16"))?;
        if text.chars().count() != n {
            self.player.ctx.warn(
                "emfplus_text_skipped",
                "surrogate-pair driver positioning is not supported",
            );
            return Ok(());
        }
        self.player.ctx.points(n)?;
        if implied {
            self.player.ctx.clean_text(&mut text, &mut vec![]);
            let Some((mut x, y)) = points.pop() else {
                return Ok(());
            };
            let size = self.em(&font, unit)?.round_ties_even().max(1.);
            let face = self.player.ctx.fonts.get(&font);
            for ch in text.chars() {
                points.push((x, y));
                x += face.length(ch.encode_utf8(&mut [0; 4]), size);
            }
            self.player.ctx.warn(
                "emfplus_text_approximation",
                "driver advance uses installed font metrics",
            );
        } else {
            self.player.ctx.clean_text(&mut text, &mut points);
        }
        if let Some(&origin) = points.first() {
            self.text_command(TextRun {
                text,
                font: &font,
                unit,
                color,
                origin,
                positions: points,
                alignment: 0,
                matrix: extra.then(self.matrix()?),
                clip: self.state.clip.clone(),
            })?;
        }
        Ok(())
    }
}
