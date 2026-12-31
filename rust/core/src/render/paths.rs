//! 使用 Clipper 6 的纯 Rust 实现解析复合路径、线帽与裁剪。
use super::{Session, composite::*, flatten::*, scan::Mask};
use crate::*;
use image::RgbaImage;
use solidmesh_clipper::clipper6 as cl;
use std::sync::Arc;

const Q: f64 = 256.;
const MAX: f64 = (1u64 << 61) as f64 / Q;

/// 量化到 1/256 像素，消除相邻重复点并避免坐标乘法溢出。
fn quantize(points: &[Point], closed: bool, stroke: bool) -> Result<cl::Path> {
    let mut result = Vec::with_capacity(points.len());
    for &(x, y) in points {
        if !(x.abs() <= MAX && y.abs() <= MAX) {
            return Err(limit(if stroke {
                "stroke coordinate exceeds Clipper range"
            } else {
                "flattened path coordinate exceeds Clipper range"
            }));
        }
        let p = cl::IntPoint::new(
            (x * Q).round_ties_even() as i64,
            (y * Q).round_ties_even() as i64,
        );
        if result.last() != Some(&p) {
            result.push(p);
        }
    }
    if closed && result.len() > 1 && result.first() == result.last() {
        result.pop();
    }
    Ok(result)
}

/// 按奇偶或非零环绕规则求并集，依树的深度优先顺序覆盖孔洞。
fn fill(mask: &mut Mask, subpaths: &[Subpath], rule: &str, budget: &mut Budget) -> Result<()> {
    let mut paths = Vec::new();
    for (pts, _) in subpaths {
        let p = quantize(pts, true, false)?;
        if p.len() >= 3 {
            paths.push(p);
        }
    }
    if paths.is_empty() {
        return Ok(());
    }
    let rule = if rule == "evenodd" {
        cl::PolyFillType::EvenOdd
    } else {
        cl::PolyFillType::NonZero
    };
    let mut c = cl::Clipper::new();
    let mut tree = cl::PolyTree::new();
    if !c
        .add_paths(&paths, cl::PolyType::Subject, true)
        .unwrap_or(false)
        || !c
            .execute_tree(cl::ClipType::Union, &mut tree, rule, rule)
            .unwrap_or(false)
    {
        return Err(bad("compound path cannot be resolved"));
    }
    let mut node = tree.get_first();
    while let Some(i) = node {
        let ring = tree.contour(i);
        budget.charge(ring.len())?;
        mask.polygon(ring, if tree.is_hole(i) { 0 } else { 255 });
        node = tree.get_next(i);
    }
    Ok(())
}

struct Stroke {
    width: f64,
    join: cl::JoinType,
    end: cl::EndType,
    miter: f64,
}
impl Stroke {
    /// 每段独立扩边，外环先于孔洞绘制，避免一条线的孔擦除另一条线。
    fn paint(
        &self,
        pts: &[Point],
        closed: bool,
        dst: &mut Mask,
        temp: &mut Mask,
        budget: &mut Budget,
    ) -> Result<()> {
        let points = quantize(pts, closed, true)?;
        if points.len() < if closed { 3 } else { 2 } {
            return Ok(());
        }
        let mut op = cl::ClipperOffset::new(self.miter.max(1.), Q * 0.1);
        op.add_path(
            &points,
            self.join,
            if closed {
                cl::EndType::ClosedLine
            } else {
                self.end
            },
        );
        let mut rings = Vec::new();
        op.execute(&mut rings, self.width * Q * 0.5)
            .map_err(|_| bad("stroke path cannot be widened"))?;
        rings.sort_by_cached_key(|r| std::cmp::Reverse(cl::area(r).abs().to_bits()));
        for ring in rings {
            budget.charge(ring.len())?;
            temp.polygon(&ring, if cl::orientation(&ring) { 255 } else { 0 });
        }
        temp.drain_into(dst);
        Ok(())
    }
}

