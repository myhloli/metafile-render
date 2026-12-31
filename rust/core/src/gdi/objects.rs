use super::*;

#[derive(Debug, Clone)]
pub(super) enum Object {
    Pen(Pen),
    Brush(Brush),
    Font(Font),
    Palette,
}

/// 按 StockObject 索引还原内建画笔、灰阶画刷和固定宽度字体。
fn stock(id: u32) -> Option<Object> {
    match id {
        0..=4 | 18 => {
            let v = match id {
                1 => 192,
                2 => 128,
                3 => 64,
                4 => 0,
                _ => 255,
            };
            Some(Object::Brush(Brush {
                color: Color::rgb(v, v, v),
                ..Default::default()
            }))
        }
        5 | 6 => Some(Object::Brush(Brush::null())),
        7..=9 | 19 => Some(Object::Pen(Pen {
            color: if id == 7 { WHITE } else { BLACK },
            null: id == 9,
            ..Default::default()
        })),
        10..=17 => Some(Object::Font(Font {
            face_name: if matches!(id, 10 | 11 | 16) {
                "Courier New"
            } else {
                "Arial"
            }
            .into(),
            ..Default::default()
        })),
        _ => None,
    }
}
/// 按 LOGFONT 代码页解码多字节字符，不将非法序列视为 UTF-8。
pub(super) fn ansi(raw: &[u8], charset: u8) -> String {
    if charset == 128 {
        return shift_jis(raw);
    }
    if charset == 255 {
        // IBM 437 的扩展字符区，ASCII 控制码沿用文本语义。
        const HIGH: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■ ";
        let table = HIGH.chars().collect::<Vec<_>>();
        return raw
            .iter()
            .map(|&c| {
                if c < 128 {
                    char::from(c)
                } else {
                    table[(c - 128) as usize]
                }
            })
            .collect();
    }
    ansi_codec(charset)
        .decode_without_bom_handling(raw)
        .0
        .into_owned()
}
/// 字符串解码和逐字定位必须按同一代码页识别边界，日文文本另行保留原库的 JIS 替换规则。
pub(super) fn ansi_codec(charset: u8) -> &'static encoding_rs::Encoding {
    use encoding_rs::*;
    match charset {
        128 => SHIFT_JIS,
        129 => EUC_KR,
        134 => GB18030,
        136 => BIG5,
        161 => WINDOWS_1253,
        162 => WINDOWS_1254,
        163 => WINDOWS_1258,
        177 => WINDOWS_1255,
        178 => WINDOWS_1256,
        186 => WINDOWS_1257,
        204 => WINDOWS_1251,
        222 => WINDOWS_874,
        238 => WINDOWS_1250,
        _ => WINDOWS_1252,
    }
}
/// 解码定长 UTF-16LE 字段，替换单独的代理码位。
pub(super) fn utf16(raw: &[u8]) -> String {
    char::decode_utf16(
        raw.as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes),
    )
    .map(|v| v.unwrap_or(char::REPLACEMENT_CHARACTER))
    .collect()
}
/// 统一解码 16 位与 32 位 LOGFONT，空字体名采用默认字体。
pub(super) fn font(r: Reader<'_>, wide: bool) -> Result<Font> {
    let (text, flags) = if wide {
        (utf16(r.bytes(40, 64)?), 32)
    } else {
        if r.len() < 18 {
            return Err(bad("WMF LOGFONT is truncated"));
        }
        (ansi(r.bytes(18, 32.min(r.len() - 18))?, r.u8(13)?), 10)
    };
    let face = text.split('\0').next().unwrap_or_default().trim();
    let number = |n: usize| {
        if wide {
            r.i32(12 + n * 4)
        } else {
            r.i16(n * 2).map(i32::from)
        }
    };
    Ok(Font {
        face_name: if face.is_empty() { "Arial" } else { face }.into(),
        height: number(0)?.into(),
        width: number(1)?.into(),
        escapement: number(2)?.into(),
        orientation: number(3)?.into(),
        weight: number(4)?,
        italic: r.u8(flags)? != 0,
        underline: r.u8(flags + 1)? != 0,
        strikeout: r.u8(flags + 2)? != 0,
        charset: r.u8(flags + 3)?,
    })
}

