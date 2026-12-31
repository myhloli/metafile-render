//! 通过实际子进程验证独立 CLI 的文件边界和错误状态。
#![cfg(feature = "cli")]
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{fs, path::Path, process::Command};

/// 只使用冻结样本，子进程不从 PATH 搜索转换工具。
fn run(dir: &Path, args: &[&str]) -> i32 {
    Command::new(env!("CARGO_BIN_EXE_metafile-render"))
        .args(args)
        .current_dir(dir)
        .env("PATH", "")
        .output()
        .unwrap()
        .status
        .code()
        .unwrap()
}

/// 文件转换、覆盖、错误输入和硬链接保护应当共用原子写入策略。
#[test]
fn atomic_install_and_aliases() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let data: serde_json::Value =
        serde_json::from_str(include_str!("v042.jsonl").lines().next().unwrap()).unwrap();
    let wmf = STANDARD.decode(data["data"].as_str().unwrap()).unwrap();
    fs::write(dir.join("a.wmf"), &wmf).unwrap();
    let png = dir.join("b.png");
    let args = ["a.wmf", "-o", "b.png", "--size", "48", "21"];
    assert_eq!(run(dir, &args), 0);
    assert_eq!(image::image_dimensions(&png).unwrap(), (48, 21));
    fs::write(&png, b"previous").unwrap();
    assert_eq!(run(dir, &args), 1);
    assert_eq!(fs::read(&png).unwrap(), b"previous");
    assert_eq!(run(dir, &["a.wmf", "-o", "b.png", "--force"]), 0);
    let result = fs::read(&png).unwrap();
    assert!(result.starts_with(b"\x89PNG"));
    fs::hard_link(dir.join("a.wmf"), dir.join("alias.jpg")).unwrap();
    assert_eq!(run(dir, &["a.wmf", "-o", "alias.jpg", "--force"]), 2);
    assert_eq!(fs::read(dir.join("a.wmf")).unwrap(), wmf);
    fs::write(dir.join("bad.emf"), b"broken").unwrap();
    assert_eq!(run(dir, &["bad.emf", "-o", "b.png", "--force"]), 1);
    assert_eq!(fs::read(&png).unwrap(), result);
    assert_eq!(fs::read_dir(dir).unwrap().count(), 4);
}

/// 参数错误应在读取文件前被拒绝。
#[test]
fn invalid_options() {
    let tmp = tempfile::tempdir().unwrap();
    for args in [
        &["missing", "-o", "a.png", "--size", "0", "10"][..],
        &["missing", "-o", "a.png", "--dpi", "1201"],
        &["missing", "-o", "a.gif"],
        &["missing", "-o", "a.png", "--backend", "gdi"],
    ] {
        assert_eq!(run(tmp.path(), args), 2);
    }
}
