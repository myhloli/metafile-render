//! 有状态 GDI 回放。WMF 和 EMF 共用设备上下文、对象表、路径、变换和诊断。
use crate::{context::Context, limits::*, reader::Reader, *};
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap},
    sync::Arc,
};
mod objects;
use objects::Object;

#[derive(Clone)]
pub(crate) struct State {
    pen: Pen,
    brush: Brush,
    font: Font,
    text_color: Color,
    background_color: Color,
    background_mode: u32,
    text_align: u32,
    map_mode: i32,
    window_origin: Point,
    window_extent: Point,
    viewport_origin: Point,
    viewport_extent: Point,
    wmf_viewport: wmf::Viewport,
    pub world: Matrix,
    position: Point,
    fill_mode: u32,
    rop2: u32,
    stretch_mode: u32,
    arc_direction: u32,
    miter_limit: f64,
    brush_origin: Point,
    pub clip: ClipStack,
}
impl Default for State {
    /// 构造不带宿主状态的默认设备上下文。
    fn default() -> Self {
        Self {
            pen: Pen::default(),
            brush: Brush::default(),
            font: Font::default(),
            text_color: BLACK,
            background_color: WHITE,
            background_mode: 2,
            text_align: 0,
            map_mode: 1,
            window_origin: (0., 0.),
            window_extent: (1., 1.),
            viewport_origin: (0., 0.),
            viewport_extent: (1., 1.),
            wmf_viewport: wmf::Viewport::Explicit,
            world: Matrix::default(),
            position: (0., 0.),
            fill_mode: 1,
            rop2: 13,
            stretch_mode: 1,
            arc_direction: 2,
            miter_limit: 10.,
            brush_origin: (0., 0.),
            clip: Arc::default(),
        }
    }
}
pub(crate) struct Player {
    pub header: Header,
    pub ctx: Context,
    pub state: State,
    pub stack: Vec<State>,
    emf_objects: HashMap<u32, Object>,
    wmf_objects: Vec<Option<Object>>,
    free: BinaryHeap<Reverse<usize>>,
    path: Path,
    active: bool,
    ready: bool,
}
/// 验证批量或逐点坐标变换结果。
fn checked(p: Point, kind: &str) -> Result<Point> {
    if p.0.abs() <= 1e12 && p.1.abs() <= 1e12 {
        Ok(p)
    } else {
        Err(limit(format!(
            "metafile {kind} is non-finite or unreasonably large"
        )))
    }
}

/// 追加单个布尔裁剪操作，采用引用计数共享路径，替换模式清除旧剪裁。
pub(crate) fn append_clip(current: &ClipStack, op: ClipOperation) -> Result<ClipStack> {
    if op.mode == "copy" {
        return Ok(Arc::from([op]));
    }
    if current.len() >= MAX_CLIP_OPERATIONS {
        return Err(limit(format!(
            "metafile exceeds max_clip_operations={MAX_CLIP_OPERATIONS}"
        )));
    }
    let mut result = current.to_vec();
    result.push(op);
    Ok(result.into())
}

