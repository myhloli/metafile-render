//! 向量元素与离线 PNG 后备图共享回放状态，无法表达的 ROP 整图栅格化。
use super::{Session, text::*};
use crate::{limits::MAX_GENERATED_SVG_BYTES, *};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{collections::HashMap, fmt::Write, sync::Arc};

/// 流式构造过程中提前中止超额输出，避免先创建无界字符串。
fn check(size: usize) -> Result<()> {
    if size > MAX_GENERATED_SVG_BYTES {
        Err(limit(format!(
            "generated SVG exceeds max_generated_svg_bytes={MAX_GENERATED_SVG_BYTES}"
        )))
    } else {
        Ok(())
    }
}

/// 格式化四位小数，并去除小数末尾多余的零及负零。
fn num(v: f64) -> String {
    let n = format!("{v:.4}");
    let n = n.trim_end_matches('0').trim_end_matches('.');
    if n == "-0" { "0".into() } else { n.to_owned() }
}

/// 对文本及字体名采用相同的 XML 转义。
fn escape(v: &str) -> String {
    v.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

/// 先变换后格式化各段，三次曲线保留控制点。
fn data(p: &Path, m: Matrix) -> Result<String> {
    let mut d = String::new();
    for seg in &p.segments {
        if !d.is_empty() {
            d.push(' ');
        }
        d.push_str(seg.verb());
        for &pt in seg.points() {
            let (x, y) = m.apply(pt);
            write!(d, " {} {}", num(x), num(y)).unwrap();
        }
        check(d.len())?;
    }
    Ok(d)
}

/// 只有半透明颜色需要增加透明度属性。
fn opacity(c: Color, prefix: &str) -> String {
    if c.alpha == 255 {
        String::new()
    } else {
        format!(r#" {prefix}opacity="{}""#, num(c.alpha as f64 / 255.))
    }
}

/// 描边与填充分别保留线宽、端帽、折角、透明度和虚线相位。
fn path(
    cmd: &DrawPathCommand,
    m: Matrix,
    defs: &mut String,
    id: usize,
    canvas: (u32, u32),
) -> Result<String> {
    let pen = &cmd.pen;
    let stroke = if !cmd.stroke || pen.null {
        r#"stroke="none""#.to_owned()
    } else {
        let unit = if pen.cosmetic {
            1.
        } else {
            (m.a.abs() + m.d.abs()) * 0.5
        };
        let mut s = format!(
            r#"stroke="{}" stroke-width="{}" stroke-linecap="{}" stroke-linejoin="{}" stroke-miterlimit="{}"{}"#,
            pen.color.svg(),
            num((pen.width * unit.max(1e-9)).max(1.)),
            pen.cap,
            pen.join,
            num(cmd.miter_limit.max(1.)),
            opacity(pen.color, "stroke-")
        );
        if !pen.dashes.is_empty() {
            let dash = pen
                .dashes
                .iter()
                .map(|v| num(*v * unit))
                .collect::<Vec<_>>()
                .join(" ");
            write!(s, r#" stroke-dasharray="{dash}""#).unwrap();
        }
        s
    };
    let d = data(&cmd.path, m)?;
    let mut out = String::new();
    let mut color = cmd.brush.color;
    let mut paint = cmd.fill && cmd.brush.kind != "null";
    if paint && let Some(tile) = cmd.brush.pattern.as_deref().and_then(BrushTile::from_dib) {
        if tile.rows == [0; 8] || tile.rows == [255; 8] {
            color = tile.pixel(0, 0);
        } else if let Some(bounds) = cmd.path.bounds() {
            // 离线 SVG 仅允许本地裁剪引用。只嵌入有界图案区域，保留描边及图中其余矢量内容。
            let rect = m.bounds(bounds);
            let (x, y) = (rect.left.floor() as u32, rect.top.floor() as u32);
            let w = (rect.right.ceil() as u32).min(canvas.0).saturating_sub(x);
            let h = (rect.bottom.ceil() as u32).min(canvas.1).saturating_sub(y);
            if w > 0 && h > 0 {
                let image = image::RgbaImage::from_fn(w, h, |dx, dy| {
                    image::Rgba(tile.pixel((x + dx) as usize, (y + dy) as usize).rgba())
                });
                let png = encode::png(&image, None)?;
                check(png.len().div_ceil(3) * 4)?;
                write!(defs,r#"<clipPath id="metafile-render-clip-{id}"><path d="{d}" fill-rule="{}"/></clipPath>"#,cmd.fill_rule).unwrap();
                check(defs.len())?;
                write!(out,r#"<g clip-path="url(#metafile-render-clip-{id})"><image width="{w}" height="{h}" transform="matrix(1 0 0 1 {x} {y})" href="data:image/png;base64,{}"/></g>"#,STANDARD.encode(png)).unwrap();
            }
            paint = false;
        }
    }
    let fill = if paint {
        format!(r#"fill="{}"{}"#, color.svg(), opacity(color, "fill-"))
    } else {
        r#"fill="none""#.to_owned()
    };
    write!(
        out,
        r#"<path d="{d}" {stroke} {fill} fill-rule="{}"/>"#,
        cmd.fill_rule
    )
    .unwrap();
    Ok(out)
}

/// SVG 的 fill-rule 不控制裁剪，旧版生成图协议也不支持 clip-rule。多轮廓奇偶裁剪沿用栅格回退。
fn compound_clip(path: &Path, rule: &str) -> bool {
    rule == "evenodd"
        && path
            .segments
            .iter()
            .skip(1)
            .any(|s| matches!(s, Segment::Move(_)))
}

/// 每个共享裁剪路径只检查一次，避免重复遍历长路径。
fn wrapped(doc: &MetafileDocument) -> bool {
    let mut checked = std::collections::HashSet::new();
    doc.commands.iter().enumerate().any(|(i, c)| {
        c.clip.iter().any(|op| {
            !matches!(op.mode, "copy" | "and")
                || (checked.insert((Arc::as_ptr(&op.path), op.fill_rule))
                    && compound_clip(&op.path, op.fill_rule))
        }) || match &c.drawing {
            Drawing::Clear { .. } => i > 0 || !c.clip.is_empty(),
            Drawing::Path(p) => {
                p.rop2 != 13
                    || (p.fill && p.brush.pattern.is_some() && compound_clip(&p.path, p.fill_rule))
            }
            Drawing::Image(im) => !matches!(im.rop, 0 | 0x00CC0020),
            Drawing::Text(_) => false,
        }
    })
}

/// 以固定属性次序保留清屏和文本区域背景。
fn rect(r: Rect, color: Color) -> String {
    format!(
        r#"<rect x="{}" y="{}" width="{}" height="{}" fill="{}"{}/>"#,
        num(r.left),
        num(r.top),
        num(r.width()),
        num(r.height()),
        color.svg(),
        opacity(color, "")
    )
}

impl Session {
    /// 根据逻辑对齐点逐串输出可复制的文字，位置数组存在时每个字符独立定位。
    fn svg_text(
        &mut self,
        t: &DrawTextCommand,
        m: Matrix,
        location: RecordLocation,
    ) -> Result<String> {
        if t.text.is_empty() {
            return Ok(t
                .bounds
                .filter(|_| t.opaque)
                .map(|b| rect(m.bounds(b).normalized(), t.background_color))
                .unwrap_or_default());
        }
        let size = (t.font_height * m.d.abs().max(1e-9)).max(1.);
        let font = self.font(&t.font, location);
        let (runs, positioned) = runs(t, m);
        let anchor = if positioned {
            "start"
        } else {
            match t.alignment.horizontal {
                "center" => "middle",
                "right" => "end",
                _ => "start",
            }
        };
        let baseline = match t.alignment.vertical {
            "bottom" => "text-after-edge",
            "baseline" => "alphabetic",
            _ => "hanging",
        };
        let mut decorations = Vec::new();
        if t.font.underline {
            decorations.push("underline");
        }
        if t.font.strikeout {
            decorations.push("line-through");
        }
        let mut common = format!(
            r#"fill="{}"{} font-family="{}" font-size="{}" font-weight="{}" font-style="{}" text-anchor="{anchor}" dominant-baseline="{baseline}""#,
            t.color.svg(),
            opacity(t.color, ""),
            escape(&t.font.face_name),
            num(size),
            t.font.weight,
            if t.font.italic { "italic" } else { "normal" }
        );
        if !decorations.is_empty() {
            write!(common, r#" text-decoration="{}""#, decorations.join(" ")).unwrap();
        }
        let mut out = String::new();
        if t.opaque
            && let Some(b) = text_bounds(t, m, &font, size.round_ties_even())?
        {
            out.push_str(&rect(b, t.background_color));
        }
        for ((x, y), text) in runs {
            let (x, y) = (num(x), num(y));
            let tr = if t.rotation.abs() > 1e-6 {
                format!(r#" transform="rotate({} {x} {y})""#, num(t.rotation))
            } else {
                String::new()
            };
            write!(
                out,
                r#"<text x="{x}" y="{y}" {common}{tr}>{}</text>"#,
                escape(text)
            )
            .unwrap();
            check(out.len())?;
        }
        Ok(out)
    }

    /// 使用与光栅版相同的源图裁剪及目标基向量生成内联 PNG。
    fn svg_image(&mut self, cmd: &DrawImageCommand, m: Matrix) -> Result<String> {
        let Some((img, quad)) = self.bitmap(cmd)? else {
            return Ok(String::new());
        };
        let png = encode::png(&img, None)?;
        check(png.len().div_ceil(3) * 4)?;
        let [p, q, _, s] = quad.map(|p| m.apply(p));
        let (w, h) = img.dimensions();
        let tr = [
            (q.0 - p.0) / w as f64,
            (q.1 - p.1) / w as f64,
            (s.0 - p.0) / h as f64,
            (s.1 - p.1) / h as f64,
            p.0,
            p.1,
        ]
        .map(num)
        .join(" ");
        Ok(format!(
            r#"<image width="{w}" height="{h}" transform="matrix({tr})" href="data:image/png;base64,{}"/>"#,
            STANDARD.encode(png)
        ))
    }

    /// 对剪裁定义去重，分别限制路径、文字、内嵌位图及最终 XML 的长度。
    pub(super) fn svg(&mut self, doc: &MetafileDocument) -> Result<Vec<u8>> {
        let (w, h) = (doc.width, doc.height);
        let wrap = wrapped(doc);
        let m = doc.matrix(1);
        let mut defs = String::new();
        // 同一 Arc 只格式化一次，新对象按实际输出的剪裁内容合并。
        let mut seen = HashMap::new();
        let mut defined = HashMap::new();
        let mut parts = Vec::new();
        let mut length = 256;
        if !wrap {
            for cmd in &doc.commands {
                let mut indices = Vec::new();
                for op in cmd.clip.iter() {
                    let key = (Arc::as_ptr(&op.path), op.mode, op.fill_rule);
                    let id = if let Some(&id) = seen.get(&key) {
                        id
                    } else {
                        let key_data = (op.mode, op.fill_rule, data(&op.path, m)?);
                        let id = if let Some(&id) = defined.get(&key_data) {
                            id
                        } else {
                            let id = defined.len() + 1;
                            write!(defs,r#"<clipPath id="metafile-render-clip-{id}"><path d="{}" fill-rule="{}"/></clipPath>"#,key_data.2,op.fill_rule).unwrap();
                            check(defs.len())?;
                            defined.insert(key_data, id);
                            id
                        };
                        seen.insert(key, id);
                        id
                    };
                    if op.mode == "copy" {
                        indices.clear();
                    }
                    indices.push(id);
                }
                let mut elem = String::new();
                for i in &indices {
                    write!(elem, r#"<g clip-path="url(#metafile-render-clip-{i})">"#).unwrap();
                }
                elem.push_str(&match &cmd.drawing {
                    Drawing::Clear { color, .. } => {
                        rect(Rect::new(0., 0., w as f64, h as f64), *color)
                    }
                    Drawing::Text(t) => self.svg_text(t, m, cmd.location)?,
                    Drawing::Path(p) => path(
                        p,
                        m,
                        &mut defs,
                        limits::MAX_TOTAL_CLIP_OPERATIONS + parts.len() + 1,
                        (w, h),
                    )?,
                    Drawing::Image(i) => self.svg_image(i, m)?,
                });
                for _ in indices {
                    elem.push_str("</g>");
                }
                length += elem.len();
                check(length + defs.len())?;
                parts.push(elem);
            }
        }
        let scale = if wrap { 1 } else { doc.raster_scale(2) };
        let png = encode::png(&self.raster(doc, scale)?, Some(96 * scale))?;
        check(length + defs.len() + png.len().div_ceil(3) * 4 * if wrap { 2 } else { 1 })?;
        let fallback = STANDARD.encode(png);
        let mut out = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}" data-metafile-render="wmf-emf"><metadata id="metafile-render-raster-fallback" data-mime="image/png">{fallback}</metadata>"#
        );
        if wrap {
            write!(
                out,
                r#"<image width="{w}" height="{h}" href="data:image/png;base64,{fallback}"/>"#
            )
            .unwrap();
        }
        if !defs.is_empty() {
            write!(out, "<defs>{defs}</defs>").unwrap();
        }
        out.extend(parts);
        out.push_str("</svg>");
        check(out.len())?;
        Ok(out.into_bytes())
    }
}
