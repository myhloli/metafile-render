//! 开发差分入口，仅读取显式传入的语料目录，任何产物只写入独立目录。
use metafile_render::{RenderOptions, parse_metafile};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, path::PathBuf};

/// 图元二进制字段转换为字节长度及摘要，与参考进程的序列化一致。
fn binary_markers(v: &mut Value) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(binary_markers),
        Value::Object(map) => {
            for (k, v) in map {
                if matches!(k.as_str(), "header" | "bits" | "png" | "pattern")
                    && let Some(a) = v.as_array()
                {
                    let bytes = a
                        .iter()
                        .map(|v| v.as_u64().expect("binary byte") as u8)
                        .collect::<Vec<_>>();
                    *v = json!({"bytes":bytes.len(),"sha256":hex::encode(Sha256::digest(bytes))});
                } else {
                    binary_markers(v);
                }
            }
        }
        _ => {}
    }
}

/// 按内容摘要逐份重放，新目录保留成功指令或原始错误。
fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let input = PathBuf::from(args.next().ok_or("input directory")?);
    let output = PathBuf::from(args.next().ok_or("output directory")?);
    let render = args.next().is_some_and(|a| a == "--render");
    fs::create_dir_all(&output)?;
    let manifest: Value = serde_json::from_slice(&fs::read(input.join("manifest.json"))?)?;
    for item in manifest["assets"].as_array().ok_or("assets")? {
        let key = item["sha256"].as_str().ok_or("sha256")?;
        let bytes = fs::read(input.join(item["input_file"].as_str().ok_or("input_file")?))?;
        assert_eq!(hex::encode(Sha256::digest(&bytes)), key);
        let options = &manifest["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["asset"] == key)
            .unwrap()["kwargs"];
        let settings = RenderOptions {
            dpi: options["dpi"].as_u64().unwrap_or(200) as u32,
            size_hint: serde_json::from_value(options["size_hint"].clone())?,
            ..Default::default()
        };
        let mut value = match parse_metafile(&bytes, settings) {
            Ok(doc) => {
                for (i, cmd) in doc.commands.iter().enumerate() {
                    if let metafile_render::Drawing::Image(metafile_render::DrawImageCommand {
                        image: metafile_render::ImagePayload::Encoded { png },
                        ..
                    }) = &cmd.drawing
                    {
                        fs::write(output.join(format!("{key}-{i}.png")), png)?;
                    }
                }
                serde_json::to_value(doc)?
            }
            Err(e) => json!({"error":{"code":e.code(),"message":e.to_string()}}),
        };
        if render {
            let dir = output.join(key);
            fs::create_dir_all(&dir)?;
            let mut results = json!({});
            for format in ["svg", "png", "jpeg", "webp"] {
                let now = std::time::Instant::now();
                let options = RenderOptions {
                    output_format: format.parse()?,
                    ..settings
                };
                let result = metafile_render::render_metafile(&bytes, options);
                let elapsed = now.elapsed().as_secs_f64();
                let outcome = match result {
                    Ok(r) => {
                        fs::write(dir.join(format!("image.{format}")), &r.data)?;
                        serde_json::to_value(r)?
                    }
                    Err(e) => json!({"error":{"code":e.code(),"message":e.to_string()}}),
                };
                results[format] = json!({"outcome":outcome,"elapsed":elapsed});
            }
            fs::write(dir.join("record.json"), serde_json::to_vec(&results)?)?;
            eprintln!("finished {key}");
        }
        binary_markers(&mut value);
        fs::write(
            output.join(format!("{key}.json")),
            serde_json::to_vec(&value)?,
        )?;
    }
    Ok(())
}
