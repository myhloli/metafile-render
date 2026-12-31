//! 所有偏移以当前记录为界，异常报告原始文件中的绝对位置。
use crate::{MetafileSourceFormat, RecordLocation, Result, bad, limit, limits::MAX_RECORDS};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Reader<'a> {
    pub data: &'a [u8],
    pub base: usize,
}
/// 将小端定长数值读取统一到有界切片，避免未对齐访问。
macro_rules! read_le {
    ($name:ident,$t:ty,$size:expr) => {
        /// 从记录的相对偏移读取一个小端数值。
        pub fn $name(self, at: usize) -> Result<$t> {
            Ok(<$t>::from_le_bytes(
                self.bytes(at, $size)?
                    .try_into()
                    .expect("fixed field length"),
            ))
        }
    };
}
impl<'a> Reader<'a> {
    /// 以完整输入建立起始视图。
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, base: 0 }
    }
    /// 返回当前视图长度。
    pub fn len(self) -> usize {
        self.data.len()
    }
    /// 获取相对切片，拒绝整数溢出和记录越界。
    pub fn bytes(self, at: usize, n: usize) -> Result<&'a [u8]> {
        self.data.get(at..).and_then(|s| s.get(..n)).ok_or_else(|| {
            bad(format!(
                "metafile field exceeds record boundary: offset={}, size={n}",
                self.base.saturating_add(at)
            ))
        })
    }
    /// 创建有界子视图，保留原始文件偏移。
    pub fn sub(self, at: usize, n: usize) -> Result<Self> {
        Ok(Self {
            data: self.bytes(at, n)?,
            base: self.base + at,
        })
    }
    /// 从指定位置开始保留余下载荷。
    pub fn tail(self, at: usize) -> Result<Self> {
        self.sub(at, self.len().saturating_sub(at))
    }
    /// 读取单字节字段。
    pub fn u8(self, at: usize) -> Result<u8> {
        Ok(self.bytes(at, 1)?[0])
    }
    read_le!(i16, i16, 2);
    read_le!(u16, u16, 2);
    read_le!(i32, i32, 4);
    read_le!(u32, u32, 4);
    read_le!(f32, f32, 4);
    /// 将 DWORD 计数提升到平台索引类型后执行边界运算。
    pub fn size(self, at: usize) -> Result<usize> {
        Ok(self.u32(at)? as usize)
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Record<'a> {
    pub data: Reader<'a>,
    pub kind: u32,
    pub index: usize,
}
impl Record<'_> {
    /// 取得该图元的稳定来源，外部记录索引从一开始。
    pub fn location(self) -> RecordLocation {
        RecordLocation {
            record_type: Some(self.kind),
            record_index: Some(self.index),
            offset: Some(self.data.base),
        }
    }
}

/// 在头部声明的长度内流式解析。每条记录交给回调前检查最小长度、对齐及预算。
pub(crate) fn records<'a>(
    data: Reader<'a>,
    start: usize,
    source: MetafileSourceFormat,
    emit: impl FnMut(Record<'a>) -> Result<()>,
) -> Result<()> {
    records_with_limit(data, start, source, MAX_RECORDS, emit)
}

/// 允许只读调用者进一步收紧记录数，不放宽库自身的全局约束。
fn records_with_limit<'a>(
    data: Reader<'a>,
    start: usize,
    source: MetafileSourceFormat,
    max: usize,
    mut emit: impl FnMut(Record<'a>) -> Result<()>,
) -> Result<()> {
    let emf = source == MetafileSourceFormat::Emf;
    let (min, eof, name) = if emf { (8, 14, "EMF") } else { (6, 0, "WMF") };
    let mut at = start;
    let mut index = 0;
    while at < data.len() {
        if index >= max.min(MAX_RECORDS) {
            return Err(limit(format!(
                "{name} exceeds max_records={}",
                max.min(MAX_RECORDS)
            )));
        }
        let head = data.sub(at, min)?;
        let (kind, size) = if emf {
            (head.u32(0)?, head.size(4)?)
        } else {
            (u32::from(head.u16(4)?), head.size(0)? * 2)
        };
        index += 1;
        if size < min || size > data.len() - at || (emf && !size.is_multiple_of(4)) {
            return Err(bad(format!(
                "invalid {name} record size at offset={at}: {size}"
            )));
        }
        emit(Record {
            kind,
            index,
            data: data.sub(at, size)?,
        })?;
        if kind == eof {
            return Ok(());
        }
        at += size;
    }
    Err(bad(format!("{name} record stream does not contain EOF")))
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct PlusRecord<'a> {
    pub kind: u16,
    pub flags: u16,
    pub offset: usize,
    pub data: Reader<'a>,
}
/// 从 EMR_COMMENT 读取带真实签名的有界 EMF+ 数据，普通注释原样略过。
pub(crate) fn comments<'a>(
    record: Reader<'a>,
    mut emit: impl FnMut(PlusRecord<'a>) -> Result<()>,
) -> Result<()> {
    let c = record.sub(12, record.size(8)?)?;
    if c.len() < 4 || c.u32(0)? != 0x2b464d45 {
        return Ok(());
    }
    let mut at = 4;
    while at < c.len() {
        let h = c.sub(at, 12)?;
        let n = h.size(4)?;
        let size = h.size(8)?;
        if n < 12 || !n.is_multiple_of(4) || size > n - 12 || n - 12 - size > 3 {
            return Err(bad("invalid EMF+ record size"));
        }
        let entry = c.sub(at, n)?;
        emit(PlusRecord {
            kind: h.u16(0)?,
            flags: h.u16(2)?,
            offset: entry.base,
            data: entry.sub(12, size)?,
        })?;
        at += n;
    }
    Ok(())
}