/// 逻辑画笔按视窗缩放，设备画笔仅应用抗锯齿采样倍数。
fn stroke(
    mask: &mut Mask,
    paths: &[Subpath],
    cmd: &DrawPathCommand,
    m: Matrix,
    scale: u32,
    budget: &mut Budget,
) -> Result<()> {
    let p = &cmd.pen;
    let unit = if p.cosmetic {
        scale as f64
    } else {
        (m.a.abs() + m.d.abs()) * 0.5
    };
    let spec = Stroke {
        width: (p.width * unit.max(1e-9)).clamp(1., mask.width.max(mask.height) as f64 * 2.),
        join: match p.join {
            "bevel" => cl::JoinType::Square,
            "miter" => cl::JoinType::Miter,
            _ => cl::JoinType::Round,
        },
        end: match p.cap {
            "square" => cl::EndType::OpenSquare,
            "flat" => cl::EndType::OpenButt,
            _ => cl::EndType::OpenRound,
        },
        miter: cmd.miter_limit,
    };
    let dashes = p
        .dashes
        .iter()
        .map(|v| (*v * unit).max(0.5))
        .collect::<Vec<_>>();
    let mut temp = Mask::new((mask.width as u32, mask.height as u32));
    for (pts, closed) in paths {
        if dashes.is_empty() {
            spec.paint(pts, *closed, mask, &mut temp, budget)?;
        } else {
            for segment in dash(pts, *closed, &dashes, budget)? {
                spec.paint(&segment, false, mask, &mut temp, budget)?;
            }
        }
    }
    Ok(())
}

/// 计算 8 像素间隔的水平、竖直及斜线图案。
fn hatch(hatch: u32, x: usize, y: usize, height: usize) -> bool {
    (matches!(hatch, 0 | 4 | 5) && y.is_multiple_of(8))
        || (matches!(hatch, 1 | 4 | 5) && x.is_multiple_of(8))
        || (matches!(hatch, 2 | 4) && (x + height - y).is_multiple_of(8))
        || (matches!(hatch, 3 | 5) && (x + y).is_multiple_of(8))
}

impl Session {
    /// 对相同栈复用二值裁剪，完全不透明时省略逐像素判定。
    pub(super) fn clip(
        &mut self,
        stack: &ClipStack,
        m: Matrix,
        size: (u32, u32),
    ) -> Result<Option<Arc<[u8]>>> {
        if stack.is_empty() {
            return Ok(None);
        }
        if let Some((old, om, os, value)) = &self.last_clip
            && os == &size
            && *om == m
            && (Arc::ptr_eq(old, stack) || old == stack)
        {
            return Ok(value.clone());
        }
        let mut current = vec![255; (size.0 * size.1) as usize];
        for op in stack.iter() {
            let mut incoming = Mask::new(size);
            let paths = flatten(&op.path, m, &mut self.budget)?;
            fill(&mut incoming, &paths, op.fill_rule, &mut self.budget)?;
            if op.mode == "copy" {
                current = incoming.pixels;
                continue;
            }
            for (a, b) in current.iter_mut().zip(incoming.pixels) {
                match op.mode {
                    "and" => *a &= b,
                    "or" => *a |= b,
                    "xor" => *a ^= b,
                    _ => *a &= !b,
                }
            }
        }
        let mask = (!current.iter().all(|v| *v == 255)).then(|| Arc::from(current));
        self.last_clip = Some((stack.clone(), m, size, mask.clone()));
        Ok(mask)
    }

