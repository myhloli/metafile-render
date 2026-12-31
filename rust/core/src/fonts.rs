//! 离线字体匹配与字形整形，仅缓存系统文件目录；不缓存用户文字。
use crate::Font;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

static FILES: OnceLock<HashMap<String, PathBuf>> = OnceLock::new();
static DEFAULT_FONT: &[u8] = include_bytes!("../fonts/Aileron-Regular.otf");

/// 按上游字体文件名匹配规则折叠大小写与空格。
fn normalize(value: &str) -> String {
    value.to_lowercase().replace(' ', "")
}

/// 在系统字体目录中按稳定顺序登记可用字体，禁止使用文档字段构造本地路径。
fn collect(root: &Path, out: &mut HashMap<String, PathBuf>, depth: usize) {
    if depth == 0 {
        return;
    }
    let Ok(list) = std::fs::read_dir(root) else {
        return;
    };
    let mut paths = list.flatten().map(|entry| entry.path()).collect::<Vec<_>>();
    paths.sort();
    for path in paths {
        if path.is_dir() && !path.is_symlink() {
            collect(&path, out, depth - 1);
            continue;
        }
        if let Some(ext) = path.extension().and_then(|s| s.to_str())
            && matches!(ext.to_ascii_lowercase().as_str(), "otf" | "ttf" | "ttc")
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        {
            out.entry(normalize(stem)).or_insert(path);
        }
    }
}

/// 在首次需要文字时建立字体索引，纯图形不触发文件系统扫描。
fn files() -> &'static HashMap<String, PathBuf> {
    FILES.get_or_init(|| {
        let mut map = HashMap::new();
        let home = std::env::home_dir();
        let roots = if cfg!(target_os = "macos") {
            vec![
                Some("/System/Library/Fonts".into()),
                Some("/Library/Fonts".into()),
                home.map(|h| h.join("Library/Fonts")),
            ]
        } else if cfg!(windows) {
            vec![Some(
                PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:/Windows".into()))
                    .join("Fonts"),
            )]
        } else {
            vec![
                Some("/usr/share/fonts".into()),
                Some("/usr/local/share/fonts".into()),
                home.as_ref().map(|h| h.join(".fonts")),
                home.map(|h| h.join(".local/share/fonts")),
            ]
        };
        for root in roots.into_iter().flatten() {
            collect(&root, &mut map, 12);
        }
        map
    })
}

/// 为常用 Office 逻辑字体生成同族及兼容字形候选。
fn aliases(font: &Font) -> Vec<&str> {
    let mut values = match normalize(&font.face_name).as_str() {
        "euclidsymbol" => vec!["Euclid Symbol", "Symbol", "DejaVuSans"],
        "arial" => vec!["Arial", "LiberationSans-Regular", "DejaVuSans"],
        "calibri" => vec!["Calibri", "Carlito-Regular", "Arial", "DejaVuSans"],
        "cambria" => vec!["Cambria", "Caladea-Regular", "DejaVuSerif"],
        "timesnewroman" => vec!["Times New Roman", "LiberationSerif-Regular", "DejaVuSerif"],
        "couriernew" => vec!["Courier New", "LiberationMono-Regular", "DejaVuSansMono"],
        "simsun" => vec![
            "SimSun",
            "Songti SC",
            "NotoSerifCJKsc-Regular",
            "DejaVuSans",
        ],
        "microsoftyahei" => vec![
            "Microsoft YaHei",
            "PingFang SC",
            "NotoSansCJKsc-Regular",
            "DejaVuSans",
        ],
        _ => vec![font.face_name.as_str()],
    };
    if matches!(font.charset, 128 | 129 | 134 | 136) {
        values.push("PingFang SC");
        // macOS 的 Arial Unicode 文件覆盖半角片假名和中日韩文字，空 HOME 下也能找到系统副本。
        if cfg!(target_os = "macos") {
            values.push("Arial Unicode");
        }
        values.extend(["NotoSansCJKsc-Regular", "NotoSansCJK-Regular", "DejaVuSans"]);
    }
    values.push("DejaVuSans");
    values
}

