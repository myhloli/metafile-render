use super::*;
use records::emf::*;

/// 从起点和有向跨度构造位图区域，用于保留上下翻转等原始变换。
fn rectangle((x, y): Point, (w, h): Point) -> Rect {
    Rect::new(x, y, x + w, y + h)
}

impl Player {
    /// 将源图和目标四角固化，使用当前的拉伸方式和裁剪栈。
    fn dib(
        &mut self,
        image: ImagePayload,
        src: Rect,
        dest: Rect,
        rop: u32,
        alpha: u8,
    ) -> Result<()> {
        let mut destination = dest.corners();
        self.points(&mut destination)?;
        let cmd = DrawImageCommand {
            image,
            destination,
            source: Some(src),
            rop,
            stretch_mode: self.state.stretch_mode,
            constant_alpha: alpha,
        };
        self.ctx.emit(Drawing::Image(cmd), self.state.clip.clone())
    }
    /// 读取不同 EMF 位图操作中的偏移和像素数据，分配前完成声明范围检查。
    pub(super) fn emf_bitmap(&mut self, kind: u32, r: Reader<'_>) -> Result<()> {
        let (dest, src, off, rop) = match kind {
            STRETCHDIBITS | SETDIBITSTODEVICE => {
                let stretch = kind == STRETCHDIBITS;
                (
                    rectangle(r.point32(24)?, r.point32(if stretch { 72 } else { 40 })?),
                    rectangle(r.point32(32)?, r.point32(40)?),
                    48,
                    if stretch { r.u32(68)? } else { 0x00cc0020 },
                )
            }
            _ => {
                let with_size = kind == ALPHABLEND || (kind == STRETCHBLT && r.len() >= 108);
                (
                    rectangle(r.point32(24)?, r.point32(32)?),
                    rectangle(r.point32(44)?, r.point32(if with_size { 100 } else { 32 })?),
                    84,
                    if kind == ALPHABLEND {
                        0x00cc0020
                    } else {
                        r.u32(40)?
                    },
                )
            }
        };
        let (nh, nb) = (r.size(off + 4)?, r.size(off + 12)?);
        if nh == 0 || nb == 0 {
            self.ctx.warn(
                "empty_dib",
                "bitmap record does not contain a DIB header and pixel payload",
            );
            return Ok(());
        }
        if !matches!(
            rop,
            0x00cc0020
                | 0x008800c6
                | 0x00ee0086
                | 0x00660046
                | 0x00550009
                | 0x00000042
                | 0x00ff0062
        ) {
            self.ctx.warn(
                "unsupported_rop3",
                format!("unsupported ROP3 will use source-over approximation: {rop:#x}"),
            );
        }
        if nh + nb > MAX_EMBEDDED_BITMAP_BYTES {
            return Err(limit(format!(
                "embedded bitmap exceeds max_embedded_bitmap_bytes={MAX_EMBEDDED_BITMAP_BYTES}"
            )));
        }
        let header = r.bytes(r.size(off)?, nh)?;
        let bits = r.bytes(r.size(off + 8)?, nb)?;
        let (alpha, use_source_alpha) = if kind == ALPHABLEND {
            (r.u8(42)?, r.u8(43)? & 1 != 0)
        } else {
            (255, false)
        };
        self.dib(
            ImagePayload::Dib {
                header: Arc::from(header),
                bits: Arc::from(bits),
                use_source_alpha,
            },
            src,
            dest,
            rop,
            alpha,
        )
    }
    /// 解码 WMF 的连续 DIB，考虑调色板长度和额外的位掩码。
    pub(super) fn wmf_dib(&mut self, r: Reader<'_>) -> Result<()> {
        if r.len() < 22 {
            return Err(bad("WMF StretchDIB record is truncated"));
        }
        let src = rectangle(r.yx(10)?, r.yx(6)?);
        let dest = rectangle(r.yx(18)?, r.yx(14)?);
        let dib = r.tail(22)?;
        if dib.len() < 12 {
            return Err(bad("WMF StretchDIB payload does not contain a DIB header"));
        }
        let size = dib.size(0)?;
        if size < 12 || size > dib.len() {
            return Err(bad(format!("invalid WMF DIB header size: {size}")));
        }
        let palette = |bpp: u16| if bpp <= 8 { 1usize << bpp } else { 0 };
        let at = if size == 12 {
            size + palette(dib.u16(10)?) * 3
        } else if size < 40 {
            size
        } else {
            let colors = dib.size(32)?;
            let n = if colors == 0 {
                palette(dib.u16(14)?)
            } else {
                colors
            };
            let extra = match (size, dib.u32(16)?) {
                (40, 3) => 12,
                (40, 6) => 16,
                _ => 0,
            };
            size + extra + n * 4
        };
        if at > dib.len() {
            return Err(bad("WMF DIB pixel offset exceeds record boundary"));
        }
        self.dib(
            ImagePayload::Dib {
                header: Arc::from(dib.bytes(0, at)?),
                bits: Arc::from(dib.tail(at)?.data),
                use_source_alpha: false,
            },
            src,
            dest,
            r.u32(0)?,
            255,
        )
    }
}
