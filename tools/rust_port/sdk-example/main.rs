use metafile_render::{MetafileOutputFormat, RenderOptions, render_metafile};
use std::io::Write;

/// 从文件加载原图，将结果写到新文件，并向调用者报告部分渲染及对应记录。
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let [source, target] = args.as_slice() else {
        return Err("用法 metafile-consumer 输入图元 输出.svg".into());
    };
    let input = std::fs::read(source)?;
    let options = RenderOptions {
        output_format: MetafileOutputFormat::Svg,
        ..Default::default()
    };
    let result = render_metafile(&input, options)?;
    println!(
        "{:?} {} × {} partial={}",
        result.source_format, result.width, result.height, result.partial
    );
    for issue in &result.diagnostics {
        eprintln!("{} {:?} {}", issue.code, issue.location, issue.message);
    }
    std::fs::File::create_new(target)?.write_all(&result.data)?;
    Ok(())
}
