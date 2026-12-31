//! 用单个矩形区分 WMF 逻辑窗口、宿主视口和最终栅格尺寸。
use metafile_render::{MetafileError, Rect, RenderOptions, parse_metafile};

/// 写入标准 WMF 及可选的 placeable 头，保留原记录的 Y、X 顺序和有符号纵轴。
fn fixture(placeable: bool, records: &[(u16, &[i16])]) -> Vec<u8> {
    let mut words = Vec::<u16>::new();
    if placeable {
        words.extend([0xcdd7, 0x9ac6, 0, 25, 50, 225, 150, 200, 0, 0]);
        words.push(words.iter().fold(0, |sum, word| sum ^ word));
    }
    let head = words.len();
    words.extend([1, 9, 0x300, 0, 0, 1, 0, 0, 0]);
    for &(kind, args) in records {
        let size = args.len() as u16 + 3;
        words[head + 6] = words[head + 6].max(size);
        words.extend([size, 0, kind]);
        words.extend(args.iter().map(|x| *x as u16));
    }
    words.extend([3, 0, 0]);
    words[head + 3] = (words.len() - head) as u16;
    words.into_iter().flat_map(u16::to_le_bytes).collect()
}

/// 省略视口的 WMF 由播放方提供目标矩形，窗口的纵轴可向上，位图提示只影响最终像素数。
#[test]
fn placeable_viewport_maps_the_whole_window() {
    let bytes = fixture(
        true,
        &[
            (0x103, &[8]),
            (0x20c, &[-500, 1000]),
            (0x20b, &[550, 100]),
            (0x41b, &[150, 900, 450, 200]),
        ],
    );
    let options = RenderOptions {
        size_hint: Some((600, 300)),
        ..Default::default()
    };
    let doc = parse_metafile(&bytes, options).unwrap();
    assert_eq!((doc.width, doc.height), (600, 300));
    assert_eq!(doc.bounds, Rect::new(25., 50., 225., 150.));
    assert_eq!(
        doc.commands[0].bounds(),
        Some(Rect::new(45., 70., 185., 130.))
    );
}

/// 未声明映射模式时按可缩放图元回放，显式视口、保存和恢复状态仍优先。
#[test]
fn saved_viewport_and_reversed_window_are_independent() {
    let bytes = fixture(
        true,
        &[
            (0x20b, &[150, 25]),
            (0x20c, &[-100, 200]),
            (0x1e, &[]),
            (0x20d, &[60, 35]),
            (0x20e, &[50, 100]),
            (0x41b, &[70, 185, 130, 65]),
            (0x127, &[-1]),
            (0x41b, &[70, 185, 130, 65]),
        ],
    );
    let doc = parse_metafile(&bytes, RenderOptions::default()).unwrap();
    assert_eq!(
        doc.commands[0].bounds(),
        Some(Rect::new(55., 70., 115., 100.))
    );
    assert_eq!(
        doc.commands[1].bounds(),
        Some(Rect::new(65., 70., 185., 130.))
    );
}

/// 标准 WMF 没有外层矩形时用首个有效窗口保留边距，不得将绘图范围压缩到一个像素。
#[test]
fn standard_window_retains_scale_and_margins() {
    let bytes = fixture(
        false,
        &[
            (0x103, &[8]),
            (0x20c, &[-500, 1000]),
            (0x20b, &[550, 100]),
            (0x41b, &[150, 900, 450, 200]),
        ],
    );
    let doc = parse_metafile(&bytes, RenderOptions::default()).unwrap();
    assert_eq!((doc.width, doc.height), (1000, 500));
    assert_eq!(
        doc.commands[0].bounds(),
        Some(Rect::new(100., 100., 800., 400.))
    );
    let empty = fixture(false, &[(0x103, &[8]), (0x20c, &[-500, 1000])]);
    assert!(matches!(
        parse_metafile(&empty, RenderOptions::default()),
        Err(MetafileError::Unsupported(_))
    ));
}

/// 即使视口显式给出为一，也要保留。固定单位模式不受窗口缩放影响。
#[test]
fn explicit_viewport_and_fixed_mode_win() {
    let bytes = fixture(
        false,
        &[
            (0x103, &[8]),
            (0x20e, &[1, 1]),
            (0x20c, &[100, 200]),
            (0x41b, &[100, 200, 0, 0]),
            (0x103, &[1]),
            (0x41b, &[100, 200, 0, 0]),
        ],
    );
    let doc = parse_metafile(&bytes, RenderOptions::default()).unwrap();
    assert_eq!(doc.commands[0].bounds(), Some(Rect::new(0., 0., 1., 1.)));
    assert_eq!(
        doc.commands[1].bounds(),
        Some(Rect::new(0., 0., 200., 100.))
    );
}