    /// 仅在填充或描边覆盖的范围内合成，最后统一执行逻辑画笔操作。
    pub(super) fn path(
        &mut self,
        canvas: &mut RgbaImage,
        cmd: &DrawPathCommand,
        stack: &ClipStack,
        m: Matrix,
        scale: u32,
    ) -> Result<()> {
        let size = canvas.dimensions();
        let paths = flatten(&cmd.path, m, &mut self.budget)?;
        let mut inside = Mask::new(size);
        let mut outline = Mask::new(size);
        if cmd.fill && cmd.brush.kind != "null" {
            fill(&mut inside, &paths, cmd.fill_rule, &mut self.budget)?;
        }
        if cmd.stroke && !cmd.pen.null {
            stroke(&mut outline, &paths, cmd, m, scale, &mut self.budget)?;
        }
        let clip = self.clip(stack, m, size)?;
        let [l, t, r, b] = inside.union_bounds(&outline);
        let brush = &cmd.brush;
        let tile = brush.pattern.as_deref().and_then(BrushTile::from_dib);
        let unit = scale as usize;
        for y in t..b {
            for x in l..r {
                let idx = y * inside.width + x;
                if clip.as_ref().is_some_and(|v| v[idx] == 0) {
                    continue;
                }
                let mut src = if inside.pixels[idx] != 0
                    && (brush.kind != "hatch" || hatch(brush.hatch, x, y, inside.height))
                {
                    tile.as_ref()
                        .map_or(brush.color, |v| v.pixel(x / unit, y / unit))
                        .rgba()
                } else {
                    [0; 4]
                };
                if outline.pixels[idx] != 0 {
                    over(&mut src, cmd.pen.color.rgba());
                }
                if src[3] != 0 {
                    paint(
                        &mut canvas.get_pixel_mut(x as u32, y as u32).0,
                        src,
                        cmd.rop2,
                    );
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 用固定正方形和可翻转方向的内环构造非零绕数及奇偶测试。
    fn square(a: f64, b: f64, reverse: bool) -> Subpath {
        let mut pts = Rect::new(a, a, b, b).corners().to_vec();
        if reverse {
            pts.reverse();
        }
        (pts, true)
    }
    /// 检查非零和奇偶填充、孔洞再嵌套岛屿以及自交轮廓。
    #[test]
    fn compound_fill() {
        for (rev, rule, center) in [
            (true, "nonzero", 0),
            (false, "nonzero", 255),
            (false, "evenodd", 0),
        ] {
            let mut mask = Mask::new((100, 100));
            let mut budget = Budget::default();
            let mut rings = vec![square(10., 90., false), square(20., 80., rev)];
            fill(&mut mask, &rings, rule, &mut budget).unwrap();
            assert_eq!(mask.pixels[1515], 255);
            assert_eq!(mask.pixels[5050], center);
            rings.push(square(40., 60., false));
            fill(&mut mask, &rings, rule, &mut budget).unwrap();
            assert_eq!(mask.pixels[5050], 255);
            assert_eq!(mask.pixels[3030], center);
        }
        let mut mask = Mask::new((100, 100));
        let crossed = vec![(10., 10.), (90., 90.), (90., 10.), (10., 90.)];
        fill(
            &mut mask,
            &[(crossed, true)],
            "evenodd",
            &mut Budget::default(),
        )
        .unwrap();
        assert_eq!((mask.pixels[5015], mask.pixels[1550]), (255, 0));
    }

    /// 分别验证交、并、异或和差，缓存不可跨画布或矩阵复用。
    #[test]
    fn boolean_clip_cache() {
        let mut session = Session::default();
        for (mode, values) in [
            ("and", [0, 255, 0]),
            ("or", [255, 255, 255]),
            ("xor", [255, 0, 255]),
            ("diff", [255, 0, 0]),
        ] {
            let stack: ClipStack = Arc::from([
                ClipOperation {
                    path: Arc::new(Rect::new(0., 0., 60., 99.).path()),
                    mode: "copy",
                    fill_rule: "evenodd",
                },
                ClipOperation {
                    path: Arc::new(Rect::new(40., 0., 99., 99.).path()),
                    mode,
                    fill_rule: "nonzero",
                },
            ]);
            let s = session.clip(&stack, Matrix::IDENTITY, (100, 100)).unwrap();
            let other = session.clip(&stack, Matrix::IDENTITY, (100, 100)).unwrap();
            assert_eq!(s, other);
            assert_eq!(
                [5020, 5050, 5080].map(|i| s.as_ref().map_or(255, |v| v[i])),
                values
            );
            let mask = session
                .clip(&stack, Matrix::IDENTITY, (110, 100))
                .unwrap()
                .unwrap();
            assert_eq!(mask.len(), 11000);
        }
    }

    /// 线帽、虚线间隙和尖角限制必须反映在实际覆盖像素中。
    #[test]
    fn caps_dashes_joins() {
        let line = [(vec![(20., 50.), (80., 50.)], false)];
        let draw = |pts: &[Subpath], cap, join, width, dashes| {
            let mut mask = Mask::new((100, 100));
            let cmd = DrawPathCommand {
                path: Arc::default(),
                pen: Pen {
                    width,
                    cap,
                    join,
                    dashes,
                    ..Default::default()
                },
                brush: Brush::null(),
                stroke: true,
                fill: false,
                fill_rule: "nonzero",
                rop2: 13,
                miter_limit: 10.,
            };
            stroke(
                &mut mask,
                pts,
                &cmd,
                Matrix::IDENTITY,
                1,
                &mut Budget::default(),
            )
            .unwrap();
            mask.pixels
        };
        for (cap, expected) in [("flat", 0), ("square", 255), ("round", 255)] {
            assert_eq!(draw(&line, cap, "round", 10., vec![])[5016], expected);
        }
        let dashed = draw(&line, "flat", "round", 6., vec![10., 10.]);
        assert_eq!((dashed[5025], dashed[5035]), (255, 0));
        let corner = [(vec![(20., 80.), (50., 20.), (80., 80.)], false)];
        let first = |join| {
            draw(&corner, "flat", join, 12., vec![])
                .iter()
                .position(|v| *v != 0)
                .unwrap()
                / 100
        };
        assert!(first("miter") < first("bevel"));
    }
}
