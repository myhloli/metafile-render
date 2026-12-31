//! 在目标像素坐标下按平坦度细分三次曲线，再按实际长度切分虚线。
use crate::{limits::MAX_FLATTENED_POINTS, *};

#[derive(Default)]
pub(super) struct Budget(usize);

impl Budget {
    /// 在追加点前同时限制曲线展开、布尔操作和描边生成的总规模。
    pub(super) fn charge(&mut self, n: usize) -> Result<()> {
        self.0 = self.0.saturating_add(n);
        if self.0 > MAX_FLATTENED_POINTS {
            Err(limit(format!(
                "metafile exceeds max_flattened_points={MAX_FLATTENED_POINTS}"
            )))
        } else {
            Ok(())
        }
    }
}

pub(super) type Subpath = (Vec<Point>, bool);

/// 对退化的弦取点距，其他情况取控制点到直线的垂直距离。
fn distance(p: Point, a: Point, b: Point) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let n = dx.hypot(dy);
    if n <= 1e-12 {
        (p.0 - a.0).hypot(p.1 - a.1)
    } else {
        (dy * p.0 - dx * p.1 + b.0 * a.1 - b.1 * a.0).abs() / n
    }
}

/// 通过 de Casteljau 二分平滑曲线，最多 12 层，误差为四分之一像素。
fn cubic(
    out: &mut Vec<Point>,
    [a, b, c, d]: [Point; 4],
    depth: u8,
    budget: &mut Budget,
) -> Result<()> {
    if depth >= 12 || distance(b, a, d).max(distance(c, a, d)) <= 0.25 {
        budget.charge(1)?;
        out.push(d);
        return Ok(());
    }
    let mid = |a: Point, b: Point| ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5);
    let (ab, bc, cd) = (mid(a, b), mid(b, c), mid(c, d));
    let (abc, bcd) = (mid(ab, bc), mid(bc, cd));
    let center = mid(abc, bcd);
    cubic(out, [a, ab, abc, center], depth + 1, budget)?;
    cubic(out, [center, bcd, cd, d], depth + 1, budget)
}

/// 将连续子路径转换为顶点和闭合标志，区分闭合描边与开放端帽。
pub(super) fn flatten(path: &Path, m: Matrix, budget: &mut Budget) -> Result<Vec<Subpath>> {
    let mut result = Vec::new();
    let mut pts = Vec::new();
    let mut closed = false;
    let mut current = None;
    for segment in &path.segments {
        match *segment {
            Segment::Move(v) | Segment::Line(v) => {
                if matches!(segment, Segment::Move(_)) {
                    if !pts.is_empty() {
                        result.push((std::mem::take(&mut pts), closed));
                    }
                    closed = false;
                }
                budget.charge(1)?;
                let v = m.apply(v);
                pts.push(v);
                current = Some(v);
            }
            Segment::Close => {
                closed = true;
                if pts.first() != pts.last() {
                    budget.charge(1)?;
                    pts.push(pts[0]);
                }
            }
            Segment::Cubic([b, c, d]) => {
                if let Some(a) = current {
                    let d = m.apply(d);
                    cubic(&mut pts, [a, m.apply(b), m.apply(c), d], 0, budget)?;
                    current = Some(d);
                }
            }
        }
    }
    if !pts.is_empty() {
        result.push((pts, closed));
    }
    Ok(result)
}

/// 让虚线的相位跨顶点连续，首尾两段落在同一闭合点时合并。
pub(super) fn dash(
    pts: &[Point],
    closed: bool,
    pattern: &[f64],
    budget: &mut Budget,
) -> Result<Vec<Vec<Point>>> {
    let mut parts = Vec::new();
    let mut visible = Vec::new();
    let (mut index, mut remain, mut on) = (0, pattern[0], true);
    for pair in pts.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = dx.hypot(dy);
        if len <= 1e-9 {
            continue;
        }
        let position = |s: f64| (a.0 + dx * s / len, a.1 + dy * s / len);
        let mut used = 0.;
        while used < len {
            let step = remain.min(len - used);
            if used + step <= used || !len.is_finite() {
                return Err(limit("stroke coordinate exceeds Clipper range"));
            }
            if on {
                let start = position(used);
                if visible.last() != Some(&start) {
                    budget.charge(1)?;
                    visible.push(start);
                }
                budget.charge(1)?;
                visible.push(position(used + step));
            }
            used += step;
            remain -= step;
            if remain <= 1e-9 {
                if !visible.is_empty() {
                    parts.push(std::mem::take(&mut visible));
                }
                index = (index + 1) % pattern.len();
                remain = pattern[index];
                on = !on;
            }
        }
    }
    if !visible.is_empty() {
        parts.push(visible);
    }
    if closed
        && parts.len() > 1
        && parts[0].first() == pts.first()
        && parts.last().and_then(|v| v.last()) == pts.last()
    {
        let mut tail = parts.pop().unwrap();
        tail.pop();
        tail.append(&mut parts[0]);
        parts[0] = tail;
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 即使两个端点重合，也要按控制点细分闭合曲线，超额时停止追加。
    #[test]
    fn closed_loop_and_point_limit() {
        let mut p = Path::default();
        p.move_to((0., 0.));
        p.cubic_to((0., 12.), (12., 0.), (0., 0.));
        p.close();
        let mut budget = Budget::default();
        let shapes = flatten(&p, Matrix::IDENTITY, &mut budget).unwrap();
        assert_eq!(shapes.len(), 1);
        let (points, closed) = &shapes[0];
        assert!(*closed && points.len() > 4);
        assert_eq!(points.first(), points.last());
        assert_eq!(budget.0, points.len());
        budget.0 = MAX_FLATTENED_POINTS - 1;
        assert!(matches!(
            flatten(&p, Matrix::IDENTITY, &mut budget),
            Err(ResourceLimit(_))
        ));
    }

    /// 顶点两侧共享同一虚线相位。
    #[test]
    fn dash_continuity() {
        let pts = [(0., 0.), (2., 0.), (2., 5.)];
        let pieces = dash(&pts, false, &[3., 2.], &mut Budget::default()).unwrap();
        assert_eq!(
            pieces,
            vec![vec![(0., 0.), (2., 0.), (2., 1.)], vec![(2., 3.), (2., 5.)]]
        );
    }
}