/// 先声明窗口、后指定视口时不能留下推测的宿主宽度。
#[test]
fn later_explicit_viewport_replaces_implicit_bounds() {
    let bytes = fixture(
        false,
        &[
            (0x103, &[8]),
            (0x20c, &[100, 200]),
            (0x20e, &[40, 80]),
            (0x41b, &[100, 200, 0, 0]),
        ],
    );
    let doc = parse_metafile(&bytes, RenderOptions::default()).unwrap();
    assert_eq!(doc.commands[0].bounds(), Some(Rect::new(0., 0., 80., 40.)));
    assert!(doc.width < 100 && doc.height < 50);
}

/// 无源图的 PATCOPY 用选中的画刷覆盖目标并遵守裁剪，跳过源坐标和保留字，不继承 XOR。
#[test]
fn patcopy_uses_selected_brush_and_destination() {
    use metafile_render::{Drawing, render_metafile};
    let bytes = fixture(
        false,
        &[
            (0x20c, &[50, 100]),
            (0x2fc, &[0, 0x3333, 0x0099, 0]),
            (0x12d, &[0]),
            (0x104, &[7]),
            (0x416, &[40, 90, 5, 5]),
            (0x940, &[0x21, 0xf0, 30, 60, -1, 20, 80, 0, 0]),
            (0x61d, &[0x21, 0xf0, 20, 20, 10, 70]),
            (0x940, &[0x29, 0xaa, 0, 0, 0, 10, 10, 0, 0]),
            (0x41b, &[40, 35, 30, 20]),
        ],
    );
    let doc = parse_metafile(&bytes, RenderOptions::default()).unwrap();
    assert_eq!(doc.commands.len(), 3);
    assert_eq!(doc.commands[0].bounds(), Some(Rect::new(0., 0., 80., 20.)));
    assert_eq!(
        doc.commands[1].bounds(),
        Some(Rect::new(70., 10., 90., 30.))
    );
    for (i, cmd) in doc.commands.iter().enumerate() {
        let Drawing::Path(p) = &cmd.drawing else {
            panic!()
        };
        assert_eq!(p.rop2, if i == 2 { 7 } else { 13 });
        assert_eq!(p.stroke, i == 2);
    }
    let png = render_metafile(&bytes, RenderOptions::default()).unwrap();
    let pixels = image::load_from_memory(&png.data).unwrap().to_rgba8();
    for (x, y) in [(20, 10), (75, 15), (85, 22)] {
        assert_eq!(pixels.get_pixel(x, y).0, [51, 51, 153, 255]);
    }
    for (x, y) in [(0, 10), (50, 33), (98, 12)] {
        assert_eq!(pixels.get_pixel(x, y).0[3], 0);
    }
}

/// 有额外 DIB 载荷和需要源像素的操作保持诊断，不能用画刷覆盖原内容。
#[test]
fn source_blits_do_not_become_patcopy() {
    let bytes = fixture(
        false,
        &[
            (0x20c, &[50, 100]),
            (0x41b, &[50, 100, 0, 0]),
            (0x940, &[0x21, 0xf0, 0, 0, 0, 20, 20, 0, 0, 0]),
            (0x940, &[0x20, 0xcc, 0, 0, 0, 20, 20, 0, 0]),
            (0x61d, &[0x20, 0xcc, 20, 20, 0, 0]),
        ],
    );
    let doc = parse_metafile(&bytes, RenderOptions::default()).unwrap();
    assert!(doc.partial);
    assert_eq!(doc.commands.len(), 1);
}

/// 双字节字形的半个字宽可分别落在前导和尾字节上，夹在其中的 ASCII 仍占一个位置。
#[test]
fn dbcs_spacing_and_font_name_follow_the_code_page() {
    use metafile_render::Drawing;
    let bytes = fixture(
        false,
        &[
            (0x20c, &[50, 100]),
            (0x2fb, &[-15, 0, 0, 0, 400, 0, -32768, 0, 0, 0x6082, 0]),
            (0x12d, &[0]),
            (0xa32, &[2, 5, 5, 0, 0x5182, -32191, 0x4f, 7, 6, 9, 13, 0]),
        ],
    );
    let doc = parse_metafile(&bytes, RenderOptions::default()).unwrap();
    let Drawing::Text(t) = &doc.commands[0].drawing else {
        panic!()
    };
    assert_eq!(t.font.face_name, "Ａ");
    assert_eq!(t.text, "２A０");
    assert_eq!(t.positions, [(5., 2.), (18., 2.), (27., 2.)]);
    assert_eq!(t.advance_end, Some((40., 2.)));
}

