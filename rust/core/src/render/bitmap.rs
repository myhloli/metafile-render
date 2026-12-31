//! 载入标准 DIB、预乘 BGRA 和规范 PNG，按裁剪后的仿射基向量采样。
use super::{Session, composite::*, resample::*};
use crate::{limits::*, reader::Reader, *};
use image::{ImageFormat, RgbaImage};
use std::sync::Arc;

/// 不执行外部解码程序，先确认头部范围和内存上限再调用纯 Rust 解码器。
fn decode(payload: &ImagePayload) -> Result<RgbaImage> {
    match payload {
        ImagePayload::Encoded { png } => {
            if png.len() > MAX_EMBEDDED_BITMAP_BYTES {
                return Err(limit("normalized image exceeds byte budget"));
            }
            let reader =
                image::ImageReader::with_format(std::io::Cursor::new(png), ImageFormat::Png);
            let (w, h) = reader
                .into_dimensions()
                .map_err(|_| bad("normalized EMF+ bitmap cannot be decoded"))?;
            if w as u64 * h as u64 > MAX_CANVAS_PIXELS {
                return Err(bad("invalid normalized EMF+ bitmap"));
            }
            image::load_from_memory_with_format(png, ImageFormat::Png)
                .map(|v| v.to_rgba8())
                .map_err(|_| bad("normalized EMF+ bitmap cannot be decoded"))
        }
        ImagePayload::Dib {
            header,
            bits,
            use_source_alpha,
        } => {
            context::validate_dib(header, bits)?;
            let r = Reader::new(header);
            if *use_source_alpha
                && r.len() >= 40
                && r.u32(0)? >= 40
                && r.i32(4)? > 0
                && r.i32(8)? != 0
                && r.u16(14)? == 32
                && matches!(r.u32(16)?, 0 | 3 | 6)
            {
                let (w, h) = (r.u32(4)?, r.i32(8)?);
                let height = h.unsigned_abs();
                if w as u64 * height as u64 > MAX_CANVAS_PIXELS
                    || bits.len() < (w * height * 4) as usize
                {
                    return Err(limit("32-bit DIB exceeds pixel budget or is truncated"));
                }
                return Ok(RgbaImage::from_fn(w, height, |x, y| {
                    let y = if h > 0 { height - y - 1 } else { y };
                    let i = ((y * w + x) * 4) as usize;
                    image::Rgba(unpremultiply([
                        bits[i + 2],
                        bits[i + 1],
                        bits[i],
                        bits[i + 3],
                    ]))
                }));
            }
            let off = 14 + header.len();
            let n = off + bits.len();
            let mut bmp = Vec::with_capacity(n);
            bmp.extend(b"BM");
            bmp.extend((n as u32).to_le_bytes());
            bmp.extend([0; 4]);
            bmp.extend((off as u32).to_le_bytes());
            bmp.extend_from_slice(header);
            bmp.extend_from_slice(bits);
            let mut image = image::load_from_memory_with_format(&bmp, ImageFormat::Bmp)
                .map_err(|_| bad("embedded DIB cannot be decoded by Pillow"))?
                .to_rgba8();
            if !*use_source_alpha {
                for pixel in image.pixels_mut() {
                    pixel[3] = 255;
                }
            }
            Ok(image)
        }
    }
}

/// 先裁剪源图像，超出范围的部分按相同比例裁掉目标平行四边形。
fn crop(image: &RgbaImage, source: Option<Rect>) -> Option<(RgbaImage, Rect)> {
    let Some(s) = source else {
        return Some((image.clone(), Rect::new(0., 0., 1., 1.)));
    };
    if s.width().abs() <= 1e-9 || s.height().abs() <= 1e-9 {
        return None;
    }
    let n = s.normalized();
    let (l, t, r, b) = (
        n.left.floor() as u32,
        n.top.floor() as u32,
        (n.right.ceil() as u32).min(image.width()),
        (n.bottom.ceil() as u32).min(image.height()),
    );
    if r <= l || b <= t {
        return None;
    }
    let mut fraction = Rect::new(
        (l as f64 - s.left) / s.width(),
        (t as f64 - s.top) / s.height(),
        (r as f64 - s.left) / s.width(),
        (b as f64 - s.top) / s.height(),
    )
    .normalized();
    fraction.left = fraction.left.max(0.);
    fraction.top = fraction.top.max(0.);
    fraction.right = fraction.right.min(1.);
    fraction.bottom = fraction.bottom.min(1.);
    let mut part = image::imageops::crop_imm(image, l, t, r - l, b - t).to_image();
    if s.width() < 0. {
        image::imageops::flip_horizontal_in_place(&mut part);
    }
    if s.height() < 0. {
        image::imageops::flip_vertical_in_place(&mut part);
    }
    Some((part, fraction))
}

/// 将归一化源范围映射到设备空间，保持旋转、错切和负向放置。
fn destination([p, q, _, s]: [Point; 4], fraction: Rect) -> [Point; 4] {
    fraction.corners().map(|(u, v)| {
        (
            p.0 + (q.0 - p.0) * u + (s.0 - p.0) * v,
            p.1 + (q.1 - p.1) * u + (s.1 - p.1) * v,
        )
    })
}

