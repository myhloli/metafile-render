//! 复现基线的预乘透明度、双三次、Lanczos 重采样和锐化顺序。
//! 插值与舍入策略参考 PIL / Pillow，许可与版权见 fonts/Pillow-LICENSE。
use image::RgbaImage;

/// 逐像素预乘，过滤半透明边时不引入全透明像素的底色。
pub(super) fn premultiply(image: &mut RgbaImage) {
    for p in image.pixels_mut() {
        let a = u32::from(p[3]);
        if a != 255 {
            for v in &mut p.0[..3] {
                *v = ((u32::from(*v) * a + 127) / 255) as u8;
            }
        }
    }
}

/// 除去非零透明度，裁剪卷积可能带来的微小过冲。
pub(super) fn unpremultiply(mut p: [u8; 4]) -> [u8; 4] {
    if matches!(p[3], 1..=254) {
        let alpha = u32::from(p[3]);
        for c in &mut p[..3] {
            *c = (u32::from(*c) * 255 / alpha).min(255) as u8;
        }
    }
    p
}

/// 计算四个邻点在相邻网格中的三次插值。
fn cubic([a, b, c, d]: [f64; 4], t: f64) -> f64 {
    b + t * (-a + c + t * (2. * (a - b) + c - d + t * (-a + b - c + d)))
}

/// 在像素中心采样，边缘采用最靠近的有效像素延拓。
pub(super) fn bicubic(im: &RgbaImage, x: f64, y: f64) -> [u8; 4] {
    let (x, y) = (x - 0.5, y - 0.5);
    let (ix, iy) = (x.floor() as i32, y.floor() as i32);
    let (dx, dy) = (x - ix as f64, y - iy as f64);
    let mut rows = [[0.; 4]; 4];
    for (i, row) in rows.iter_mut().enumerate() {
        let y = (iy + i as i32 - 1).clamp(0, im.height() as i32 - 1);
        let line = [-1, 0, 1, 2].map(|o| {
            im.get_pixel((ix + o).clamp(0, im.width() as i32 - 1) as u32, y as u32)
                .0
        });
        for c in 0..4 {
            row[c] = cubic(line.map(|p| p[c] as f64), dx);
        }
    }
    std::array::from_fn(|c| cubic(rows.map(|r| r[c]), dy) as u8)
}

/// 生成三瓣 Lanczos 归一化系数，按 22 位小数保留每个像素的贡献。
fn weights(input: usize, output: usize) -> Vec<(usize, Vec<i32>)> {
    let scale = input as f64 / output as f64;
    let cutoff = scale.max(1.);
    let sinc = |x: f64| {
        let t = std::f64::consts::PI * x;
        if t == 0. { 1. } else { t.sin() / t }
    };
    (0..output)
        .map(|i| {
            let center = (i as f64 + 0.5) * scale;
            let start = (center - 3. * cutoff + 0.5) as usize;
            let end = ((center + 3. * cutoff + 0.5) as usize).min(input);
            let values = (start..end)
                .map(|j| {
                    let t = (j as f64 - center + 0.5) / cutoff;
                    if (-3.0..3.0).contains(&t) {
                        sinc(t) * sinc(t / 3.)
                    } else {
                        0.
                    }
                })
                .collect::<Vec<_>>();
            let sum: f64 = values.iter().sum();
            let coefs = values
                .into_iter()
                .map(|v| (v / sum * 4194304.).round() as i32)
                .collect();
            (start, coefs)
        })
        .collect()
}

/// 对一个轴进行定点卷积，写出时转置，令两次卷积保持同一轴向。
fn convolve(src: &RgbaImage, width: u32, horizontal: bool) -> RgbaImage {
    if !horizontal {
        // 狭长图像优先缩短长轴，返回转置结果，下一次仍可沿列卷积。
        let weights = weights(src.height() as usize, width as usize);
        return RgbaImage::from_fn(width, src.width(), |x, y| {
            let (start, coefs) = &weights[x as usize];
            let mut accum = [1 << 21; 4];
            for (i, &k) in coefs.iter().enumerate() {
                let pixel = src.get_pixel(y, (*start + i) as u32);
                for (s, &v) in accum.iter_mut().zip(&pixel.0) {
                    *s += i32::from(v) * k;
                }
            }
            image::Rgba(accum.map(|v| (v >> 22).clamp(0, 255) as u8))
        });
    }
    let weights = weights(src.width() as usize, width as usize);
    let mut out = RgbaImage::new(src.height(), width);
    for (y, line) in src
        .as_raw()
        .chunks_exact(src.width() as usize * 4)
        .enumerate()
    {
        for (x, (start, w)) in weights.iter().enumerate() {
            let mut accum = [1 << 21; 4];
            for (p, &k) in line[4 * start..].as_chunks::<4>().0.iter().zip(w) {
                for (s, &v) in accum.iter_mut().zip(p) {
                    *s += i32::from(v) * k;
                }
            }
            out.put_pixel(
                y as u32,
                x as u32,
                image::Rgba(accum.map(|v| (v >> 22).clamp(0, 255) as u8)),
            );
        }
    }
    out
}

/// 半径 0.6 的三次扩展盒式模糊只需中心和左右各一个采样点。
fn blur_step(src: &[u8], dst: &mut [u8], step: usize, extent: usize) {
    let sigma2 = 0.6f32 * 0.6 / 3.;
    let radius = (-3. * sigma2) / (6. * (sigma2 - 1.));
    let center = ((1u32 << 24) as f32 / (2. * radius + 1.)) as u32;
    let neighbor = ((1 << 24) - center) / 2;
    for (line, result) in src.chunks_exact(extent).zip(dst.chunks_exact_mut(extent)) {
        for (i, value) in result.iter_mut().enumerate() {
            let a = if i < step { i } else { i - step };
            let b = if i + step >= extent { i } else { i + step };
            let v =
                u32::from(line[i]) * center + (u32::from(line[a]) + u32::from(line[b])) * neighbor;
            *value = ((v + (1 << 23)) >> 24) as u8;
        }
    }
}

/// 下降采样后仅在原值和模糊值差异超过两个灰度级时锐化。
pub(super) fn downsample(mut src: RgbaImage, w: u32, h: u32) -> RgbaImage {
    premultiply(&mut src);
    let horizontal = src.height() - h <= (src.width() - w) * 2;
    let temp = convolve(&src, if horizontal { w } else { h }, horizontal);
    drop(src);
    let mut image = convolve(&temp, if horizontal { h } else { w }, horizontal);
    drop(temp);
    for p in image.pixels_mut() {
        p.0 = unpremultiply(p.0);
    }
    let mut a = image.as_raw().clone();
    let mut b = vec![0; a.len()];
    let row = 4 * w as usize;
    for (step, extent) in [(4, row), (row, a.len())] {
        for _ in 0..3 {
            blur_step(&a, &mut b, step, extent);
            std::mem::swap(&mut a, &mut b);
        }
    }
    for (p, v) in image.as_mut().iter_mut().zip(a) {
        let delta = i16::from(*p) - i16::from(v);
        if delta.abs() > 2 {
            *p = (i16::from(*p) + delta).clamp(0, 255) as u8;
        }
    }
    image
}
