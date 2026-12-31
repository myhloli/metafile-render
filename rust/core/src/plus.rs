//! EMF+ 独立绘制流回放器。GetDC 只在两个 EMF+ 记录间生效。
use crate::{
    gdi::{Player, State, append_clip},
    limits::*,
    reader::{PlusRecord, Reader, comments, records},
    records::plus::*,
    *,
};
use cursor::{Cursor, finite};
use objects::{Format, Object, PlusPen, Table, wrong_type};
use std::sync::Arc;
mod cursor;
mod drawing;
mod gradient;

#[derive(Clone, Debug)]
enum Paint {
    Solid(Color),
    Gradient(Arc<gradient::Gradient>),
}
mod objects;
mod text;

#[derive(Clone)]
struct PlusState {
    container: Matrix,
    world: Matrix,
    unit: u32,
    scale: f64,
    clip: ClipStack,
}
impl Default for PlusState {
    /// 建立等比例默认页面和独立世界变换。
    fn default() -> Self {
        Self {
            container: Matrix::IDENTITY,
            world: Matrix::IDENTITY,
            unit: 1,
            scale: 1.,
            clip: Arc::default(),
        }
    }
}
struct Plus<'a> {
    player: &'a mut Player,
    objects: Table,
    stack: Vec<(u32, &'static str, PlusState)>,
    state: PlusState,
    count: usize,
    header: bool,
    eof: bool,
    halted: bool,
    dpi: Point,
    bounds: Rect,
    dc: Option<(State, Vec<State>)>,
}

/// 扫描 EMF+ Only 流，并在显式 GetDC 窗口中调用相同的 GDI 引擎。
pub(crate) fn replay(player: &mut Player, input: Reader<'_>) -> Result<()> {
    let h = player.header;
    let (sx, sy) = h.device_pixels_per_mm;
    let mut plus = Plus {
        player,
        objects: Default::default(),
        stack: vec![],
        state: Default::default(),
        count: 0,
        header: false,
        eof: false,
        halted: false,
        dpi: (sx * 25.4, sy * 25.4),
        bounds: h.bounds.unwrap_or(Rect::new(0., 0., 1., 1.)),
        dc: None,
    };
    records(input, h.record_start, h.source_format, |record| {
        plus.player.ctx.location = record.location();
        if record.kind == crate::records::emf::GDICOMMENT {
            comments(record.data, |item| plus.record(item))?;
        } else if plus.dc.is_some() && !plus.halted && !matches!(record.kind, 1 | 14) {
            plus.player.emf(record.kind, record.data)?;
        }
        Ok(())
    })?;
    if !plus.header || !plus.eof || plus.objects.pending() {
        return Err(bad(
            "EMF+ stream is missing Header/EOF or has unfinished objects",
        ));
    }
    if plus.player.ctx.commands.is_empty() {
        return Err(Unsupported(
            "EMF+ Only contains no supported drawing operations".into(),
        ));
    }
    Ok(())
}