impl Player {
    /// WMF 分配最小可用槽，删除后通过小顶堆复用，避免对大对象表重复扫描。
    pub(super) fn wmf_create(&mut self, obj: Object) -> Result<()> {
        if let Some(Reverse(slot)) = self.free.pop() {
            self.wmf_objects[slot] = Some(obj);
        } else {
            if self.wmf_objects.len() >= MAX_OBJECTS {
                return Err(limit(format!(
                    "WMF object table exceeds max_objects={MAX_OBJECTS}"
                )));
            }
            self.wmf_objects.push(Some(obj));
        }
        Ok(())
    }
    /// 仅当对象曾存在时回收一次，重复删除不产生重复空槽。
    pub(super) fn wmf_delete(&mut self, handle: usize) {
        if self
            .wmf_objects
            .get_mut(handle)
            .and_then(Option::take)
            .is_some()
        {
            self.free.push(Reverse(handle));
        }
    }
    /// 选择指定文件类型的对象，不存在的槽保留原有设备状态并上报。
    pub(super) fn select(&mut self, handle: u32, wmf: bool) {
        let (mask, name) = if wmf {
            (0x8000, "WMF")
        } else {
            (0x80000000, "EMF")
        };
        let builtin = handle & mask != 0;
        let obj = if builtin {
            stock(handle & !mask)
        } else if wmf {
            self.wmf_objects.get(handle as usize).and_then(Clone::clone)
        } else {
            self.emf_objects.get(&handle).cloned()
        };
        match obj {
            Some(Object::Pen(p)) => self.state.pen = p,
            Some(Object::Brush(b)) => self.state.brush = b,
            Some(Object::Font(f)) => self.state.font = f,
            Some(Object::Palette) => {}
            None if builtin => self.ctx.warn(
                "unknown_stock_object",
                format!("unknown {name} stock object: {handle:#x}"),
            ),
            None => self.ctx.warn(
                "missing_object",
                format!("{name} object handle does not exist: {handle}"),
            ),
        }
    }
    /// 校验 EMF 对象编号以及画笔虚线数组和模式位图偏移。
    pub(super) fn emf_create(&mut self, kind: u32, r: Reader<'_>) -> Result<()> {
        use records::emf::*;
        let id = r.u32(8)?;
        if id == 0 || id as usize > MAX_OBJECTS {
            return Err(limit(format!(
                "invalid or excessive EMF object handle: {id}"
            )));
        }
        let obj = match kind {
            CREATEPEN => Object::Pen(Pen::gdi(r.u32(12)?, r.i32(16)?.into(), r.u32(24)?, false)),
            CREATEBRUSHINDIRECT => {
                Object::Brush(Brush::gdi(r.u32(12)?, r.u32(16)?, r.u32(20)?, None))
            }
            EXTCREATEFONTINDIRECTW => Object::Font(font(r, true)?),
            CREATEDIBPATTERNBRUSHPT => {
                let (bmi, bits) = (r.size(20)?, r.size(28)?);
                let mut pattern = vec![];
                if bmi + bits <= MAX_EMBEDDED_BITMAP_BYTES {
                    pattern.extend_from_slice(r.bytes(r.size(16)?, bmi)?);
                    pattern.extend_from_slice(r.bytes(r.size(24)?, bits)?);
                }
                if r.u32(12)? != 0
                    || bmi != 48
                    || bits != 32
                    || BrushTile::from_dib(&pattern).is_none()
                {
                    self.ctx.warn(
                        "pattern_brush_approximation",
                        "DIB pattern brush will use a solid-color approximation",
                    );
                    // 非 RGB 表和断开的头部无法作为连续的两色图案解释。
                    if BrushTile::from_dib(&pattern).is_some() {
                        pattern.clear();
                    }
                }
                Object::Brush(Brush {
                    kind: "pattern",
                    pattern: Some(pattern.into()),
                    ..Default::default()
                })
            }
            EXTCREATEPEN => {
                let mut p = Pen::gdi(r.u32(28)?, r.u32(32)?.into(), r.u32(40)?, true);
                let n = r.size(48)?;
                if n > 0 && n <= r.tail(52)?.len() / 4 {
                    p.dashes = (0..n)
                        .map(|i| r.u32(52 + i * 4).map(|v| f64::from(v.max(1))))
                        .collect::<Result<_>>()?;
                }
                Object::Pen(p)
            }
            _ => return Err(bad("invalid EMF object record")),
        };
        self.emf_objects.insert(id, obj);
        Ok(())
    }
}