impl Session {
    /// 同一资源在 SVG 和后备栅格绘制中复用已解码的像素。
    pub(super) fn bitmap(
        &mut self,
        cmd: &DrawImageCommand,
    ) -> Result<Option<(RgbaImage, [Point; 4])>> {
        let image = if let Some((payload, rgba)) = &self.last_image
            && payload == &cmd.image
        {
            rgba.clone()
        } else {
            let rgba = Arc::new(decode(&cmd.image)?);
            self.last_image = Some((cmd.image.clone(), rgba.clone()));
            rgba
        };
        let Some((mut rgba, part)) = crop(&image, cmd.source) else {
            return Ok(None);
        };
        if cmd.constant_alpha < 255 {
            for p in rgba.pixels_mut() {
                p[3] = (u16::from(p[3]) * u16::from(cmd.constant_alpha) / 255) as u8;
            }
        }
        Ok(Some((rgba, destination(cmd.destination, part))))
    }

    /// 以目标像素中心逆变换到源纹理，只有 HALFTONE 模式启用双三次重采样。
    pub(super) fn image(
        &mut self,
        canvas: &mut RgbaImage,
        cmd: &DrawImageCommand,
        stack: &ClipStack,
        m: Matrix,
    ) -> Result<()> {
        let Some((mut image, quad)) = self.bitmap(cmd)? else {
            return Ok(());
        };
        let points = quad.map(|p| m.apply(p));
        let [o, x, _, y] = points;
        let (u, v) = ((x.0 - o.0, x.1 - o.1), (y.0 - o.0, y.1 - o.1));
        let det = u.0 * v.1 - u.1 * v.0;
        if det.abs() < 1e-9 {
            return Ok(());
        }
        let (i, j, k, l) = (v.1 / det, -v.0 / det, -u.1 / det, u.0 / det);
        let (w, h) = (image.width() as f64, image.height() as f64);
        let inv = Matrix::new(
            i * w,
            k * h,
            j * w,
            l * h,
            -(i * o.0 + j * o.1) * w,
            -(k * o.0 + l * o.1) * h,
        );
        let clip = self.clip(stack, m, canvas.dimensions())?;
        let rect = Rect::bounds(points).unwrap();
        let op = image_rop(cmd.rop);
        let filtered = cmd.stretch_mode == 4;
        if filtered {
            premultiply(&mut image);
        }
        for y in (rect.top.floor() as u32)..(rect.bottom.ceil() as u32).min(canvas.height()) {
            for x in (rect.left.floor() as u32)..(rect.right.ceil() as u32).min(canvas.width()) {
                if clip
                    .as_ref()
                    .is_some_and(|c| c[(y * canvas.width() + x) as usize] == 0)
                {
                    continue;
                }
                let (a, b) = inv.apply((x as f64 + 0.5, y as f64 + 0.5));
                if !(a >= 0. && b >= 0. && a < w && b < h) {
                    continue;
                }
                let pixel = if filtered {
                    unpremultiply(bicubic(&image, a, b))
                } else {
                    image.get_pixel(a as u32, b as u32).0
                };
                paint(&mut canvas.get_pixel_mut(x, y).0, pixel, op);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 解码直通与预乘颜色，原始 DIB 允许倒序及自顶向下的扫描行。
    #[test]
    fn dib_alpha() {
        let mut head = [0; 40];
        for (i, n) in [(0, 40i32), (4, 2), (8, -1), (20, 8)] {
            head[i..i + 4].copy_from_slice(&n.to_le_bytes());
        }
        head[12] = 1;
        head[14] = 32;
        let img = decode(&ImagePayload::Dib {
            header: Arc::from(head),
            bits: Arc::from([0, 0, 128, 128, 0, 64, 0, 64]),
            use_source_alpha: true,
        })
        .unwrap();
        let mut dst = [255; 4];
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0, 128]);
        assert_eq!(img.get_pixel(1, 0).0, [0, 255, 0, 64]);
        over(&mut dst, img.get_pixel(0, 0).0);
        assert_eq!(dst, [255, 127, 127, 255]);
    }

    /// 部分、完全越界和负宽裁剪必须同步调整目标，不能把残余像素拉满。
    #[test]
    fn cropped_source() {
        let image = RgbaImage::from_fn(2, 2, |x, y| image::Rgba([x as u8, y as u8, 0, 255]));
        assert!(crop(&image, Some(Rect::new(10., 10., 12., 12.))).is_none());
        let (im, frac) = crop(&image, Some(Rect::new(-1., 0., 1., 2.))).unwrap();
        assert_eq!(im.dimensions(), (1, 2));
        assert_eq!(frac, Rect::new(0.5, 0., 1., 1.));
        let quad = Rect::new(0., 0., 100., 100.).corners();
        assert_eq!(
            destination(quad, frac),
            Rect::new(50., 0., 100., 100.).corners()
        );
        let (im, frac) = crop(&image, Some(Rect::new(3., 0., -1., 2.))).unwrap();
        assert_eq!(im.get_pixel(0, 0)[0], 1);
        assert_eq!(frac, Rect::new(0.25, 0., 0.75, 1.));
    }

    /// 按像素共享解码结果，每条指令可以独立施加 Alpha 且不能污染后续指令。
    #[test]
    fn image_cache_is_per_command() {
        let image = RgbaImage::from_pixel(2, 2, image::Rgba([30, 40, 50, 255]));
        let mut cmd = DrawImageCommand {
            image: ImagePayload::Encoded {
                png: encode::png(&image, None).unwrap().into(),
            },
            destination: Rect::new(0., 0., 10., 10.).corners(),
            source: None,
            rop: 0,
            stretch_mode: 3,
            constant_alpha: 12,
        };
        let mut session = Session::default();
        assert_eq!(
            session.bitmap(&cmd).unwrap().unwrap().0.get_pixel(0, 0)[3],
            12
        );
        cmd.constant_alpha = 255;
        assert_eq!(session.bitmap(&cmd).unwrap().unwrap().0, image);
    }
}
