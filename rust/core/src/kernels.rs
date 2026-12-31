//! 原版点列和整块通道运算的独立 Rust 接口。
use crate::Point;
pub type Matrix = (f64, f64, f64, f64, f64, f64);
pub type MappedPoints = (Vec<Point>, Option<Point>);

const MAX_POINTS: usize = crate::limits::MAX_POINTS_PER_RECORD;
const MAX_COORDINATE: f64 = 1e12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointError {
    Count,
    Boundary,
    Matrix,
    Coordinate,
    Allocation,
}

/// 校验完整输入范围后批量解码并变换，保留最后一个未变换的逻辑坐标。
pub fn decode_transform_impl(
    data: &[u8],
    offset: usize,
    count: usize,
    compact: bool,
    matrix: Matrix,
) -> Result<MappedPoints, PointError> {
    if count > MAX_POINTS {
        return Err(PointError::Count);
    }
    let stride = if compact { 4 } else { 8 };
    let size = count.checked_mul(stride).ok_or(PointError::Boundary)?;
    let end = offset.checked_add(size).ok_or(PointError::Boundary)?;
    let bytes = data.get(offset..end).ok_or(PointError::Boundary)?;
    if count == 0 {
        // 与空 Python 点列一致：未消费任何点时不提前校验矩阵。
        return Ok((Vec::new(), None));
    }
    let (a, b, c, d, e, f) = matrix;
    if [a, b, c, d, e, f]
        .iter()
        .any(|value| !value.is_finite() || value.abs() > MAX_COORDINATE)
    {
        return Err(PointError::Matrix);
    }
    let mut mapped = Vec::new();
    mapped
        .try_reserve_exact(count)
        .map_err(|_| PointError::Allocation)?;
    let mut last = None;
    for item in bytes.chunks_exact(stride) {
        let (x, y) = if compact {
            (
                i16::from_le_bytes([item[0], item[1]]) as f64,
                i16::from_le_bytes([item[2], item[3]]) as f64,
            )
        } else {
            (
                i32::from_le_bytes([item[0], item[1], item[2], item[3]]) as f64,
                i32::from_le_bytes([item[4], item[5], item[6], item[7]]) as f64,
            )
        };
        // 保持 Python 的乘法与加法顺序；不用 mul_add 或近似数学选项。
        let mapped_x = (a * x + c * y) + e;
        let mapped_y = (b * x + d * y) + f;
        if !mapped_x.is_finite()
            || !mapped_y.is_finite()
            || mapped_x.abs() > MAX_COORDINATE
            || mapped_y.abs() > MAX_COORDINATE
        {
            return Err(PointError::Coordinate);
        }
        mapped.push((mapped_x, mapped_y));
        last = Some((x, y));
    }
    Ok((mapped, last))
}

#[derive(Clone, Copy)]
pub enum Operation {
    Xor,
    And,
    Or,
    NotOr,
    AndNotSource,
    NotSource,
    SourceAndNotDestination,
    NotAnd,
    NotXor,
    DestinationOrNotSource,
    SourceOrNotDestination,
    Invert,
    Black,
    White,
}

impl Operation {
    /// 保持 Python 私有接口对未知操作按白色填充的既有行为。
    pub fn parse(value: &str) -> Self {
        match value {
            "xor" => Self::Xor,
            "and" => Self::And,
            "or" => Self::Or,
            "not_or" => Self::NotOr,
            "and_not_source" => Self::AndNotSource,
            "not_source" => Self::NotSource,
            "source_and_not_destination" => Self::SourceAndNotDestination,
            "not_and" => Self::NotAnd,
            "not_xor" => Self::NotXor,
            "destination_or_not_source" => Self::DestinationOrNotSource,
            "source_or_not_destination" => Self::SourceOrNotDestination,
            "invert" => Self::Invert,
            "black" => Self::Black,
            _ => Self::White,
        }
    }

    /// 二元运算延续 zip 的最短长度，一元与填充分别使用原来的输入长度。
    pub fn output_size(self, destination: &[u8], source: &[u8]) -> usize {
        match self {
            Self::NotSource => source.len(),
            Self::Invert | Self::Black | Self::White => destination.len(),
            _ => destination.len().min(source.len()),
        }
    }
}

/// 在已分配且尚未暴露的输出区间执行精确 u8 逻辑运算。
pub fn fill_bytes(output: &mut [u8], destination: &[u8], source: &[u8], operation: Operation) {
    match operation {
        Operation::NotSource => {
            for (out, value) in output.iter_mut().zip(source) {
                *out = !value;
            }
        }
        Operation::Invert => {
            for (out, value) in output.iter_mut().zip(destination) {
                *out = !value;
            }
        }
        Operation::Black => output.fill(0),
        Operation::White => output.fill(255),
        _ => {
            for ((out, left), right) in output.iter_mut().zip(destination).zip(source) {
                *out = match operation {
                    Operation::Xor => left ^ right,
                    Operation::And => left & right,
                    Operation::Or => left | right,
                    Operation::NotOr => !(left | right),
                    Operation::AndNotSource => left & !right,
                    Operation::SourceAndNotDestination => right & !left,
                    Operation::NotAnd => !(left & right),
                    Operation::NotXor => !(left ^ right),
                    Operation::DestinationOrNotSource => left | !right,
                    Operation::SourceOrNotDestination => right | !left,
                    _ => unreachable!("unary and fill operations are handled above"),
                };
            }
        }
    }
}
