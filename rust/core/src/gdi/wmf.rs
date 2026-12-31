use super::*;
use records::wmf::*;

impl Reader<'_> {
    /// WMF 指令参数按栈顺序编码，纵坐标位于横坐标之前。
    pub(super) fn yx(self, at: usize) -> Result<Point> {
        Ok((self.i16(at + 2)?.into(), self.i16(at)?.into()))
    }
    /// 从低地址处的右下角和随后存储的左上角恢复逻辑边界。
    fn wmf_rect(self, at: usize) -> Result<Rect> {
        let (l, t) = self.yx(at + 4)?;
        let (r, b) = self.yx(at)?;
        Ok(Rect::new(l, t, r, b))
    }
}
/// 显式视口的尺寸可以为一，不能用数值判断宿主是否已设置过目标范围。
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Viewport {
    Unset,
    FromWindow,
    Explicit,
}

impl State {
    /// 可缩放的 WMF 由回放宿主提供视口。先在外框的设备坐标中绘图，最终输出只缩放一次。
    pub(super) fn for_wmf(bounds: Option<Rect>) -> Self {
        let mut state = Self {
            map_mode: 8,
            ..Self::default()
        };
        if let Some(rect) = bounds.filter(Rect::usable).map(Rect::normalized) {
            state.window_origin = (rect.left, rect.top);
            state.viewport_origin = state.window_origin;
            state.window_extent = (rect.width(), rect.height());
            state.viewport_extent = state.window_extent;
        } else {
            state.wmf_viewport = Viewport::Unset;
        }
        state
    }
}
impl Player {
    /// 标准 WMF 可只给窗口而省略外框和视口。取首个有效窗口的绝对尺寸，保留窗口方向和边距。
    fn wmf_window_extent(&mut self, extent: Point) {
        let s = &mut self.state;
        s.window_extent = extent;
        if s.wmf_viewport == Viewport::Unset
            && matches!(s.map_mode, 7 | 8)
            && extent.0 != 0.
            && extent.1 != 0.
        {
            s.viewport_extent = (extent.0.abs(), extent.1.abs());
            s.wmf_viewport = Viewport::FromWindow;
        }
    }

    /// 即使无法绘制也必须保留对象槽，否则下一支笔或字体会占用错误的句柄。
    fn wmf_pattern(&mut self, r: Reader<'_>) -> Result<()> {
        let mono = r.u16(0)? == 3;
        let usage = r.u16(2)?;
        let data = r.tail(4)?.data;
        let brush = if (mono || usage == 0) && BrushTile::from_dib(data).is_some() {
            Brush {
                kind: if mono { "wmf_mono" } else { "pattern" },
                pattern: Some(Arc::from(data)),
                ..Brush::default()
            }
        } else {
            self.ctx.warn(
                "unsupported_wmf_pattern",
                "unsupported WMF pattern brush will not fill",
            );
            Brush::null()
        };
        self.wmf_create(Object::Brush(brush))
    }

    /// PATBLT 和无位图的 DIBBITBLT 共用目标矩形。PATCOPY 只用当前画刷，不应用描边和 ROP2。
    fn wmf_patcopy(&mut self, r: Reader<'_>, at: usize) -> Result<()> {
        let (w, h) = r.yx(at)?;
        let (x, y) = r.yx(at + 4)?;
        if w == 0. || h == 0. || self.state.brush.kind == "null" {
            return Ok(());
        }
        let path = Rect::new(x, y, x + w, y + h).path().mapped(self.matrix()?);
        self.emit_path_with_rop(path, false, true, 13)
    }

