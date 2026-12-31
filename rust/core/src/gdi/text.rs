use super::objects::{ansi, utf16};
use super::*;
const OPAQUE: u32 = 2;
const CLIPPED: u32 = 4;
const GLYPH_INDEX: u32 = 16;
const PDY: u32 = 8192;

/// 仅对明确的 Symbol 字体解码 Adobe 槽位。多值采用原表首项，保留专用字形的原编码。
fn symbol_slot(slot: u8) -> Option<char> {
    static TABLE: std::sync::LazyLock<[Option<char>; 256]> = std::sync::LazyLock::new(|| {
        let mut table = [None; 256];
        for line in include_str!("../../fonts/Adobe-Symbol.txt")
            .lines()
            .filter(|s| !s.starts_with('#') && !s.is_empty())
        {
            let mut fields = line.split('\t');
            let value = u32::from_str_radix(fields.next().unwrap(), 16).unwrap();
            let index = u8::from_str_radix(fields.next().unwrap(), 16).unwrap() as usize;
            if !(0xe000..=0xf8ff).contains(&value) && table[index].is_none() {
                table[index] = char::from_u32(value);
            }
        }
        table
    });
    // Unicode 3.2 已为 Symbol 的圆括号、方括号和花括号组件分配正式码位。
    let (first, base) = match slot {
        0xe6..=0xe8 => (0xe6, 0x239b),
        0xe9..=0xeb => (0xe9, 0x23a1),
        0xec..=0xef => (0xec, 0x23a7),
        0xf6..=0xf8 => (0xf6, 0x239e),
        0xf9..=0xfb => (0xf9, 0x23a4),
        0xfc..=0xfe => (0xfc, 0x23ab),
        _ => return TABLE[slot as usize],
    };
    char::from_u32(base + u32::from(slot - first))
}

/// ANSI 直接按字节查表，宽字符只解码微软的 F0xx 符号槽，避免错误转换真实 Unicode 或正文。
fn gdi_text(data: &[u8], font: &Font, wide: bool) -> String {
    let text = if wide {
        utf16(data)
    } else {
        ansi(data, font.charset)
    };
    // 原 Shift-JIS 表未收录 Windows-31J 扩展。只在旧解码失败且整串可无损映射时补全。
    if !wide
        && font.charset == 128
        && text.contains(char::REPLACEMENT_CHARACTER)
        && let Some(decoded) =
            encoding_rs::SHIFT_JIS.decode_without_bom_handling_and_without_replacement(data)
        && !decoded
            .chars()
            .any(|c| matches!(c, '\u{e000}'..='\u{f8ff}'))
    {
        return decoded.into_owned();
    }
    if !font.face_name.eq_ignore_ascii_case("Symbol")
        && !font.face_name.eq_ignore_ascii_case("Euclid Symbol")
    {
        return text;
    }
    if wide {
        text.chars()
            .map(|c| match c {
                '\u{f020}'..='\u{f0ff}' => symbol_slot(c as u8).unwrap_or(c),
                _ => c,
            })
            .collect()
    } else if data.len() == text.chars().count() {
        data.iter()
            .zip(text.chars())
            .map(|(&b, c)| symbol_slot(b).unwrap_or(c))
            .collect()
    } else {
        text
    }
}

/// ANSI 的 DX 逐字节记录，宽字符版逐 UTF-16 码元记录。按解码边界合并同一字符的所有位移。
fn character_advances(text: &str, data: &[u8], charset: u8, wide: bool, advances: &mut Vec<Point>) {
    if advances.is_empty() || text.chars().count() == advances.len() {
        return;
    }
    let (codec, step) = if wide {
        (encoding_rs::UTF_16LE, 2)
    } else {
        (objects::ansi_codec(charset), 1)
    };
    let mut decoder = codec.new_decoder_without_bom_handling();
    let mut buf = String::with_capacity(12);
    let mut combined = Vec::with_capacity(text.chars().count());
    let mut delta = (0., 0.);
    for (i, (unit, (x, y))) in data.chunks_exact(step).zip(advances.iter()).enumerate() {
        delta.0 += x;
        delta.1 += y;
        let (state, used) =
            decoder.decode_to_string_without_replacement(unit, &mut buf, i + 1 == advances.len());
        // 损坏或一对多映射无法可靠还原边界，保留原回放行为。
        if state != encoding_rs::DecoderResult::InputEmpty
            || used != step
            || buf.chars().count() > 1
        {
            return;
        }
        if !buf.is_empty() {
            combined.push(delta);
            delta = (0., 0.);
            buf.clear();
        }
    }
    if combined.len() == text.chars().count() {
        *advances = combined;
    }
}

