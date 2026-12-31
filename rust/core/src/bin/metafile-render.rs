//! 独立命令行与 Python 包共用 Rust 引擎，输入和输出均不依赖 Python。
use clap::{CommandFactory, Parser, error::ErrorKind};
use metafile_render::{
    DiagnosticLevel, MetafileOutputFormat, RenderOptions, limits::MAX_METAFILE_BYTES,
    render_metafile,
};
use std::{
    error::Error,
    fs::File,
    io::{Read, Write},
    path::PathBuf,
    process::ExitCode,
};

#[derive(Parser)]
#[command(
    name = "metafile-render",
    version,
    about = "Render WMF/EMF to SVG, PNG, JPEG or WebP."
)]
struct Args {
    #[arg(help = "Input WMF or EMF file")]
    input: PathBuf,
    #[arg(short, long, help = "Output .svg, .png, .jpg, .jpeg or .webp file")]
    output: PathBuf,
    #[arg(long,default_value="200",value_parser=clap::value_parser!(u32).range(1..=1200))]
    dpi: u32,
    #[arg(long,num_args=2,value_names=["WIDTH","HEIGHT"],value_parser=clap::value_parser!(u64).range(1..))]
    size: Option<Vec<u64>>,
    #[arg(long,default_value="auto",value_parser=["auto","replay"])]
    backend: String,
    #[arg(long, help = "Replace an existing output file")]
    force: bool,
}

/// 让错误的参数或同路径请求沿用退出码 2。
fn usage(message: &str) -> ! {
    Args::command()
        .error(ErrorKind::ValueValidation, message)
        .exit()
}

/// 限量读取，校验硬链接和符号链接，在同目录原子安装完成的输出。
fn convert(args: Args) -> Result<(), Box<dyn Error>> {
    use MetafileOutputFormat::*;
    let format = match args
        .output
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "svg" => Svg,
        "png" => Png,
        "jpg" | "jpeg" => Jpeg,
        "webp" => Webp,
        _ => usage("output extension must be .svg, .png, .jpg, .jpeg or .webp"),
    };
    let exists = args.output.try_exists()?;
    if args.input == args.output || (exists && same_file::is_same_file(&args.input, &args.output)?)
    {
        usage("input and output must refer to different files");
    }
    if !args.force && (exists || args.output.is_symlink()) {
        return Err(format!(
            "output already exists: {}; use --force to replace it",
            args.output.display()
        )
        .into());
    }
    let mut input = Vec::new();
    File::open(&args.input)?
        .take((MAX_METAFILE_BYTES + 1) as u64)
        .read_to_end(&mut input)?;
    let options = RenderOptions {
        output_format: format,
        dpi: args.dpi,
        size_hint: args.size.map(|v| (v[0], v[1])),
        backend: args.backend.parse()?,
    };
    let result = render_metafile(&input, options)?;
    let dir = args
        .output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(&result.data)?;
    tmp.flush()?;
    if args.force {
        tmp.persist(args.output)?;
    } else {
        tmp.persist_noclobber(args.output)?;
    }
    if result.partial {
        eprintln!("metafile-render: partial rendering");
    }
    for diagnostic in result.diagnostics {
        let level = match diagnostic.level {
            DiagnosticLevel::Info => "info",
            DiagnosticLevel::Warning => "warning",
            DiagnosticLevel::Error => "error",
        };
        eprintln!(
            "metafile-render: {level} [{}] {}",
            diagnostic.code, diagnostic.message
        );
    }
    Ok(())
}

/// 仅成功写出完整文件后返回 0，转换或 I/O 异常返回 1。
fn main() -> ExitCode {
    match convert(Args::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("metafile-render: {e}");
            ExitCode::FAILURE
        }
    }
}