    /// 回放以字为单位的 WMF 指令。载荷已移除六字节的 WMF 记录头。
    pub(crate) fn wmf(&mut self, k: u32, r: Reader<'_>) -> Result<()> {
        let first = self.ctx.commands.is_empty();
        match k {
            EOF => {}
            SETBKCOLOR => self.state.background_color = Color::colorref(r.u32(0)?),
            SETBKMODE => self.state.background_mode = r.u16(0)?.into(),
            SETMAPMODE => self.state.map_mode = r.i16(0)?.into(),
            SETROP2 => self.rop2(r.u16(0)?.into(), true),
            SETPOLYFILLMODE => self.state.fill_mode = r.u16(0)?.into(),
            SETSTRETCHBLTMODE => self.state.stretch_mode = r.u16(0)?.into(),
            SETTEXTCOLOR => self.state.text_color = Color::colorref(r.u32(0)?),
            SETWINDOWORG => self.state.window_origin = r.yx(0)?,
            SETWINDOWEXT => self.wmf_window_extent(r.yx(0)?),
            SETVIEWPORTORG => self.state.viewport_origin = r.yx(0)?,
            SETVIEWPORTEXT => {
                self.state.viewport_extent = r.yx(0)?;
                self.state.wmf_viewport = Viewport::Explicit;
            }
            OFFSETWINDOWORG | OFFSETVIEWPORTORG => {
                let origin = if k == OFFSETWINDOWORG {
                    &mut self.state.window_origin
                } else {
                    &mut self.state.viewport_origin
                };
                let (x, y) = r.yx(0)?;
                origin.0 += x;
                origin.1 += y;
            }
            SCALEWINDOWEXT | SCALEVIEWPORTEXT => {
                self.scale(k == SCALEWINDOWEXT, r.point16(4)?, r.point16(0)?, true)
            }
            SAVEDC => self.save()?,
            RESTOREDC => self.restore(r.i16(0)?.into()),
            SETTEXTALIGN => self.state.text_align = r.u16(0)?.into(),
            SELECTOBJECT => self.select(r.u16(0)?.into(), true),
            DELETEOBJECT => self.wmf_delete(r.u16(0)? as usize),
            CREATEPENINDIRECT => self.wmf_create(Object::Pen(Pen::gdi(
                r.u16(0)?.into(),
                r.i16(2)?.into(),
                r.u32(6)?,
                false,
            )))?,
            CREATEPALETTE => {
                // 只保留调色板的句柄，不把索引色误认为已完整支持。
                self.wmf_create(Object::Palette)?;
                self.ctx.warn(
                    "unsupported_wmf_palette",
                    "WMF palette colors are not resolved",
                );
            }
            DIBCREATEPATTERNBRUSH => self.wmf_pattern(r)?,
            CREATEBRUSHINDIRECT => self.wmf_create(Object::Brush(Brush::gdi(
                r.u16(0)?.into(),
                r.u32(2)?,
                r.u16(6)?.into(),
                None,
            )))?,
            CREATEFONTINDIRECT => self.wmf_create(Object::Font(objects::font(r, false)?))?,
            MOVETO => self.move_to(r.yx(0)?)?,
            LINETO => self.connected(vec![r.yx(0)?], false)?,
            POLYGON | POLYLINE => {
                let n = r.u16(0)? as usize;
                self.ctx.points(n)?;
                self.polygons(r.points(2, n, true, "WMF")?, &[n], k == POLYGON)?;
            }
            POLYPOLYGON => {
                let n = r.u16(0)? as usize;
                if n > r.tail(2)?.len() / 2 {
                    return Err(bad("WMF PolyPolygon count array exceeds record boundary"));
                }
                let counts = (0..n)
                    .map(|i| r.u16(2 + 2 * i).map(usize::from))
                    .collect::<Result<Vec<_>>>()?;
                let total = counts.iter().sum();
                self.ctx.points(total)?;
                self.polygons(r.points(2 + n * 2, total, true, "WMF")?, &counts, true)?;
            }
            ROUNDRECT => {
                let (x, y) = r.yx(0)?;
                self.logical_path(r.wmf_rect(4)?.round_path(x / 2., y / 2.), true, true)?;
            }
            ELLIPSE | RECTANGLE => {
                let rect = r.wmf_rect(0)?;
                self.logical_path(
                    if k == ELLIPSE {
                        rect.ellipse()
                    } else {
                        rect.path()
                    },
                    true,
                    true,
                )?;
            }
            ARC | PIE | CHORD => {
                let mode = match k {
                    PIE => ArcMode::Pie,
                    CHORD => ArcMode::Chord,
                    _ => ArcMode::Open,
                };
                self.logical_path(
                    r.wmf_rect(8)?.arc(r.yx(4)?, r.yx(0)?, 2, mode),
                    true,
                    mode != ArcMode::Open,
                )?;
            }
            SETPIXEL => self.pixel(r.yx(4)?, r.u32(0)?)?,
            EXCLUDECLIPRECT | INTERSECTCLIPRECT => {
                self.rect_clip(r.wmf_rect(0)?, k == EXCLUDECLIPRECT)?
            }
            TEXTOUT | EXTTEXTOUT => self.wmf_text(k == EXTTEXTOUT, r)?,
            STRETCHDIB => self.wmf_dib(r)?,
            // MS-WMF 2.3.1.2 的无位图格式有 9 个参数字。跳过源坐标和保留字，防止读到 DIB 头。
            PATBLT if r.len() == 12 && r.u32(0)? == 0x00f00021 => self.wmf_patcopy(r, 4)?,
            DIBBITBLT if r.len() == 18 && r.u32(0)? == 0x00f00021 => self.wmf_patcopy(r, 10)?,
            DIBBITBLT if r.len() == 18 && r.u32(0)? == 0x00aa0029 => {} // DST 原样保留目标
            DIBBITBLT | DIBSTRETCHBLT => self.ctx.warn(
                "unsupported_wmf_dib_record",
                format!("WMF DIB record will be skipped: {k:#x}"),
            ),
            0x0108 | 0x020a | 0x0231 | 0x0626 | 0x0234 | 0x0035 | 0x0436 | 0x0037 | 0x0139 => {
                self.ctx.notice(
                    "ignored_wmf_state_record",
                    format!("WMF state/control record was ignored: {k:#x}"),
                )
            }
            _ => self.ctx.warn(
                "unsupported_wmf_record",
                format!("unsupported WMF record was skipped: {k:#x}"),
            ),
        }
        // 首个实际绘图命令确定宿主外框。此时可区分显式覆盖、已恢复的视口和没有输出的空文件。
        if first
            && !self.ctx.commands.is_empty()
            && self.state.wmf_viewport == Viewport::FromWindow
            && matches!(self.state.map_mode, 7 | 8)
        {
            let (x, y) = self.state.viewport_origin;
            let (w, h) = self.state.viewport_extent;
            self.header.bounds = Some(Rect::new(x, y, x + w, y + h));
        }
        Ok(())
    }
}
