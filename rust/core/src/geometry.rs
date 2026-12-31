//! 浮点坐标采用设备空间，矩阵按 GDI 的行向量应用顺序组合。
use serde::{Serialize, Serializer, ser::SerializeStruct};
use std::f64::consts::{PI, TAU};

pub type Point = (f64, f64);
const KAPPA: f64 = 0.5522847498307936;

#[derive(Debug, Default, Copy, Clone, PartialEq, Serialize)]
pub struct Rect {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}
impl Rect {
    /// 保留初始方向，镜像映射需要带符号的宽高。
    pub fn new(left: f64, top: f64, right: f64, bottom: f64) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }
    /// 计算水平方向的有符号跨度。
    pub fn width(self) -> f64 {
        self.right - self.left
    }
    /// 计算垂直方向的有符号跨度。
    pub fn height(self) -> f64 {
        self.bottom - self.top
    }
    /// 将反向端点归一为左上至右下。
    pub fn normalized(self) -> Self {
        Self::new(
            self.left.min(self.right),
            self.top.min(self.bottom),
            self.left.max(self.right),
            self.top.max(self.bottom),
        )
    }
    /// 判断能否作为最终坐标映射的非退化边界。
    pub fn usable(&self) -> bool {
        self.width().abs() >= 1e-9
            && self.height().abs() >= 1e-9
            && self.width().is_finite()
            && self.height().is_finite()
    }
    /// 返回四角，按左上、右上、右下、左下排列。
    pub fn corners(self) -> [Point; 4] {
        [
            (self.left, self.top),
            (self.right, self.top),
            (self.right, self.bottom),
            (self.left, self.bottom),
        ]
    }
    /// 合并两个已经归一化的矩形。
    pub fn union(self, other: Self) -> Self {
        Self::new(
            self.left.min(other.left),
            self.top.min(other.top),
            self.right.max(other.right),
            self.bottom.max(other.bottom),
        )
    }
    /// 计算点列边界，允许单点，空点集返回空值。
    pub fn bounds(points: impl IntoIterator<Item = Point>) -> Option<Self> {
        points
            .into_iter()
            .map(|(x, y)| Self::new(x, y, x, y))
            .reduce(Self::union)
    }
    /// 生成闭合矩形路径。
    pub fn path(self) -> Path {
        let mut path = Path::default();
        for p in self.normalized().corners() {
            path.line_to(p);
        }
        path.close();
        path
    }
    /// 通过四段三次曲线表示圆角，半径限制为矩形对应半边。
    pub fn round_path(self, rx: f64, ry: f64) -> Path {
        let r = self.normalized();
        let (rx, ry) = (rx.abs().min(r.width() / 2.), ry.abs().min(r.height() / 2.));
        if rx <= 0. || ry <= 0. {
            return r.path();
        }
        let (kx, ky) = (rx * KAPPA, ry * KAPPA);
        let (l, t, b, d) = (r.left, r.top, r.right, r.bottom);
        let mut p = Path::default();
        p.move_to((l + rx, t));
        p.line_to((b - rx, t));
        p.cubic_to((b - rx + kx, t), (b, t + ry - ky), (b, t + ry));
        p.line_to((b, d - ry));
        p.cubic_to((b, d - ry + ky), (b - rx + kx, d), (b - rx, d));
        p.line_to((l + rx, d));
        p.cubic_to((l + rx - kx, d), (l, d - ry + ky), (l, d - ry));
        p.line_to((l, t + ry));
        p.cubic_to((l, t + ry - ky), (l + rx - kx, t), (l + rx, t));
        p.close();
        p
    }
    /// 从最右侧顺时针构造四个象限，与上游曲线控制点保持一致。
    pub fn ellipse(self) -> Path {
        let r = self.normalized();
        let (cx, cy) = ((r.left + r.right) / 2., (r.top + r.bottom) / 2.);
        let (rx, ry) = (r.width() / 2., r.height() / 2.);
        let mut p = Path::default();
        if rx <= 0. || ry <= 0. {
            return p;
        }
        let (kx, ky) = (rx * KAPPA, ry * KAPPA);
        p.move_to((cx + rx, cy));
        p.cubic_to((cx + rx, cy + ky), (cx + kx, cy + ry), (cx, cy + ry));
        p.cubic_to((cx - kx, cy + ry), (cx - rx, cy + ky), (cx - rx, cy));
        p.cubic_to((cx - rx, cy - ky), (cx - kx, cy - ry), (cx, cy - ry));
        p.cubic_to((cx + kx, cy - ry), (cx + rx, cy - ky), (cx + rx, cy));
        p.close();
        p
    }
    /// 按方向投影起终点到椭圆并离散化，扇形从圆心开始。
    pub fn arc(self, start: Point, end: Point, direction: u32, mode: ArcMode) -> Path {
        let r = self.normalized();
        let (cx, cy) = ((r.left + r.right) / 2., (r.top + r.bottom) / 2.);
        let (rx, ry) = (r.width() / 2., r.height() / 2.);
        let mut p = Path::default();
        if rx <= 0. || ry <= 0. {
            return p;
        }
        let angle = |(x, y): Point| ((y - cy) / ry).atan2((x - cx) / rx);
        let a = angle(start);
        let mut b = angle(end);
        if direction == 1 {
            while b >= a {
                b -= TAU;
            }
        } else {
            while b <= a {
                b += TAU;
            }
        }
        let sweep = b - a;
        let n = (sweep.abs() / (PI / 24.)).ceil().clamp(4., 256.) as u32;
        if mode == ArcMode::Pie {
            p.move_to((cx, cy));
        }
        for i in 0..=n {
            let t = a + sweep * f64::from(i) / f64::from(n);
            p.line_to((cx + rx * t.cos(), cy + ry * t.sin()));
        }
        if mode != ArcMode::Open {
            p.close();
        }
        p
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum ArcMode {
    Open,
    Chord,
    Pie,
}

#[derive(Debug, Copy, Clone, PartialEq, Serialize)]
pub struct Matrix {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
}
impl Default for Matrix {
    /// 新建时使用单位变换。
    fn default() -> Self {
        Self::IDENTITY
    }
}
impl Matrix {
    pub const IDENTITY: Self = Self {
        a: 1.,
        b: 0.,
        c: 0.,
        d: 1.,
        e: 0.,
        f: 0.,
    };
    /// 通过六个仿射系数创建矩阵。
    pub const fn new(a: f64, b: f64, c: f64, d: f64, e: f64, f: f64) -> Self {
        Self { a, b, c, d, e, f }
    }
    /// 将世界坐标映射到视口。
    pub fn apply(self, (x, y): Point) -> Point {
        (
            self.a * x + self.c * y + self.e,
            self.b * x + self.d * y + self.f,
        )
    }
    /// 对相对位移应用线性部分。
    pub fn vector(self, (x, y): Point) -> Point {
        (self.a * x + self.c * y, self.b * x + self.d * y)
    }
    /// 先应用当前矩阵再应用后继矩阵。
    pub fn then(self, m: Self) -> Self {
        Self::new(
            m.a * self.a + m.c * self.b,
            m.b * self.a + m.d * self.b,
            m.a * self.c + m.c * self.d,
            m.b * self.c + m.d * self.d,
            m.a * self.e + m.c * self.f + m.e,
            m.b * self.e + m.d * self.f + m.f,
        )
    }
    /// 返回沿两个坐标轴的映射长度。
    pub fn scales(self) -> Point {
        (self.a.hypot(self.b), self.c.hypot(self.d))
    }
    /// 映射矩形所有角点后计算包围盒。
    pub fn bounds(self, rect: Rect) -> Rect {
        Rect::bounds(rect.corners().map(|p| self.apply(p))).expect("four corners")
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Segment {
    Move(Point),
    Line(Point),
    Cubic([Point; 3]),
    Close,
}
impl Segment {
    /// 借用片段的端点和控制点，不产生临时分配。
    pub fn points(&self) -> &[Point] {
        match self {
            Self::Move(p) | Self::Line(p) => std::slice::from_ref(p),
            Self::Cubic(v) => v,
            Self::Close => &[],
        }
    }
    /// 返回与 SVG 和原始回放指令一致的操作符。
    pub fn verb(&self) -> &'static str {
        match self {
            Self::Move(_) => "M",
            Self::Line(_) => "L",
            Self::Cubic(_) => "C",
            Self::Close => "Z",
        }
    }
}
impl Serialize for Segment {
    /// 以公开诊断所需的操作符及点列结构输出。
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        let mut record = s.serialize_struct("PathSegment", 2)?;
        record.serialize_field("verb", self.verb())?;
        record.serialize_field("points", self.points())?;
        record.end()
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Path {
    pub segments: Vec<Segment>,
    #[serde(skip)]
    pub current: Option<Point>,
    #[serde(skip)]
    start: Option<Point>,
    #[serde(skip)]
    closed: bool,
}
impl Path {
    /// 以绝对坐标建立新子路径。
    pub fn move_to(&mut self, p: Point) {
        self.segments.push(Segment::Move(p));
        self.current = Some(p);
        self.start = Some(p);
        self.closed = false;
    }
    /// 关闭后再次绘制需从前一子路径起点显式移动。
    fn prepare(&mut self, p: Point) -> bool {
        if let Some(current) = self.current {
            if self.closed {
                self.move_to(current);
            }
            true
        } else {
            self.move_to(p);
            false
        }
    }
    /// 从当前点连接直线，空路径时只设初始点。
    pub fn line_to(&mut self, p: Point) {
        if self.prepare(p) {
            self.segments.push(Segment::Line(p));
            self.current = Some(p);
        }
    }
    /// 从当前点追加三次贝塞尔曲线。
    pub fn cubic_to(&mut self, c1: Point, c2: Point, p: Point) {
        if self.prepare(p) {
            self.segments.push(Segment::Cubic([c1, c2, p]));
            self.current = Some(p);
        }
    }
    /// 获取尚未闭合的有效子路径状态。
    pub fn open(&self) -> bool {
        self.current.is_some() && self.start.is_some() && !self.closed
    }
    /// 幂等闭合并将当前点恢复到起点。
    pub fn close(&mut self) {
        if self.open() {
            self.segments.push(Segment::Close);
            self.current = self.start;
            self.closed = true;
        }
    }
    /// 追加片段并维护子路径起止点。
    pub fn push(&mut self, segment: Segment) {
        match segment {
            Segment::Move(p) => self.move_to(p),
            Segment::Line(p) => self.line_to(p),
            Segment::Cubic([a, b, p]) => self.cubic_to(a, b, p),
            Segment::Close => self.close(),
        }
    }
    /// 按顺序拼接另一条路径。
    pub fn extend(&mut self, other: &Self) {
        for s in &other.segments {
            self.push(*s);
        }
    }
    /// 保持曲线结构，变换每个控制点与端点。
    pub fn mapped(&self, m: Matrix) -> Self {
        let mut path = Self {
            segments: Vec::with_capacity(self.segments.len()),
            ..Self::default()
        };
        for s in &self.segments {
            match *s {
                Segment::Move(p) => path.move_to(m.apply(p)),
                Segment::Line(p) => path.line_to(m.apply(p)),
                Segment::Cubic([a, b, p]) => path.cubic_to(m.apply(a), m.apply(b), m.apply(p)),
                Segment::Close => path.close(),
            }
        }
        path
    }
    /// 对填充路径补齐每个尚未闭合的子图形。
    pub fn close_all(&self) -> Self {
        let mut p = Self::default();
        for s in &self.segments {
            if matches!(s, Segment::Move(_)) {
                p.close();
            }
            p.push(*s);
        }
        p.close();
        p
    }
    /// 保守计算包含控制点的外接矩形。
    pub fn bounds(&self) -> Option<Rect> {
        Rect::bounds(
            self.segments
                .iter()
                .flat_map(|s| s.points().iter().copied()),
        )
    }
    /// 统计控制点和端点，用于计费及差分。
    pub fn point_count(&self) -> usize {
        self.segments.iter().map(|s| s.points().len()).sum()
    }
}
