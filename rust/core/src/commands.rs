//! GDI 与 EMF+ 共享图形状态快照。相同裁剪栈、图片和路径由不同指令安全共享。
use crate::{limits::*, *};
use serde::Serialize;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Color {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
    pub alpha: u8,
}
pub const BLACK: Color = Color::rgb(0, 0, 0);
pub const WHITE: Color = Color::rgb(255, 255, 255);
impl Color {
    /// 构造不透明色。
    pub const fn rgb(red: u8, green: u8, blue: u8) -> Self {
        Self {
            red,
            green,
            blue,
            alpha: 255,
        }
    }
    /// 解码 GDI 的 COLORREF，低字节为红色。
    pub fn colorref(n: u32) -> Self {
        Self::rgb(n as u8, (n >> 8) as u8, (n >> 16) as u8)
    }
    /// 解码 EMF+ 的 ARGB，保留透明度。
    pub fn argb(n: u32) -> Self {
        let [alpha, red, green, blue] = n.to_be_bytes();
        Self {
            red,
            green,
            blue,
            alpha,
        }
    }
    /// 输出 SVG 的小写十六进制颜色。
    pub fn svg(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.red, self.green, self.blue)
    }
    /// 返回直通 RGBA 通道顺序。
    pub const fn rgba(self) -> [u8; 4] {
        [self.red, self.green, self.blue, self.alpha]
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Pen {
    pub color: Color,
    pub width: f64,
    pub style: u32,
    pub cosmetic: bool,
    pub null: bool,
    pub cap: &'static str,
    pub join: &'static str,
    pub dashes: Vec<f64>,
}
impl Default for Pen {
    /// GDI 缺省黑色圆端画笔。
    fn default() -> Self {
        Self {
            color: BLACK,
            width: 1.,
            style: 0,
            cosmetic: true,
            null: false,
            cap: "round",
            join: "round",
            dashes: Vec::new(),
        }
    }
}
impl Pen {
    /// 解码 PS_STYLE、端点和连接标志，扩展画笔按 PS_GEOMETRIC 判断度量单位。
    pub fn gdi(style: u32, width: f64, color: u32, extended: bool) -> Self {
        let cap = if style & 0x100 != 0 {
            "square"
        } else if style & 0x200 != 0 {
            "flat"
        } else {
            "round"
        };
        let join = if style & 0x1000 != 0 {
            "bevel"
        } else if style & 0x2000 != 0 {
            "miter"
        } else {
            "round"
        };
        let cosmetic = if extended {
            style & 0x10000 == 0
        } else {
            width.abs() <= 1.
        };
        let w = width.abs().max(1.);
        let dashes = match style & 15 {
            1 => vec![6. * w, 3. * w],
            2 => vec![w, 2. * w],
            3 => vec![6. * w, 2. * w, w, 2. * w],
            4 => vec![6. * w, 2. * w, w, 2. * w, w, 2. * w],
            8 => vec![w, w],
            _ => vec![],
        };
        Self {
            color: Color::colorref(color),
            width: w,
            style,
            cosmetic,
            null: style & 15 == 5,
            cap,
            join,
            dashes,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Brush {
    pub kind: &'static str,
    pub color: Color,
    pub hatch: u32,
    pub pattern: Option<Arc<[u8]>>,
}
/// GDI 的标准 8×8 单色图案。行字节按设备坐标从上到下排列，最高位对应最左边的像素。
pub(crate) struct BrushTile {
    pub rows: [u8; 8],
    pub colors: [Color; 2],
}
impl BrushTile {
    /// 只接受完整的单平面、两项 RGB 调色板、无压缩 BITMAPINFOHEADER。其余格式保留诊断。
    pub fn from_dib(data: &[u8]) -> Option<Self> {
        let r = reader::Reader::new(data);
        if data.len() != 80
            || r.u32(0).ok()? != 40
            || r.i32(4).ok()? != 8
            || r.i32(8).ok()?.unsigned_abs() != 8
            || r.u16(12).ok()? != 1
            || r.u16(14).ok()? != 1
            || r.u32(16).ok()? != 0
            || !matches!(r.u32(32).ok()?, 0 | 2)
        {
            return None;
        }
        let mut rows = std::array::from_fn(|i| data[48 + 4 * i]);
        if r.i32(8).ok()? > 0 {
            rows.reverse();
        }
        let colors = [40, 44].map(|i| Color::rgb(data[i + 2], data[i + 1], data[i]));
        Some(Self { rows, colors })
    }

    /// 纹理锚定在输出设备原点，超采样时由调用方折回目标像素坐标。
    pub fn pixel(&self, x: usize, y: usize) -> Color {
        self.colors[((self.rows[y % 8] >> (7 - x % 8)) & 1) as usize]
    }
}

impl Default for Brush {
    /// GDI 缺省为白色实心画刷。
    fn default() -> Self {
        Self {
            kind: "solid",
            color: WHITE,
            hatch: 0,
            pattern: None,
        }
    }
}
impl Brush {
    /// 无填充画刷，保留白色默认值。
    pub fn null() -> Self {
        Self {
            kind: "null",
            ..Default::default()
        }
    }
    /// 从逻辑画刷记录解析实色、空、阴影线和模式画刷。
    pub fn gdi(style: u32, color: u32, hatch: u32, pattern: Option<&[u8]>) -> Self {
        let kind = match style {
            1 => return Self::null(),
            2 => "hatch",
            3 | 5..=8 => "pattern",
            _ => "solid",
        };
        Self {
            kind,
            color: Color::colorref(color),
            hatch,
            pattern: if kind == "pattern" {
                pattern.map(Arc::from)
            } else {
                None
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Font {
    pub face_name: String,
    pub height: f64,
    pub width: f64,
    pub weight: i32,
    pub italic: bool,
    pub underline: bool,
    pub strikeout: bool,
    pub charset: u8,
    pub escapement: f64,
    pub orientation: f64,
}
impl Default for Font {
    /// 默认使用 Arial 逻辑字体，高度符号保留字符高度语义。
    fn default() -> Self {
        Self {
            face_name: "Arial".into(),
            height: -12.,
            width: 0.,
            weight: 400,
            italic: false,
            underline: false,
            strikeout: false,
            charset: 1,
            escapement: 0.,
            orientation: 0.,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ClipOperation {
    pub path: Arc<Path>,
    pub mode: &'static str,
    pub fill_rule: &'static str,
}
pub type ClipStack = Arc<[ClipOperation]>;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DrawPathCommand {
    pub path: Arc<Path>,
    pub pen: Pen,
    pub brush: Brush,
    pub stroke: bool,
    pub fill: bool,
    pub fill_rule: &'static str,
    pub rop2: u32,
    pub miter_limit: f64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct TextAlignment {
    pub horizontal: &'static str,
    pub vertical: &'static str,
}
impl TextAlignment {
    /// 在 GDI 边界将对齐位转换为独立文本语义。
    pub fn gdi(flags: u32) -> Self {
        Self {
            horizontal: if flags & 6 == 6 {
                "center"
            } else if flags & 2 != 0 {
                "right"
            } else {
                "left"
            },
            vertical: if flags & 24 == 24 {
                "baseline"
            } else if flags & 8 != 0 {
                "bottom"
            } else {
                "top"
            },
        }
    }
    /// 返回对齐点在行宽中的位置，左右端分别为零和一。
    pub fn factor(self) -> f64 {
        match self.horizontal {
            "center" => 0.5,
            "right" => 1.,
            _ => 0.,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DrawTextCommand {
    pub text: String,
    pub origin: Point,
    pub positions: Vec<Point>,
    pub font: Font,
    pub font_height: f64,
    pub rotation: f64,
    pub alignment: TextAlignment,
    pub color: Color,
    pub background_color: Color,
    pub opaque: bool,
    pub bounds: Option<Rect>,
    pub advance_end: Option<Point>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum ImagePayload {
    Dib {
        header: Arc<[u8]>,
        bits: Arc<[u8]>,
        use_source_alpha: bool,
    },
    Encoded {
        png: Arc<[u8]>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DrawImageCommand {
    pub image: ImagePayload,
    pub destination: [Point; 4],
    pub source: Option<Rect>,
    pub rop: u32,
    pub stretch_mode: u32,
    pub constant_alpha: u8,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type")]
pub enum Drawing {
    #[serde(rename = "DrawPathCommand")]
    Path(DrawPathCommand),
    #[serde(rename = "DrawTextCommand")]
    Text(DrawTextCommand),
    #[serde(rename = "DrawImageCommand")]
    Image(DrawImageCommand),
    #[serde(rename = "ClearCommand")]
    Clear { color: Color, bounds: Rect },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Command {
    #[serde(flatten)]
    pub drawing: Drawing,
    pub clip: ClipStack,
    pub location: RecordLocation,
}
impl Command {
    /// 对缺少显式边界的普通 WMF，依据路径控制点、字高与图像角点推断可见区。
    pub fn bounds(&self) -> Option<Rect> {
        match &self.drawing {
            Drawing::Path(p) => p.path.bounds(),
            Drawing::Image(i) => Rect::bounds(i.destination),
            Drawing::Clear { bounds, .. } => Some(*bounds),
            Drawing::Text(t) => {
                if let Some(r) = t.bounds.filter(|r| r.width() != 0. && r.height() != 0.) {
                    return Some(r);
                }
                let h = t.font_height;
                let mut w = (h * 0.6 * t.text.chars().count() as f64).max(h);
                if let Some(end) = t.advance_end {
                    w = w.max((end.0 - t.origin.0).abs());
                }
                let x = t.origin.0 - w * t.alignment.factor();
                Some(Rect::new(x, t.origin.1 - h, x + w, t.origin.1 + h * 0.25))
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MetafileDocument {
    pub source_format: MetafileSourceFormat,
    pub emfplus_mode: EmfPlusMode,
    pub bounds: Rect,
    pub width: u32,
    pub height: u32,
    pub commands: Vec<Command>,
    pub diagnostics: Vec<MetafileDiagnostic>,
    #[serde(skip)]
    pub(crate) omitted: usize,
    pub partial: bool,
}
impl MetafileDocument {
    /// 将命令从原设备坐标映射到实际画布。
    pub fn matrix(&self, scale: u32) -> Matrix {
        let r = self.bounds.normalized();
        let (sx, sy) = (
            (self.width * scale) as f64 / r.width(),
            (self.height * scale) as f64 / r.height(),
        );
        Matrix::new(sx, 0., 0., sy, -r.left * sx, -r.top * sy)
    }
    /// 绘制工作量计入每个指令的每层裁剪。
    pub fn work(&self) -> u64 {
        self.commands
            .iter()
            .map(|c| 1 + c.clip.len() as u64)
            .sum::<u64>()
            .max(1)
    }
    /// 避免放大嵌入位图，纯矢量画面在预算内选择 4 或 2 倍采样。
    pub fn raster_scale(&self, maximum: u32) -> u32 {
        if self
            .commands
            .iter()
            .any(|c| matches!(c.drawing, Drawing::Image(_)))
        {
            return 1;
        }
        let work = self.work();
        for scale in [4u32, 2] {
            if scale > maximum || self.width.max(self.height) > MAX_CANVAS_DIMENSION / scale {
                continue;
            }
            let pixels = (self.width * scale) as u64 * (self.height * scale) as u64;
            if pixels <= MAX_CANVAS_PIXELS && pixels <= MAX_RENDER_WORK_PIXELS / work {
                return scale;
            }
        }
        1
    }
}