impl Plus<'_> {
    /// 遇到可能改变后续图形状态且不支持的记录，仅保留已经生成的可靠命令。
    fn halt(&mut self, message: impl Into<String>) {
        self.halted = true;
        self.player.ctx.warn("emfplus_state_unsupported", message);
    }
    /// 将点、英寸、文档单位和毫米映射为参考设备像素。
    fn units(&self, unit: u32) -> Result<Point> {
        let div = match unit {
            0..=2 => return Ok((1., 1.)),
            3 => 72.,
            4 => 1.,
            5 => 300.,
            6 => 25.4,
            _ => return Err(bad(format!("invalid EMF+ unit: {unit}"))),
        };
        Ok((self.dpi.0 / div, self.dpi.1 / div))
    }
    /// 合成局部、页面和容器变换并校验每个系数。
    fn matrix(&self) -> Result<Matrix> {
        let (x, y) = self.units(self.state.unit)?;
        let s = self.state.scale;
        let m = self
            .state
            .world
            .then(Matrix::new(x * s, 0., 0., y * s, 0., 0.))
            .then(self.state.container);
        for v in [m.a, m.b, m.c, m.d, m.e, m.f] {
            finite(v)?;
        }
        Ok(m)
    }
    /// 在容器映射后再次检查点坐标。
    fn point(m: Matrix, p: Point) -> Result<Point> {
        let (x, y) = m.apply(p);
        Ok((finite(x)?, finite(y)?))
    }
    /// 区分内嵌 ARGB 颜色和共享画刷引用。
    fn paint(&mut self, v: u32, flags: u16) -> Result<Option<Paint>> {
        if flags & 0x8000 != 0 {
            return Ok(Some(Paint::Solid(Color::argb(v))));
        }
        match self.objects.get(v, &mut self.player.ctx)? {
            Object::Brush(color) => Ok(color.clone()),
            Object::Unsupported => Ok(None),
            _ => Err(wrong_type(v)),
        }
    }
    /// 文字继续使用单色画刷接口，路径渐变只在几何填充时展开。
    fn brush(&mut self, v: u32, flags: u16) -> Result<Option<Color>> {
        Ok(match self.paint(v, flags)? {
            Some(Paint::Solid(color)) => Some(color),
            Some(Paint::Gradient(g)) => {
                self.player.ctx.warn(
                    "emfplus_brush_approximation",
                    "text uses the center color of a path gradient",
                );
                Some(g.color)
            }
            None => None,
        })
    }

    /// 读取画笔快照，允许被明确跳过的声明只影响局部图形。
    fn pen(&mut self, id: u32) -> Result<Option<PlusPen>> {
        match self.objects.get(id, &mut self.player.ctx)? {
            Object::Pen(p) => Ok(Some(p.clone())),
            Object::Unsupported => Ok(None),
            _ => Err(wrong_type(id)),
        }
    }
    /// 获取共享路径，错误的几何引用应直接报错。
    fn path(&mut self, id: u32) -> Result<Option<Arc<Path>>> {
        match self.objects.get(id, &mut self.player.ctx)? {
            Object::Path(p) => Ok(Some(p.clone())),
            Object::Unsupported => Ok(None),
            _ => Err(wrong_type(id)),
        }
    }
    /// 逐条回放有界子记录，切换前撤销 GetDC 中产生的临时状态栈。
    fn record(&mut self, item: PlusRecord<'_>) -> Result<()> {
        if let Some((s, stack)) = self.dc.take() {
            self.player.state = s;
            self.player.stack = stack;
        }
        self.count += 1;
        if self.count > MAX_RECORDS {
            return Err(limit("EMF+ records exceed record budget"));
        }
        self.player.ctx.location = RecordLocation {
            record_type: Some(item.kind.into()),
            record_index: Some(self.count),
            offset: Some(item.offset),
        };
        let mut c = Cursor::new(item.data);
        let (k, f) = (item.kind, item.flags);
        if self.objects.pending() && k != OBJECT {
            return Err(bad("EMF+ object continuation interrupted"));
        }
        match k {
            HEADER => {
                c.version()?;
                c.u32()?;
                self.dpi = (c.u32()?.into(), c.u32()?.into());
                self.header = true;
                c.finish()?;
            }
            END_OF_FILE => {
                c.finish()?;
                self.eof = true;
            }
            _ if self.halted => {}
            COMMENT => {}
            GETDC => {
                c.finish()?;
                self.dc = Some((
                    self.player.state.clone(),
                    std::mem::take(&mut self.player.stack),
                ));
                // GetDC 区间里的 GDI 记录自带世界变换。EMF+ 的裁剪已在设备空间，不能二次平移。
                self.player.state.world = Matrix::IDENTITY;
                self.player.state.clip = self.state.clip.clone();
            }
            OBJECT => self.objects.define(f, &mut c, &mut self.player.ctx)?,
            SET_RENDERING_ORIGIN..=OFFSET_CLIP => {
                self.control(k, f, &mut c)?;
                c.finish()?;
            }
            DRAW_STRING => self.string(f, &mut c)?,
            DRAW_DRIVER_STRING => self.driver(f, &mut c)?,
            DRAW_IMAGE | DRAW_IMAGE_POINTS => self.image(k, f, &mut c)?,
            CLEAR..=DRAW_BEZIERS | STROKE_FILL_PATH => self.shape(k, f, &mut c)?,
            SERIALIZABLE_OBJECT => self.player.ctx.warn(
                "emfplus_effect_ignored",
                "image effects are not implemented",
            ),
            _ => self.halt(format!(
                "unknown EMF+ record {k:#x} may change graphics state"
            )),
        }
        Ok(())
    }

    /// 将指定编号的状态保存在当前栈中，可区分保存和容器边界。
    fn save(&mut self, id: u32, kind: &'static str) -> Result<()> {
        if self.stack.len() >= MAX_STATE_DEPTH {
            return Err(limit("EMF+ state stack exceeds depth budget"));
        }
        self.stack.push((id, kind, self.state.clone()));
        Ok(())
    }
    /// 查找最近匹配的状态并删除其后所有嵌套项。
    fn restore(&mut self, id: u32, kind: &str) -> Result<()> {
        let i = self
            .stack
            .iter()
            .rposition(|(n, k, _)| *n == id && *k == kind)
            .ok_or_else(|| bad(format!("EMF+ {kind} state index is not saved: {id}")))?;
        self.state = self.stack[i].2.clone();
        self.stack.truncate(i);
        Ok(())
    }
    /// 将当前世界空间的裁剪轮廓冻结在设备空间。
    fn clip(&mut self, path: &Path, mode: u16) -> Result<()> {
        let name = match mode {
            0 => "copy",
            1 => "and",
            2 => "or",
            3 => "xor",
            4 => "diff",
            _ => {
                self.halt(format!(
                    "clip combine mode {mode} cannot be approximated safely"
                ));
                return Ok(());
            }
        };
        let mapped = path.mapped(self.matrix()?);
        self.player.ctx.points(path.point_count())?;
        if mode != 0 && self.state.clip.len() >= MAX_CLIP_OPERATIONS {
            return Err(limit("EMF+ clip operations exceed budget"));
        }
        self.state.clip = append_clip(
            &self.state.clip,
            ClipOperation {
                path: Arc::new(mapped),
                mode: name,
                fill_rule: "evenodd",
            },
        )?;
        Ok(())
    }
    /// 处理容器、世界变换、页面单位、剪裁区和有诊断的渲染选项。
    fn control(&mut self, k: u16, f: u16, c: &mut Cursor<'_>) -> Result<()> {
        let id = u32::from(f & 255);
        let mode = (f >> 8) & 15;
        match k {
            SAVE | BEGIN_CONTAINER_NO_PARAMS => {
                self.save(c.u32()?, if k == SAVE { "save" } else { "container" })?
            }
            RESTORE | END_CONTAINER => {
                self.restore(c.u32()?, if k == RESTORE { "save" } else { "container" })?
            }
            BEGIN_CONTAINER => {
                let (dst, src, index) = (c.rect(false)?, c.rect(false)?, c.u32()?);
                if src.width() == 0. || src.height() == 0. {
                    return Err(bad("zero EMF+ container source extent"));
                }
                self.units(id)?;
                let parent = self.matrix()?;
                self.save(index, "container")?;
                let mapping = Matrix::new(
                    dst.width() / src.width(),
                    0.,
                    0.,
                    dst.height() / src.height(),
                    dst.left - src.left * dst.width() / src.width(),
                    dst.top - src.top * dst.height() / src.height(),
                );
                self.state = PlusState {
                    container: mapping.then(parent),
                    unit: 2,
                    clip: self.state.clip.clone(),
                    ..Default::default()
                };
            }
            RESET_WORLD_TRANSFORM => self.state.world = Matrix::IDENTITY,
            SET_WORLD_TRANSFORM
            | MULTIPLY_WORLD_TRANSFORM
            | TRANSLATE_WORLD_TRANSFORM
            | SCALE_WORLD_TRANSFORM
            | ROTATE_WORLD_TRANSFORM => {
                let m = match k {
                    SET_WORLD_TRANSFORM | MULTIPLY_WORLD_TRANSFORM => c.matrix()?,
                    TRANSLATE_WORLD_TRANSFORM => {
                        Matrix::new(1., 0., 0., 1., c.float()?, c.float()?)
                    }
                    SCALE_WORLD_TRANSFORM => Matrix::new(c.float()?, 0., 0., c.float()?, 0., 0.),
                    _ => {
                        let (s, co) = c.float()?.to_radians().sin_cos();
                        Matrix::new(co, s, -s, co, 0., 0.)
                    }
                };
                self.state.world = if k == SET_WORLD_TRANSFORM {
                    m
                } else if f & 0x2000 != 0 {
                    self.state.world.then(m)
                } else {
                    m.then(self.state.world)
                };
                self.matrix()?;
            }
            SET_PAGE_TRANSFORM => {
                self.units(id)?;
                let scale = c.float()?;
                if scale <= 0. {
                    return Err(bad("EMF+ page scale must be positive"));
                }
                self.state.unit = id;
                self.state.scale = scale;
            }
            RESET_CLIP => self.state.clip = Arc::default(),
            SET_CLIP_RECT => self.clip(&c.rect(false)?.path(), mode)?,
            SET_CLIP_PATH => {
                if let Some(path) = self.path(id)? {
                    self.clip(&path, mode)?;
                } else {
                    self.halt("clip path object is unsupported");
                }
            }
            SET_CLIP_REGION => match self.objects.get(id, &mut self.player.ctx)? {
                Object::Region(Some(rect)) => self.clip(&rect.path(), mode)?,
                Object::Region(None) if mode == 0 => self.state.clip = Arc::default(),
                Object::Region(None) if mode == 1 => {}
                Object::Region(None) | Object::Unsupported => {
                    self.halt("complex region clipping is unsupported")
                }
                _ => return Err(wrong_type(id)),
            },
            OFFSET_CLIP => {
                let (x, y) = self.matrix()?.vector(c.point(false)?);
                let m = Matrix::new(1., 0., 0., 1., finite(x)?, finite(y)?);
                self.state.clip = self
                    .state
                    .clip
                    .iter()
                    .map(|op| ClipOperation {
                        path: Arc::new(op.path.mapped(m)),
                        ..op.clone()
                    })
                    .collect();
            }
            SET_RENDERING_ORIGIN => {
                let (x, y) = (c.i32()?, c.i32()?);
                if x != 0 || y != 0 {
                    self.player.ctx.warn(
                        "emfplus_rendering_approximation",
                        "rendering origin ignored",
                    );
                }
            }
            SET_ANTI_ALIAS_MODE..=SET_COMPOSITING_QUALITY => {
                let default = match k {
                    SET_ANTI_ALIAS_MODE => id <= 2,
                    SET_TEXT_CONTRAST => id == 4,
                    SET_INTERPOLATION_MODE | SET_PIXEL_OFFSET_MODE => id <= 1,
                    _ => id == 0,
                };
                if !default {
                    self.player.ctx.warn(
                        "emfplus_rendering_approximation",
                        format!("rendering setting {k:#x}={id} uses the standard renderer"),
                    );
                }
            }
            _ => self.halt(format!(
                "unknown EMF+ record {k:#x} may change graphics state"
            )),
        }
        Ok(())
    }
}
