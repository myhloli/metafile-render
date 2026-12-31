//! EMF+ 可变载荷的有界游标，统一约束普通、压缩、相对坐标。
use crate::{limits::MAX_POINTS_PER_RECORD, reader::Reader, *};

/// 在任何几何运算进入光栅化前验证取值范围。
pub(super) fn finite(v: f64) -> Result<f64> {
    if v.abs() <= 1e12 {
        Ok(v)
    } else {
        Err(bad("EMF+ contains non-finite or excessive coordinates"))
    }
}
pub(super) struct Cursor<'a> {
    pub r: Reader<'a>,
    pub i: usize,
}
impl<'a> Cursor<'a> {
    /// 为完整对象或记录设立单调读取位置。
    pub fn new(r: Reader<'a>) -> Self {
        Self { r, i: 0 }
    }
    /// 消费有界字段，越界时保留绝对文件位置。
    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let bytes = self.r.bytes(self.i, n)?;
        self.i += n;
        Ok(bytes)
    }
    /// 消费余下的完整字节序列。
    pub fn rest(&mut self) -> Result<&'a [u8]> {
        self.take(self.r.len() - self.i)
    }
    /// 读取无符号字节。
    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    /// 读取小端 DWORD。
    pub fn u32(&mut self) -> Result<u32> {
        let v = self.r.u32(self.i)?;
        self.i += 4;
        Ok(v)
    }
    /// 读取有符号整数。
    pub fn i32(&mut self) -> Result<i32> {
        Ok(self.u32()? as i32)
    }
    /// 读取有限的单精度坐标并提升到双精度。
    pub fn float(&mut self) -> Result<f64> {
        finite(f32::from_bits(self.u32()?).into())
    }
    /// 校验记录内的计数上限。
    pub fn count(&mut self) -> Result<usize> {
        let n = self.u32()? as usize;
        if n > MAX_POINTS_PER_RECORD {
            return Err(limit("EMF+ count exceeds max_points_per_record"));
        }
        Ok(n)
    }
    /// 解码 7 位或 15 位二进制补码的相对位移。
    fn delta(&mut self) -> Result<f64> {
        let a = i32::from(self.u8()?);
        let value = if a & 128 != 0 {
            let n = ((a & 127) << 8) | i32::from(self.u8()?);
            if n & 16384 != 0 { n - 32768 } else { n }
        } else if a & 64 != 0 {
            a - 128
        } else {
            a
        };
        Ok(value.into())
    }
    /// 根据压缩标志读取短整型或浮点坐标对。
    pub fn point(&mut self, short: bool) -> Result<Point> {
        if short {
            let p = self.r.point16(self.i)?;
            self.i += 4;
            Ok(p)
        } else {
            Ok((self.float()?, self.float()?))
        }
    }
    /// 批量解码绝对点列或相对坐标，逐点约束累计值。
    pub fn points(&mut self, n: usize, flags: u32) -> Result<Vec<Point>> {
        if n > MAX_POINTS_PER_RECORD {
            return Err(limit("EMF+ point array exceeds max_points_per_record"));
        }
        if flags & 0x0800 == 0 {
            let short = flags & 0x4000 != 0;
            self.r.bytes(self.i, n * if short { 4 } else { 8 })?;
            return (0..n).map(|_| self.point(short)).collect();
        }
        let mut out = Vec::with_capacity(n.min(4096));
        let (mut x, mut y) = (0., 0.);
        for _ in 0..n {
            x = finite(x + self.delta()?)?;
            y = finite(y + self.delta()?)?;
            out.push((x, y));
        }
        Ok(out)
    }
    /// 使用左上角与有向长宽表示矩形。
    pub fn rect(&mut self, short: bool) -> Result<Rect> {
        let (x, y) = self.point(short)?;
        let (w, h) = self.point(short)?;
        Ok(Rect::new(x, y, finite(x + w)?, finite(y + h)?))
    }
    /// 读取六个世界变换系数。
    pub fn matrix(&mut self) -> Result<Matrix> {
        Ok(Matrix::new(
            self.float()?,
            self.float()?,
            self.float()?,
            self.float()?,
            self.float()?,
            self.float()?,
        ))
    }
    /// 强制验证图形库版本签名。
    pub fn version(&mut self) -> Result<()> {
        if self.u32()? >> 12 != 0xdbc01 {
            return Err(bad("invalid EMF+ graphics version signature"));
        }
        Ok(())
    }
    /// EMF+ 字符串要求 UTF-16 严格有效。
    pub fn text(&mut self, n: usize) -> Result<String> {
        if n > MAX_POINTS_PER_RECORD {
            return Err(limit("EMF+ text exceeds character budget"));
        }
        char::decode_utf16(
            self.take(n * 2)?
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes),
        )
        .collect::<std::result::Result<String, _>>()
        .map_err(|_| bad("invalid EMF+ UTF-16 text"))
    }
    /// 仅允许最后一个字的对齐填充。
    pub fn finish(&self) -> Result<()> {
        if self.r.len() - self.i > 3 {
            return Err(bad("unexpected trailing EMF+ record data"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 正负十五位相对坐标和截断的续字节都需按真实记录读取。
    #[test]
    fn relative_coordinates() {
        let mut c = Cursor::new(Reader::new(&[0x81, 0x2c, 0xfe, 0xd4, 0x80]));
        assert_eq!(c.delta().unwrap(), 300.);
        assert_eq!(c.delta().unwrap(), -300.);
        assert!(c.delta().is_err());
    }
}