/// 构造单色图刷，顶行首列置一，其余行均为另一种颜色。
fn mono_tile(style: i16) -> Vec<i16> {
    let mut values = vec![
        style, 0, 40, 0, 8, 0, 8, 0, 1, 1, 0, 0, 32, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 0,
    ];
    values.extend([0; 14]);
    values.extend([128, 0]);
    values
}

/// 同一单色画刷跨多次调用时在绘制时刻取色，图案方向一致且不覆盖已选择的对象。
#[test]
fn monochrome_brush_is_resolved_per_draw() {
    use metafile_render::{Drawing, MetafileOutputFormat, render_metafile};
    let bytes = fixture(
        false,
        &[
            (0x20c, &[32, 64]),
            (0x142, &mono_tile(3)),
            (0x12d, &[0]),
            (0x209, &[255, 0]),
            (0x201, &[0, 255]),
            (0x61d, &[0x21, 0xf0, 32, 32, 0, 0]),
            (0x209, &[-256, 0]),
            (0x61d, &[0x21, 0xf0, 32, 32, 0, 32]),
        ],
    );
    let doc = parse_metafile(&bytes, RenderOptions::default()).unwrap();
    let Drawing::Path(p) = &doc.commands[0].drawing else {
        panic!()
    };
    assert_eq!(p.brush.kind, "pattern");
    let data = p.brush.pattern.as_deref().unwrap();
    assert_eq!(&data[40..48], [0, 0, 255, 0, 255, 0, 0, 0]);
    let png = render_metafile(&bytes, RenderOptions::default()).unwrap();
    let pixels = image::load_from_memory(&png.data).unwrap().to_rgba8();
    assert_eq!(pixels.get_pixel(12, 12).0, [255, 0, 0, 255]);
    assert_eq!(pixels.get_pixel(44, 12).0, [0, 255, 0, 255]);
    assert!(pixels.get_pixel(8, 8).0[2] > 140);
    assert!(pixels.get_pixel(8, 15).0[2] < 50);
    let svg = render_metafile(
        &bytes,
        RenderOptions {
            output_format: MetafileOutputFormat::Svg,
            ..Default::default()
        },
    )
    .unwrap();
    let source = String::from_utf8(svg.data).unwrap();
    assert_eq!(source.matches("<image ").count(), 2);
    assert!(!source.contains("<pattern "));
    assert_eq!(source.matches("url(#metafile-render-clip-").count(), 2);
}

/// 真彩 DIB 画刷保留文件的 RGB 表，遇到无法绘制的调色板和图案时仍占用对象槽。
#[test]
fn explicit_brush_palette_and_unsupported_objects_keep_handles() {
    use metafile_render::Drawing;
    let bytes = fixture(
        false,
        &[
            (0x20c, &[32, 64]),
            (0xf7, &[0x300, 1, 0, 0]),
            (0x142, &[5, 0, 12, 0]),
            (0x142, &mono_tile(5)),
            (0x12d, &[2]),
            (0x209, &[255, 0]),
            (0x61d, &[0x21, 0xf0, 32, 32, 0, 0]),
        ],
    );
    let doc = parse_metafile(&bytes, RenderOptions::default()).unwrap();
    assert!(doc.partial);
    let Drawing::Path(p) = &doc.commands[0].drawing else {
        panic!()
    };
    let data = p.brush.pattern.as_deref().unwrap();
    assert_eq!(&data[40..48], [0, 0, 0, 0, 255, 0, 0, 0]);
}

/// 同向双环必须按奇偶规则挖孔。旧版 SVG 消费方不接受 clip-rule，应复用正确的栅格图。
#[test]
fn compound_pattern_clip_keeps_hole() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use metafile_render::{MetafileOutputFormat, render_metafile};
    let bytes = fixture(
        false,
        &[
            (0x20c, &[64, 64]),
            (0x142, &mono_tile(5)),
            (0x12d, &[0]),
            (
                0x538,
                &[
                    2, 4, 4, 4, 4, 60, 4, 60, 60, 4, 60, 16, 16, 48, 16, 48, 48, 16, 48,
                ],
            ),
        ],
    );
    let svg = render_metafile(
        &bytes,
        RenderOptions {
            output_format: MetafileOutputFormat::Svg,
            ..Default::default()
        },
    )
    .unwrap();
    let source = String::from_utf8(svg.data).unwrap();
    assert!(!source.contains("<clipPath"));
    let image = source
        .split_once("href=\"data:image/png;base64,")
        .unwrap()
        .1;
    let png = STANDARD.decode(image.split_once('"').unwrap().0).unwrap();
    let pixels = image::load_from_memory(&png).unwrap().to_rgba8();
    assert_eq!(pixels.get_pixel(32, 32).0[3], 0);
    assert_eq!(pixels.get_pixel(10, 10).0[3], 255);
}