/// 仅判断 WMF 和 EMF 的签名字节，损坏的记录仍需在实际读取时检查。
pub fn identify_metafile(data: &[u8]) -> Option<MetafileSourceFormat> {
    use MetafileSourceFormat::*;
    if data.starts_with(&[0xd7, 0xcd, 0xc6, 0x9a]) || matches!(data, [1 | 2, 0, 9, 0, ..]) {
        Some(Wmf)
    } else if data.starts_with(&[1, 0, 0, 0]) && data.get(40..44) == Some(b" EMF") {
        Some(Emf)
    } else {
        None
    }
}

/// 无需创建画布，按原顺序借用 WMF 里的 MFCOMMENT 负载。包括 EOF 在内的每条记录均计费。
/// 提取模式只检查容器与记录边界，外层 placeable 的绘图尺寸、校验和不参与元数据解码。
pub fn wmf_comments(data: &[u8], max_records: usize) -> Result<Vec<&[u8]>> {
    use crate::limits::MAX_METAFILE_BYTES;
    use crate::records::wmf;
    if data.len() > MAX_METAFILE_BYTES {
        return Err(limit(format!(
            "metafile exceeds max_metafile_bytes={MAX_METAFILE_BYTES}"
        )));
    }
    let header = Reader::new(data).tail(if data.starts_with(&[0xd7, 0xcd, 0xc6, 0x9a]) {
        22
    } else {
        0
    })?;
    if !matches!(header.data, [1 | 2, 0, 9, 0, ..]) {
        return Err(bad("missing standard WMF header"));
    }
    let end = header
        .size(6)?
        .checked_mul(2)
        .ok_or_else(|| bad("invalid WMF length"))?;
    let mut result = vec![];
    records_with_limit(
        header.sub(0, end)?,
        18,
        MetafileSourceFormat::Wmf,
        max_records,
        |rec| {
            let row = rec.data;
            if rec.kind == wmf::ESCAPE {
                let body = row.bytes(10, usize::from(row.u16(8)?))?;
                if row.u16(6)? == 15 {
                    result.push(body)
                }
            } else if rec.kind == wmf::EOF && row.base + row.len() != header.base + end {
                return Err(bad("WMF contains records after EOF"));
            }
            Ok(())
        },
    )?;
    if header.tail(end)?.data.iter().any(|&v| v != 0) {
        return Err(bad("WMF contains data after declared end"));
    }
    Ok(result)
}

#[cfg(test)]
mod comment_tests {
    use super::*;
    /// 验证未绘图读取、奇数长度、末尾零填充和比绘图更严格的记录上限。
    #[test]
    fn bounded_comment() {
        let mut bytes = vec![
            1, 0, 9, 0, 0, 3, 19, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 38, 6, 15, 0, 3, 0,
            1, 2, 3, 0, 3, 0, 0, 0, 0, 0, 0,
        ];
        assert_eq!(identify_metafile(&bytes), Some(MetafileSourceFormat::Wmf));
        assert_eq!(wmf_comments(&bytes, 2).unwrap(), vec![&[1, 2, 3][..]]);
        assert!(matches!(
            wmf_comments(&bytes, 1),
            Err(crate::ResourceLimit(_))
        ));
        bytes[38] = 7;
        assert!(wmf_comments(&bytes, 2).is_err());
        bytes[38] = 0;
        bytes[26] = 5;
        assert!(wmf_comments(&bytes, 2).is_err());
        for n in 0..38 {
            assert!(wmf_comments(&bytes[..n], 2).is_err());
        }
    }
}
