//! v0.4.2 原始测试的真实输入与公开结果指纹，不需要 Python 环境。
use base64::{Engine, engine::general_purpose::STANDARD};
use metafile_render::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// 只有字体安装状态因系统而异，其他诊断精确到内容、序号和原记录偏移。
fn signature(r: Result<MetafileRenderResult>) -> Value {
    match r {
        Err(e) => json!({"error":{"code":e.code(),"message":e.to_string()}}),
        Ok(r) => {
            let mut value = serde_json::to_value(&r).unwrap();
            assert!(!r.data.is_empty());
            assert_eq!(r.output_format.media_type(), r.media_type);
            let map = value.as_object_mut().unwrap();
            map.remove("media_type");
            map.remove("output_format");
            let mut ds = map.remove("diagnostics").unwrap();
            ds.as_array_mut()
                .unwrap()
                .retain(|v| v["code"] != "font_substituted");
            let digest = Sha256::digest(serde_json::to_vec(&ds).unwrap());
            map.insert("diagnostics_sha256".into(), json!(hex::encode(digest)));
            value
        }
    }
}

/// 截断输入、嵌套记录、图元状态及绘图错误均来自原套件，没有在候选实现上重录预期。
#[test]
fn frozen_contracts() {
    let mut count = 0;
    for (i, row) in include_str!("v042.jsonl").lines().enumerate() {
        let case: Value = serde_json::from_str(row).unwrap();
        let data = STANDARD.decode(case["data"].as_str().unwrap()).unwrap();
        let origin = case["test"].as_str().unwrap();
        let mut opts = RenderOptions {
            size_hint: Some((128, 96)),
            backend: MetafileBackend::Replay,
            ..Default::default()
        };
        let parsed = parse_metafile(&data, opts);
        let commands = parsed.as_ref().ok().map(|d| d.commands.len());
        assert_eq!(json!(commands), case["commands"], "{} {origin}", i + 1);
        for format in ["svg", "png", "jpeg", "webp"] {
            opts.output_format = format.parse().unwrap();
            let expected = case.get(format).unwrap_or(&case["svg"]);
            let outcome = signature(render_metafile(&data, opts));
            assert_eq!(&outcome, expected, "{} {origin} {format}", i + 1);
        }
        count += 1;
    }
    assert_eq!(count, 631);
}

/// 边长、面积和裁剪开销均需在实际分配之前计费。
#[test]
fn canvas_limits() {
    for (request, work, expected) in [
        ((10, 10), 5_120_000, (10, 10)),
        ((10, 10), 5_120_001, (9, 9)),
        ((10_000, 1), 32_000_000, (16, 1)),
        ((1, 10_000), 32_000_000, (1, 16)),
        ((10, 10), 512_000_000, (1, 1)),
        ((3809, 1939), 125, (2836, 1443)),
        ((u64::MAX, 1), 1, (8192, 1)),
    ] {
        assert_eq!(bounded_canvas_size(request, work).unwrap(), expected);
    }
    assert!(matches!(
        bounded_canvas_size((1, 1), 512_000_001),
        Err(ResourceLimit(_))
    ));
    assert!(matches!(bounded_canvas_size((0, 1), 1), Err(Malformed(_))));
}