impl Context {
    /// 排除 XML 中不可表示的控制字符，同时按原字符下标保留位置映射。
    pub(crate) fn clean_text(&mut self, text: &mut String, positions: &mut Vec<Point>) {
        let unsafe_char = |c: char| matches!(c,'\0'..='\u{8}'|'\n'..='\u{1f}'|'\u{85}'|'\u{2029}'|'\u{fffe}'|'\u{ffff}');
        if !text.chars().any(unsafe_char) {
            return;
        }
        self.warn(
            "text_control_filtered",
            "removed paragraph separators or XML-invalid characters from text",
        );
        if !positions.is_empty() {
            let mut chars = text.chars();
            positions.retain(|_| !chars.next().is_some_and(unsafe_char));
        }
        text.retain(|c| !unsafe_char(c));
    }
}
impl Player {
    /// 处理字形编号、逐字位移、逻辑游标和局部背景裁剪后生成统一文本命令。
    fn text(
        &mut self,
        mut text: String,
        reference: Point,
        options: u32,
        bounds: Option<Rect>,
        advances: &[Point],
    ) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        if options & GLYPH_INDEX != 0 {
            self.ctx.warn(
                "glyph_index_text",
                "glyph-index text was replaced with visible placeholder glyphs",
            );
            text = "□".repeat(text.chars().count());
        }
        let update = self.state.text_align & 1 != 0;
        let logical = if update {
            self.state.position
        } else {
            reference
        };
        let origin = self.point(logical)?;
        let mut positions = vec![];
        let mut advance_end = None;
        let font = self.state.font.clone();
        if !advances.is_empty() {
            let mut cursor = logical;
            for (i, _) in text.chars().enumerate() {
                positions.push(self.point(cursor)?);
                if let Some((dx, dy)) = advances.get(i) {
                    cursor.0 += dx;
                    cursor.1 += dy;
                }
            }
            advance_end = Some(self.point(cursor)?);
            if update {
                self.state.position = cursor;
            }
        }
        self.ctx.clean_text(&mut text, &mut positions);
        if advances.is_empty() && update {
            let advance = fonts::advance(&mut self.ctx.fonts, &font, &text);
            let angle = (font.escapement / 10.).to_radians();
            self.state.position = (
                logical.0 + advance * angle.cos(),
                logical.1 - advance * angle.sin(),
            );
        }
        if text.is_empty() && (bounds.is_none() || options & OPAQUE == 0) {
            return Ok(());
        }
        let (x, y) = self.vector((0., if font.height == 0. { -12. } else { font.height }))?;
        let baseline = self.vector((1., 0.))?;
        let rotation = baseline.1.atan2(baseline.0).to_degrees() + font.escapement / 10.;
        let mut clip = self.state.clip.clone();
        let mut mapped = None;
        if let Some(r) = bounds.filter(|_| options & (OPAQUE | CLIPPED) != 0) {
            let mut points = r.corners();
            self.points(&mut points)?;
            mapped = Rect::bounds(points);
            if let Some(b) = mapped.filter(|_| options & CLIPPED != 0) {
                clip = append_clip(
                    &clip,
                    ClipOperation {
                        path: Arc::new(b.path()),
                        mode: "and",
                        fill_rule: "evenodd",
                    },
                )?;
            }
        }
        self.ctx.emit(
            Drawing::Text(DrawTextCommand {
                text,
                origin,
                positions,
                font,
                font_height: x.hypot(y).max(1.),
                rotation,
                color: self.state.text_color,
                background_color: self.state.background_color,
                opaque: options & OPAQUE != 0 || self.state.background_mode == 2,
                bounds: mapped,
                advance_end,
                alignment: TextAlignment::gdi(self.state.text_align),
            }),
            clip,
        )
    }

    /// 区分 ANSI 和 UTF-16 记录，检查 DX 和 PDY 数组的完整边界。
    pub(super) fn emf_text(&mut self, wide: bool, r: Reader<'_>) -> Result<()> {
        if r.len() < 76 {
            return Err(bad("EMF ExtTextOut record is truncated"));
        }
        let n = r.size(44)?;
        if n > MAX_POINTS_PER_RECORD {
            return Err(limit(format!(
                "EMF text exceeds max characters={MAX_POINTS_PER_RECORD}"
            )));
        }
        let opts = r.u32(52)?;
        let data = r.bytes(r.size(48)?, if wide { n * 2 } else { n })?;
        let text = gdi_text(data, &self.state.font, wide);
        let dx = r.size(72)?;
        let mut advances = vec![];
        if dx != 0 {
            let step = if opts & PDY != 0 { 8 } else { 4 };
            if n > r.tail(dx)?.len() / step {
                return Err(bad("EMF ExtTextOut advance array exceeds record boundary"));
            }
            advances.reserve(n);
            for i in 0..n {
                let at = dx + i * step;
                advances.push((
                    r.i32(at)?.into(),
                    if step == 8 { r.i32(at + 4)?.into() } else { 0. },
                ));
            }
        }
        self.ctx.points(n)?;
        character_advances(&text, data, self.state.font.charset, wide, &mut advances);
        self.text(text, r.point32(36)?, opts, Some(r.rect32(56)?), &advances)
    }

    /// 读取按字对齐的 WMF TextOut 和可选矩形及位移表的 ExtTextOut。
    pub(super) fn wmf_text(&mut self, extended: bool, r: Reader<'_>) -> Result<()> {
        if !extended {
            let n = r.u16(0)? as usize;
            if n > r.tail(2)?.len() {
                return Err(bad("WMF TextOut string exceeds record boundary"));
            }
            let text = gdi_text(r.bytes(2, n)?, &self.state.font, false);
            let pos = r.yx(2 + n + (n & 1))?;
            self.ctx.points(n)?;
            return self.text(text, pos, 0, None, &[]);
        }
        let reference = r.yx(0)?;
        let n = r.u16(4)? as usize;
        let opts = u32::from(r.u16(6)?);
        let (at, bounds) = if opts & (OPAQUE | CLIPPED) != 0 {
            let (x, y) = r.point16(8)?;
            let (x1, y1) = r.point16(12)?;
            (16, Some(Rect::new(x, y, x1, y1)))
        } else {
            (8, None)
        };
        if n > r.tail(at)?.len() {
            return Err(bad("WMF ExtTextOut string exceeds record boundary"));
        }
        let data = r.bytes(at, n)?;
        let text = gdi_text(data, &self.state.font, false);
        let mut advances = vec![];
        let dx = at + n + (n & 1);
        if r.tail(dx)?.len() >= n * 2 {
            for i in 0..n {
                advances.push((r.i16(dx + 2 * i)?.into(), 0.));
            }
        }
        self.ctx.points(n)?;
        character_advances(&text, data, self.state.font.charset, false, &mut advances);
        self.text(text, reference, opts, bounds, &advances)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 乘号与希腊字母的窄、宽输入应等价，未知槽、普通 Unicode 和正文不应改写。
    #[test]
    fn symbol_slots_are_not_ordinary_text() {
        let symbol = Font {
            face_name: "Symbol".into(),
            ..Default::default()
        };
        assert_eq!(gdi_text(b"b=\xb4", &symbol, false), "β=×");
        let wide: Vec<u8> = [0xf062u16, 0x003d, 0xf0b4, 0x0062, 0xf0ff, 0x03bc]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(gdi_text(&wide, &symbol, true), "β=×b\u{f0ff}μ");
        assert_eq!(gdi_text(b"b=\xb4", &Font::default(), false), "b=´");
    }

    /// 只有指定符号字体或日文代码页时才还原数学括号、Windows 扩展罗马数字。
    #[test]
    fn bracket_parts_and_vendor_digits_keep_their_charset() {
        let mut font = Font {
            face_name: "Euclid Symbol".into(),
            ..Default::default()
        };
        assert_eq!(gdi_text(b"\xec\xef\xed\xef\xee", &font, false), "⎧⎪⎨⎪⎩");
        font.face_name = "ＭＳ Ｐゴシック".into();
        font.charset = 128;
        assert_eq!(gdi_text(b"\x87\x54\x87\x55", &font, false), "ⅠⅡ");
        assert_eq!(gdi_text(b"\x87", &font, false), "�");
        assert_eq!(gdi_text(b"\xf0\x40", &font, false), ansi(b"\xf0\x40", 128));
    }

    /// UTF-16 代理项合并水平与垂直前进量，下一字符不能复用低代理项的位置。
    #[test]
    fn surrogate_pair_has_one_advance() {
        let raw: Vec<u8> = "😀E".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut dx = vec![(5., 1.), (2., 3.), (7., 0.)];
        character_advances("😀E", &raw, 0, true, &mut dx);
        assert_eq!(dx, [(7., 4.), (7., 0.)]);
    }
}
