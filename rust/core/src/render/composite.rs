//! 以直通 RGBA 维护画布，沿用 Pillow 的七位额外精度和舍入规则。
//! 参考 AlphaComposite.c，版权与许可见 fonts/Pillow-LICENSE。

/// 将临时整数转换到八位色深。
fn div255(n: u32) -> u8 {
    (((n >> 8) + n) >> 8) as u8
}

/// 按源透明度覆盖目标，同时保持完全透明区域原来的底色。
pub(super) fn over(dst: &mut [u8; 4], src: [u8; 4]) {
    let alpha = u32::from(src[3]);
    if alpha == 0 {
        return;
    }
    if alpha == 255 || dst[3] == 0 {
        *dst = src;
        return;
    }
    let a = alpha * 255 + u32::from(dst[3]) * (255 - alpha);
    let w = alpha * 255 * 255 * 128 / a;
    for c in 0..3 {
        let t = u32::from(src[c]) * w + u32::from(dst[c]) * (255 * 128 - w) + (128 << 7);
        dst[c] = (((t >> 8) + t) >> 15) as u8;
    }
    dst[3] = div255(a + 128);
}

/// 将常用的三元位图操作转换成对应的二元逻辑操作。
pub(super) fn image_rop(rop: u32) -> u32 {
    match rop {
        0x8800C6 => 9,
        0xEE0086 => 15,
        0x660046 => 7,
        0x550009 => 6,
        0x42 => 1,
        0xFF0062 => 16,
        _ => 13,
    }
}

/// 应用 ROP2 的四位真值表，保留被掩模覆盖的透明度。
pub(super) fn paint(dst: &mut [u8; 4], src: [u8; 4], op: u32) {
    if op == 11 || src[3] == 0 {
        return;
    }
    if op == 13 {
        return over(dst, src);
    }
    let a = u32::from(src[3]);
    let mix = |d: u8, s: u8| div255(u32::from(d) * (255 - a) + u32::from(s) * a + 128);
    for c in 0..3 {
        let (d, s) = (dst[c], src[c]);
        dst[c] = mix(
            d,
            match op {
                1 => 0,
                2 => !(d | s),
                3 => d & !s,
                4 => !s,
                5 => s & !d,
                6 => !d,
                8 => !(s & d),
                9 => d & s,
                10 => !(d ^ s),
                12 => d | !s,
                14 => s | !d,
                15 => d | s,
                16 => 255,
                _ => d ^ s,
            },
        );
    }
    dst[3] = mix(dst[3], dst[3].max(src[3]));
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 穷举 ROP2 的每一位真值表和所有字节对，包括保持目标值的 NOP 与源覆盖。
    #[test]
    fn logical_operations() {
        for op in 1..=16 {
            for d in 0..=255u8 {
                for s in 0..=255u8 {
                    let mut dst = [d, d, d, 255];
                    paint(&mut dst, [s, s, s, 255], op);
                    let mut expected = 0u8;
                    for bit in 0..8 {
                        let index = ((s >> bit) & 1) * 2 + ((d >> bit) & 1);
                        let output = (((op - 1) >> index) & 1) as u8;
                        expected |= output << bit;
                    }
                    assert_eq!(dst, [expected, expected, expected, 255]);
                }
            }
        }
    }
    /// 透明源在逻辑合成中不可修改 RGB 或 Alpha 任意一个字节。
    #[test]
    fn zero_alpha() {
        for op in 1..=16 {
            let mut dst = [17, 101, 42, 0];
            paint(&mut dst, [100, 120, 140, 0], op);
            assert_eq!(dst, [17, 101, 42, 0]);
        }
    }
}