/// 样式优先匹配粗斜体、粗体或斜体，最后尝试同名字体。
fn styles(name: &str, bold: bool, italic: bool) -> Vec<String> {
    let mut names = vec![];
    if bold || italic {
        let variants = match normalize(name).as_str() {
            "arial" => Some(["arialbd", "ariali", "arialbi"]),
            "timesnewroman" => Some(["timesbd", "timesi", "timesbi"]),
            "couriernew" => Some(["courbd", "couri", "courbi"]),
            "calibri" => Some(["calibrib", "calibrii", "calibriz"]),
            "cambria" => Some(["cambriab", "cambriai", "cambriaz"]),
            _ => None,
        };
        if let Some(v) = variants {
            names.push(
                v[if bold && italic {
                    2
                } else if bold {
                    0
                } else {
                    1
                }]
                .to_owned(),
            );
        }
        let base = name.trim_end_matches("Regular").trim_end_matches('-');
        let suffixes: &[&str] = if bold && italic {
            &["BoldItalic", "BoldOblique"]
        } else if bold {
            &["Bold"]
        } else {
            &["Italic", "Oblique"]
        };
        for suffix in suffixes {
            names.push(format!("{base}{suffix}"));
            names.push(format!("{base}-{suffix}"));
        }
    }
    names.push(name.into());
    names
}

#[derive(Debug, Clone)]
pub(crate) struct Resolved {
    pub bytes: Arc<[u8]>,
    pub family: String,
    pub style: String,
    pub reason: Option<&'static str>,
}

/// 从名称表优先获取英文名称，其次取首个可解码的同类记录。
fn sfnt_name(face: &ttf_parser::Face<'_>, id: u16) -> Option<String> {
    face.names()
        .into_iter()
        .filter(|v| v.name_id == id)
        .filter_map(|v| v.to_string().map(|s| (v.language_id != 0x409, s)))
        .min_by_key(|v| v.0)
        .map(|v| v.1)
}

/// 保持替代诊断所用的原名称与原语义；嵌入同版 Aileron 字体，无运行时 Pillow 依赖。
fn resolve(font: &Font) -> Resolved {
    let bold = font.weight >= 700;
    for alias in aliases(font) {
        for name in styles(alias, bold, font.italic) {
            let Some(path) = files().get(&normalize(&name)) else {
                continue;
            };
            let Ok(bytes) = std::fs::read(path) else {
                continue;
            };
            let Ok(face) = ttf_parser::Face::parse(&bytes, 0) else {
                continue;
            };
            let family = sfnt_name(&face, 1).unwrap_or_else(|| alias.to_owned());
            let style = sfnt_name(&face, 2).unwrap_or_else(|| "Regular".to_owned());
            let lower = style.to_lowercase();
            let reason = if normalize(&family) != normalize(&font.face_name) {
                Some("font family substituted")
            } else if (bold && !lower.contains("bold"))
                || (font.italic && !lower.contains("italic") && !lower.contains("oblique"))
            {
                Some("font style substituted")
            } else {
                None
            };
            return Resolved {
                bytes: bytes.into(),
                family,
                style,
                reason,
            };
        }
    }
    Resolved {
        bytes: Arc::from(DEFAULT_FONT),
        family: "Pillow default".into(),
        style: "Regular".into(),
        reason: Some("requested font unavailable"),
    }
}

/// 只缓存单次解析或绘制中实际用到的字体。逻辑名称可来自输入，限制键数量和字体总字节。
#[derive(Debug, Default)]
pub(crate) struct FontCache {
    fonts: HashMap<(String, bool, bool, u8), Resolved>,
    bytes: usize,
}