impl Player {
    /// 初始化按文档独立的回放器。WMF 保留声明容量，按需分配最低可用对象槽。
    pub fn new(header: Header) -> Self {
        Self {
            header,
            ctx: Default::default(),
            state: if header.source_format == MetafileSourceFormat::Wmf {
                State::for_wmf(header.bounds)
            } else {
                State::default()
            },
            stack: vec![],
            emf_objects: HashMap::new(),
            wmf_objects: Vec::with_capacity(header.wmf_object_count.min(MAX_OBJECTS)),
            free: BinaryHeap::new(),
            path: Path::default(),
            active: false,
            ready: false,
        }
    }
    /// 保护保存栈深度，避免重复嵌套耗尽内存。
    fn save(&mut self) -> Result<()> {
        if self.stack.len() >= MAX_STATE_DEPTH {
            return Err(limit(format!(
                "metafile exceeds max_state_depth={MAX_STATE_DEPTH}"
            )));
        }
        self.stack.push(self.state.clone());
        Ok(())
    }
    /// 支持相对负索引和绝对正索引，错误恢复请求不改变当前状态。
    fn restore(&mut self, level: i32) {
        if self.stack.is_empty() {
            self.ctx.warn(
                "restore_dc_underflow",
                "RestoreDC ignored because the state stack is empty",
            );
            return;
        }
        if level == 0 {
            self.ctx
                .warn("restore_dc_zero", "RestoreDC level 0 is invalid");
            return;
        }
        let target = if level < 0 {
            self.stack.len() as i64 + i64::from(level)
        } else {
            i64::from(level) - 1
        };
        if !(0..self.stack.len() as i64).contains(&target) {
            self.ctx.warn(
                "restore_dc_out_of_range",
                format!("RestoreDC level is out of range: {level}"),
            );
            return;
        }
        self.stack.truncate(target as usize + 1);
        self.state = self.stack.pop().expect("validated index");
    }
    /// 按映射模式合成世界、窗口和视口变换，检查累计缩放与平移。
    fn matrix(&mut self) -> Result<Matrix> {
        let s = &self.state;
        let (dx, dy) = self.header.device_pixels_per_mm;
        let (sx, sy) = match s.map_mode {
            7 | 8 => {
                let (w, h) = s.window_extent;
                if w == 0. || h == 0. {
                    self.ctx.warn(
                        "zero_window_extent",
                        "zero window extent was replaced by identity mapping",
                    );
                    (1., 1.)
                } else {
                    (s.viewport_extent.0 / w, s.viewport_extent.1 / h)
                }
            }
            2 => (dx / 10., -dy / 10.),
            3 => (dx / 100., -dy / 100.),
            4 => (dx * 25.4 / 100., -dy * 25.4 / 100.),
            5 => (dx * 25.4 / 1000., -dy * 25.4 / 1000.),
            6 => (dx * 25.4 / 1440., -dy * 25.4 / 1440.),
            _ => (1., 1.),
        };
        let m = s.world.then(Matrix::new(
            sx,
            0.,
            0.,
            sy,
            s.viewport_origin.0 - s.window_origin.0 * sx,
            s.viewport_origin.1 - s.window_origin.1 * sy,
        ));
        if ![m.a, m.b, m.c, m.d, m.e, m.f]
            .iter()
            .all(|x| x.abs() <= 1e12)
        {
            return Err(limit(
                "metafile cumulative transform exceeds coordinate budget",
            ));
        }
        Ok(m)
    }
    /// 映射单点并校验最终坐标预算。
    fn point(&mut self, p: Point) -> Result<Point> {
        checked(self.matrix()?.apply(p), "coordinate")
    }
    /// 映射相对位移，不应用平移。
    fn vector(&mut self, p: Point) -> Result<Point> {
        checked(self.matrix()?.vector(p), "vector")
    }
    /// 对同批点复用矩阵，零窗口时保留逐点警告次数。
    fn points(&mut self, points: &mut [Point]) -> Result<()> {
        if points.is_empty() {
            return Ok(());
        }
        if matches!(self.state.map_mode, 7 | 8)
            && (self.state.window_extent.0 == 0. || self.state.window_extent.1 == 0.)
        {
            for p in points {
                *p = self.point(*p)?;
            }
        } else {
            let m = self.matrix()?;
            for p in points {
                *p = checked(m.apply(*p), "coordinate")?;
            }
        }
        Ok(())
    }
    /// 换算几何画笔的实际线宽，设备画笔保持像素单位。
    fn resolved_pen(&mut self) -> Result<Pen> {
        let mut pen = self.state.pen.clone();
        if !pen.null {
            let w = if pen.cosmetic {
                pen.width
            } else {
                let (x, y) = self.vector((if pen.width == 0. { 1. } else { pen.width }, 0.))?;
                x.hypot(y)
            };
            pen.width = w.max(1.);
        }
        Ok(pen)
    }
    /// 解释交替与绕数填充。
    fn rule(&self) -> &'static str {
        if self.state.fill_mode == 1 {
            "evenodd"
        } else {
            "nonzero"
        }
    }
    /// 单色设备画刷在绘制时取当前文字色和背景色。对外仍保存普通 DIB 画刷与实际调色板。
    fn resolved_brush(&self) -> Brush {
        let mut brush = self.state.brush.clone();
        if brush.kind == "wmf_mono" {
            let Some(bytes) = &mut brush.pattern else {
                return Brush::null();
            };
            let data = Arc::make_mut(bytes);
            for (entry, color) in data[40..48]
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip([self.state.text_color, self.state.background_color])
            {
                entry.copy_from_slice(&[color.blue, color.green, color.red, 0]);
            }
            brush.kind = "pattern";
        }
        if self.state.brush_origin != (0., 0.)
            && let Some(bytes) = &mut brush.pattern
            && let Some(tile) = BrushTile::from_dib(bytes)
        {
            let (x, y) = self.state.brush_origin;
            let data = Arc::make_mut(bytes);
            let bottom_up = data[11] == 0;
            for i in 0..8 {
                let row = tile.rows[(i + 8 - y.rem_euclid(8.) as usize) % 8];
                let dst = if bottom_up { 7 - i } else { i };
                data[48 + 4 * dst] = row.rotate_right(x.rem_euclid(8.) as u32);
            }
        }
        brush
    }

    /// 活动路径仅累积几何，否则按当前状态快照生成绘制命令。
    fn emit_path(&mut self, path: Path, stroke: bool, fill: bool) -> Result<()> {
        self.emit_path_with_rop(path, stroke, fill, self.state.rop2)
    }
    /// 普通路径使用当前 ROP2，明确指定源覆盖的位块操作不受该状态影响。
    fn emit_path_with_rop(
        &mut self,
        path: Path,
        stroke: bool,
        fill: bool,
        rop2: u32,
    ) -> Result<()> {
        if self.active {
            self.path.extend(&path);
            return Ok(());
        }
        if path.segments.is_empty() {
            return Ok(());
        }
        let pen = self.resolved_pen()?;
        let brush = self.resolved_brush();
        let cmd = DrawPathCommand {
            path: Arc::new(path),
            stroke: stroke && !pen.null,
            fill: fill && brush.kind != "null",
            pen,
            brush,
            fill_rule: self.rule(),
            rop2,
            miter_limit: self.state.miter_limit,
        };
        self.ctx.emit(Drawing::Path(cmd), self.state.clip.clone())
    }
    /// 对形状整体执行仿射变换，保留旋转、错切和反向轴。
    fn logical_path(&mut self, path: Path, stroke: bool, fill: bool) -> Result<()> {
        let mapped = path.mapped(self.matrix()?);
        self.emit_path(mapped, stroke, fill)
    }
    /// 移动逻辑游标，活动路径同时记录设备坐标。
    fn move_to(&mut self, p: Point) -> Result<()> {
        self.state.position = p;
        if self.active {
            let mapped = self.point(p)?;
            self.path.move_to(mapped);
        }
        Ok(())
    }
    /// 从当前游标续接折线或三次曲线，起点只映射一次。
    fn connected(&mut self, mut points: Vec<Point>, bezier: bool) -> Result<()> {
        if bezier && !points.len().is_multiple_of(3) {
            self.ctx.warn(
                "invalid_bezier_points",
                "PolyBezierTo point count is not a multiple of three",
            );
            points.truncate(points.len() / 3 * 3);
        }
        let Some(last) = points.last().copied() else {
            return Ok(());
        };
        self.points(&mut points)?;
        let current = self.point(self.state.position)?;
        let mut detached = Path::default();
        let path = if self.active {
            &mut self.path
        } else {
            &mut detached
        };
        if path.current != Some(current) {
            path.move_to(current);
        }
        if bezier {
            for [a, b, c] in points.as_chunks::<3>().0 {
                path.cubic_to(*a, *b, *c);
            }
        } else {
            for p in points {
                path.line_to(p);
            }
        }
        if !self.active {
            self.emit_path(detached, true, false)?;
        }
        self.state.position = last;
        Ok(())
    }
    /// ArcTo 先连接弧线起点，再将弧线末点保存为逻辑位置。
    fn connected_arc(&mut self, path: Path) -> Result<()> {
        let Some(last) = path.current else {
            return Ok(());
        };
        let m = self.matrix()?;
        let current = self.point(self.state.position)?;
        let mut detached = Path::default();
        let out = if self.active {
            &mut self.path
        } else {
            &mut detached
        };
        if out.current != Some(current) {
            out.move_to(current);
        }
        for s in path.segments {
            if let Segment::Move(p) | Segment::Line(p) = s {
                out.line_to(m.apply(p));
            }
        }
        if !self.active {
            self.emit_path(detached, true, false)?;
        }
        self.state.position = last;
        Ok(())
    }
    /// 取走已经 EndPath 的路径，未完成的路径保持活动状态。
    fn consume(&mut self) -> Path {
        if !self.ready {
            self.ctx.warn(
                "path_not_ready",
                "path operation ignored because no completed path exists",
            );
            return Default::default();
        }
        self.ready = false;
        std::mem::take(&mut self.path)
    }
    /// 解析 GDI 区域操作编号并冻结裁剪掩模。
    fn clip(&mut self, path: Path, mode: u32) -> Result<()> {
        let mode = match mode {
            1 => "and",
            2 => "or",
            3 => "xor",
            4 => "diff",
            5 => "copy",
            _ => {
                self.ctx.warn(
                    "unsupported_clip_mode",
                    format!("unsupported clip combine mode: {mode}"),
                );
                return Ok(());
            }
        };
        self.state.clip = append_clip(
            &self.state.clip,
            ClipOperation {
                path: Arc::new(path),
                mode,
                fill_rule: self.rule(),
            },
        )?;
        Ok(())
    }
    /// 平移已创建的设备剪裁区，不能修改之前绘制命令持有的剪裁。
    fn offset_clip(&mut self, offset: Point) -> Result<()> {
        let (x, y) = self.vector(offset)?;
        let m = Matrix::new(1., 0., 0., 1., x, y);
        self.state.clip = self
            .state
            .clip
            .iter()
            .map(|op| ClipOperation {
                path: Arc::new(op.path.mapped(m)),
                ..op.clone()
            })
            .collect();
        Ok(())
    }
    /// 将地图模式下的矩形裁剪区变换到设备空间。
    fn rect_clip(&mut self, rect: Rect, exclude: bool) -> Result<()> {
        let path = rect.path().mapped(self.matrix()?);
        self.clip(path, if exclude { 4 } else { 1 })
    }
    /// 解析单条 GDI 记录中的多个多边形或折线。
    fn polygons(&mut self, mut points: Vec<Point>, counts: &[usize], close: bool) -> Result<()> {
        self.points(&mut points)?;
        let mut path = Path::default();
        let mut at = 0;
        for &n in counts {
            if n > 0 {
                path.move_to(points[at]);
                for &p in &points[at + 1..at + n] {
                    path.line_to(p);
                }
                if close {
                    path.close();
                }
            }
            at += n;
        }
        self.emit_path(path, true, close)
    }
}
impl Reader<'_> {
    /// 验证点数组的字节范围后一次读出，WMF 与压缩 EMF 共用短坐标。
    fn points(self, at: usize, count: usize, short: bool, format: &str) -> Result<Vec<Point>> {
        let step = if short { 4 } else { 8 };
        if count > MAX_POINTS_PER_RECORD || count > self.tail(at)?.len() / step {
            return Err(bad(format!(
                "{format} point array exceeds record boundary: count={count}"
            )));
        }
        (0..count)
            .map(|i| {
                if short {
                    self.point16(at + i * step)
                } else {
                    self.point32(at + i * step)
                }
            })
            .collect()
    }
}
/// 分派共有的标量与基本绘制记录。
impl Player {
    /// 将非法前景混合模式保守映射为 COPYPEN，同时保留诊断。
    fn rop2(&mut self, code: u32, wmf: bool) {
        self.state.rop2 = if (1..=16).contains(&code) {
            code
        } else {
            let prefix = if wmf { "WMF " } else { "" };
            self.ctx.warn(
                "unsupported_rop2",
                format!("invalid {prefix}ROP2 will use COPYPEN approximation: {code}"),
            );
            13
        };
    }
    /// 按分子分母调整窗口或视口范围，零分母保留原状态。
    fn scale(&mut self, window: bool, x: Point, y: Point, wmf: bool) {
        if x.1 == 0. || y.1 == 0. {
            let prefix = if wmf { "WMF " } else { "" };
            self.ctx.warn(
                "zero_scale_denominator",
                format!("{prefix}viewport/window scale record has a zero denominator"),
            );
            return;
        }
        let extent = if window {
            &mut self.state.window_extent
        } else {
            self.state.wmf_viewport = wmf::Viewport::Explicit;
            &mut self.state.viewport_extent
        };
        *extent = (extent.0 * x.0 / x.1, extent.1 * y.0 / y.1);
    }
    /// SetPixel 在设备空间创建无描边的一像素矩形。
    fn pixel(&mut self, p: Point, color: u32) -> Result<()> {
        let (x, y) = self.point(p)?;
        let drawing = DrawPathCommand {
            path: Arc::new(Rect::new(x, y, x + 1., y + 1.).path()),
            pen: Pen {
                null: true,
                ..Default::default()
            },
            brush: Brush {
                color: Color::colorref(color),
                ..Default::default()
            },
            stroke: false,
            fill: true,
            fill_rule: "evenodd",
            rop2: 13,
            miter_limit: 10.,
        };
        self.ctx
            .emit(Drawing::Path(drawing), self.state.clip.clone())
    }
}
mod bitmap;
mod emf;
mod text;
mod wmf;
