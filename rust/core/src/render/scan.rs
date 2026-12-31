//! 整数扫描线按 Pillow 13 的像素边界约定保留水平边和尖角。
//! 算法依据 PIL / Pillow Draw.c，许可与版权见 fonts/Pillow-LICENSE。
use solidmesh_clipper::clipper6::IntPoint;
use std::collections::HashMap;

#[derive(Clone, Copy)]
struct Edge {
    x: i64,
    y: i64,
    min: i64,
    max: i64,
    dx: f32,
}

impl Edge {
    /// 使用单精度计算相交点以匹配原来的整数扫描转换。
    fn at(self, y: i64) -> f32 {
        (y - self.y) as f32 * self.dx + self.x as f32
    }
}

pub(super) struct Mask {
    pub pixels: Vec<u8>,
    pub width: usize,
    pub height: usize,
    bounds: [usize; 4],
}
impl Mask {
    /// 预分配画布内的二值遮罩，同时记录可能命中的最小区域。
    pub fn new((w, h): (u32, u32)) -> Self {
        let (width, height) = (w as usize, h as usize);
        Self {
            pixels: vec![0; width * height],
            width,
            height,
            bounds: [width, height, 0, 0],
        }
    }
    /// 只访问有过着色的行片段，虚线短划之间复用同一块临时内存。
    pub fn drain_into(&mut self, dst: &mut Mask) {
        let [left, top, right, bottom] = self.bounds;
        for y in top..bottom {
            let row = y * self.width;
            for i in row + left..row + right {
                dst.pixels[i] |= self.pixels[i];
                self.pixels[i] = 0;
            }
        }
        dst.extend(self.bounds);
        self.bounds = [self.width, self.height, 0, 0];
    }
    /// 将绘制过的片段并入已知范围，右边界和底边界不包含在内。
    fn extend(&mut self, [l, t, r, b]: [usize; 4]) {
        let v = &mut self.bounds;
        v[0] = v[0].min(l);
        v[1] = v[1].min(t);
        v[2] = v[2].max(r);
        v[3] = v[3].max(b);
    }
    /// 融合两个蒙版的有效范围供局部合成使用。
    pub fn union_bounds(&self, other: &Self) -> [usize; 4] {
        let [l, t, r, b] = self.bounds;
        let [x, y, w, h] = other.bounds;
        [l.min(x), t.min(y), r.max(w), b.max(h)]
    }
    /// 在左右端点均闭合的水平区间内写入指定覆盖值。
    fn span(&mut self, y: i64, a: i64, b: i64, value: u8) {
        let l = a.max(0);
        let r = b.min(self.width as i64 - 1);
        if l > r || y < 0 || y >= self.height as i64 {
            return;
        }
        let (l, r, y) = (l as usize, r as usize + 1, y as usize);
        let row = y * self.width;
        self.pixels[row + l..row + r].fill(value);
        self.extend([l, y, r, y + 1]);
    }
    /// 用活动边表扫描单个轮廓，子轮廓由调用方依孔洞层级覆盖。
    pub fn polygon(&mut self, ring: &[IntPoint], ink: u8) {
        if ring.len() < 3 {
            return;
        }
        let mut edges = Vec::with_capacity(ring.len());
        let mut last = 0;
        for (p, q) in ring.iter().zip(ring.iter().cycle().skip(1)) {
            let (x, y, u, v) = (p.x / 256, p.y / 256, q.x / 256, q.y / 256);
            last = last.max(y);
            if y == v {
                self.span(y, x.min(u), x.max(u), ink);
                continue;
            }
            let (min, max) = (y.min(v), y.max(v));
            if max >= 0 && min < self.height as i64 {
                edges.push(Edge {
                    x,
                    y,
                    min,
                    max,
                    dx: (u - x) as f32 / (v - y) as f32,
                });
            }
        }
        if edges.is_empty() {
            return;
        }
        let mut order: Vec<usize> = (0..edges.len()).collect();
        order.sort_unstable_by_key(|&i| edges[i].min);
        let mut start = 0;
        let mut active = Vec::<usize>::new();
        let mut xs = Vec::<f32>::new();
        let mut corners = HashMap::<i64, (Option<f32>, Option<f32>)>::new();
        for y in edges[order[0]].min.max(0)..=last.min(self.height as i64 - 1) {
            active.retain(|&i| edges[i].max >= y);
            let n = active.len();
            while start < order.len() && edges[order[start]].min <= y {
                active.push(order[start]);
                start += 1;
            }
            if active.len() != n {
                active.sort_unstable();
            }
            xs.clear();
            corners.clear();
            for &idx in &active {
                let edge = edges[idx];
                let mut x = edge.at(y);
                if (edge.min == y || edge.max == y) && edge.dx != 0. {
                    let entry = corners.entry(x.round() as i64).or_default();
                    let (prev, offset) = if y == edge.max {
                        (&mut entry.0, -1)
                    } else {
                        (&mut entry.1, 1)
                    };
                    let adjacent = edge.at(y + offset);
                    if let Some(other) = *prev {
                        let hi = other.max(adjacent);
                        let lo = other.min(adjacent);
                        if x > hi + 1. {
                            x = hi.round() + 1.;
                        } else if x < lo - 1. {
                            x = lo.round() - 1.;
                        }
                    } else {
                        *prev = Some(adjacent);
                    }
                }
                if y == edge.max && y < last {
                    x = edge.at(y);
                    xs.push(x);
                }
                xs.push(x);
            }
            xs.sort_unstable_by(f32::total_cmp);
            for pair in xs.as_chunks::<2>().0 {
                let end = pair[1];
                let right = (end.abs() - 0.5).ceil().copysign(end);
                self.span(y, pair[0].round() as i64, right as i64, ink);
            }
        }
    }
}