impl FontCache {
    /// 按实际参与字体选择的属性复用文件，缓存已满时仅使用当前字体。
    pub(crate) fn get(&mut self, font: &Font) -> Resolved {
        let key = (
            normalize(&font.face_name),
            font.weight >= 700,
            font.italic,
            font.charset,
        );
        if let Some(entry) = self.fonts.get(&key) {
            return entry.clone();
        }
        let entry = resolve(font);
        let bytes = self.bytes.saturating_add(entry.bytes.len());
        if self.fonts.len() < 256 && bytes <= 64 * 1024 * 1024 {
            self.bytes = bytes;
            self.fonts.insert(key, entry.clone());
        }
        entry
    }
}

impl Resolved {
    /// 在基线的 BASIC 字体布局中逐个字符取整前进宽度，保留 26.6 精度的字偶调整。
    pub fn shape(&self, text: &str, size: f64) -> Vec<(u16, f64)> {
        let Ok(face) = ttf_parser::Face::parse(&self.bytes, 0) else {
            return Vec::new();
        };
        let size = size.clamp(1., 4096.);
        let scale = size / f64::from(face.units_per_em());
        let mut run: Vec<(u16, f64)> = Vec::with_capacity(text.chars().count());
        for ch in text.chars() {
            let gid = face.glyph_index(ch).unwrap_or(ttf_parser::GlyphId(0));
            if let Some((prev, advance)) = run.last_mut()
                && let Some(kern) = face.tables().kern
                && let Some(value) = kern
                    .subtables
                    .into_iter()
                    .filter(|sub| sub.horizontal && !sub.variable && !sub.has_cross_stream)
                    .find_map(|sub| sub.glyphs_kerning(ttf_parser::GlyphId(*prev), gid))
            {
                let adjustment = f64::from(value) * scale * (size / 25.).min(1.);
                *advance += adjustment.round() / 64.;
            }
            let advance = f64::from(face.glyph_hor_advance(gid).unwrap_or_default()) * scale;
            run.push((gid.0, ((advance * 64.).round() / 64.).round()));
        }
        run
    }
    /// 字符串的逻辑前进宽度不依赖绘制后端。
    pub fn length(&self, text: &str, size: f64) -> f64 {
        self.shape(text, size).iter().map(|g| g.1).sum()
    }
    /// 返回与原始字号对应的上升和下降高度。
    pub fn metrics(&self, size: f64) -> (f64, f64) {
        let Ok(face) = ttf_parser::Face::parse(&self.bytes, 0) else {
            return (size, 0.);
        };
        let scale = size.clamp(1., 4096.) / f64::from(face.units_per_em());
        (
            (f64::from(face.ascender()) * scale).ceil(),
            (-f64::from(face.descender()) * scale).ceil(),
        )
    }
}
/// 在无显式字符位移并启用 TA_UPDATECP 时计算下一个逻辑起点。
pub(crate) fn advance(cache: &mut FontCache, font: &Font, text: &str) -> f64 {
    if text.is_empty() {
        return 0.;
    }
    let size = if font.height == 0. {
        12.
    } else {
        font.height.abs().round_ties_even().max(1.)
    };
    let face = cache.get(font);
    let mut advance = face.length(text, size);
    if font.width != 0. {
        advance *= font.width.abs() / face.length("0", size).max(1e-9);
    }
    advance.max(0.)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 只有跨过粗体阈值才需要重新匹配，字号和精确字重不应重复持有整个字体文件。
    #[test]
    fn bounded_logical_faces() {
        let mut cache = FontCache::default();
        let mut font = Font {
            weight: 400,
            ..Font::default()
        };
        let first = cache.get(&font);
        font.height = 96.;
        font.weight = 500;
        let next = cache.get(&font);
        assert!(Arc::ptr_eq(&first.bytes, &next.bytes));
        font.weight = 700;
        cache.get(&font);
        assert_eq!(cache.fonts.len(), 2);
        cache.bytes = 64 * 1024 * 1024;
        font.italic = true;
        cache.get(&font);
        assert_eq!(cache.fonts.len(), 2);
    }
}