/// Shift-JIS 只接受 JIS X 0208 范围，不把 Windows-31J 厂商扩展或用户造字视为有效字符。
fn shift_jis(raw: &[u8]) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pos = 0;
    while let Some(&lead) = raw.get(pos) {
        pos += 1;
        match lead {
            0..=0x7f => out.push(char::from(lead)),
            0xa1..=0xdf => out.push(
                char::from_u32(0xff61 + u32::from(lead - 0xa1)).expect("half-width katakana"),
            ),
            0x81..=0x84 | 0x88..=0x9f | 0xe0..=0xea if pos < raw.len() => {
                let code = u16::from_be_bytes([lead, raw[pos]]);
                let decoded = match code {
                    0x8160 => Some('〜'),
                    0x8161 => Some('‖'),
                    0x817c => Some('−'),
                    0x8191 => Some('¢'),
                    0x8192 => Some('£'),
                    0x81ca => Some('¬'),
                    _ => encoding_rs::SHIFT_JIS
                        .decode_without_bom_handling_and_without_replacement(&raw[pos - 1..=pos])
                        .and_then(|s| s.chars().next()),
                };
                if let Some(c) = decoded {
                    out.push(c);
                    pos += 1;
                } else {
                    out.push(char::REPLACEMENT_CHARACTER);
                }
            }
            _ => out.push(char::REPLACEMENT_CHARACTER),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    /// 对照冻结环境 shift_jis 的替换模式，穷举全部双字节序列。
    #[test]
    fn shift_jis_pairs() {
        let mut hash = Sha256::new();
        for n in 0..=u16::MAX {
            let decoded = shift_jis(&n.to_be_bytes());
            hash.update([decoded.len() as u8]);
            hash.update(decoded);
        }
        assert_eq!(
            hex::encode(hash.finalize()),
            "39f7e516dc6f8f38c82a9f4eb1dc64f9f44036e6fa09cf1943f9907fb1f22dcb"
        );
    }

    /// 槽位声明仅用于预分配，插入、重复删除与满表复用按最小槽位执行。
    #[test]
    fn object_slots() {
        let header = Header {
            source_format: MetafileSourceFormat::Wmf,
            record_start: 18,
            record_end: 18,
            bounds: None,
            pixel_size: None,
            emfplus_mode: EmfPlusMode::None,
            device_pixels_per_mm: (1., 1.),
            wmf_object_count: 1,
        };
        let mut p = Player::new(header);
        for _ in 0..MAX_OBJECTS {
            p.wmf_create(Object::Brush(Brush::default())).unwrap();
        }
        assert!(matches!(
            p.wmf_create(Object::Pen(Pen::default())),
            Err(ResourceLimit(_))
        ));
        for slot in [16, 8, 3, 9, 8, 3, 0, 0, usize::MAX] {
            p.wmf_delete(slot);
        }
        for slot in [0, 3, 8, 9, 16] {
            p.wmf_create(Object::Pen(Pen::default())).unwrap();
            assert!(matches!(p.wmf_objects[slot], Some(Object::Pen(_))));
        }
        assert!(p.free.is_empty());
        assert_eq!(p.wmf_objects.len(), MAX_OBJECTS);
    }
}
