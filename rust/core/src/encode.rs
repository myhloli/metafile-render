//! 将原生 RGBA 图像编码成包含所需元数据的标准图片。
use crate::{MetafileError, Result};
use image::RgbaImage;

/// 生成八位 RGBA PNG，文档输出保留分辨率，内嵌图片不带额外物理尺寸。
pub(crate) fn png(image: &RgbaImage, dpi: Option<u32>) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut data, image.width(), image.height());
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_filter(png::Filter::Adaptive);
        encoder.set_deflate_compression(png::DeflateCompression::Level(6));
        if let Some(dpi) = dpi {
            let ppm = (dpi as f64 / 0.0254).round() as u32;
            encoder.set_pixel_dims(Some(png::PixelDimensions {
                xppu: ppm,
                yppu: ppm,
                unit: png::Unit::Meter,
            }));
        }
        let error = |e: png::EncodingError| MetafileError::Encode(e.to_string());
        let mut writer = encoder.write_header().map_err(error)?;
        writer.write_image_data(image.as_raw()).map_err(error)?;
        writer.finish().map_err(error)?;
    }
    Ok(data)
}

/// JPEG 在白底上合成，保持质量 90 和每英寸点数。
fn jpeg(image: &RgbaImage, dpi: u32) -> Result<Vec<u8>> {
    use libjpeg_turbo_rs::{Encoder, PixelFormat, Subsampling};
    let mut rgb = Vec::with_capacity(image.len() / 4 * 3);
    for p in image.pixels() {
        let a = u32::from(p[3]);
        rgb.extend(
            p.0[..3]
                .iter()
                .map(|&v| ((u32::from(v) * a + 255 * (255 - a) + 127) / 255) as u8),
        );
    }
    Encoder::new(
        &rgb,
        image.width() as usize,
        image.height() as usize,
        PixelFormat::Rgb,
    )
    .quality(90)
    .subsampling(Subsampling::S420)
    .density(1, dpi as u16, dpi as u16)
    .encode()
    .map_err(|e| MetafileError::Encode(e.to_string()))
}

/// 所有栅格编码器直接接收相同的 RGBA 像素，并返回内存中的编码结果。
pub(crate) fn raster(image: &RgbaImage, options: crate::RenderOptions) -> Result<Vec<u8>> {
    use crate::MetafileOutputFormat::*;
    match options.output_format {
        Png => png(image, Some(options.dpi)),
        Jpeg => jpeg(image, options.dpi),
        Webp => webp_turbo::encode_rgba8(
            image.as_raw().as_slice(),
            image.width(),
            image.height(),
            &webp_turbo::EncodeOptions::lossy(90.),
        )
        .map_err(|e| MetafileError::Encode(e.to_string())),
        Svg => Err(crate::Invalid("not a raster output format: svg".to_owned())),
    }
}
