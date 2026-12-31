# Metafile Render 1.0 Rust 迁移与验收

以 metafile-render v0.4.2（提交 6d1f5172897068212e3c25521a84416f76ed5a75）为基准，验证 Rust 核心、命令行和 Python 绑定。以下记录保留迁移期间的构建版本、测试条件及差异。正式发行物与校验值见 [1.0.0 发布页](https://github.com/myhloli/metafile-render/releases/tag/v1.0.0)。

1. 用 tools/rust_port/setup.sh 重建 90 份去重输入，开发参照记录逐条命令、诊断、错误、四种输出及耗时，输出仅写到 review-artifacts/rust-port。
2. 安全读取 WMF、EMF 及 EMF+，移植图形状态、剪裁、映射、路径、文字、位图、对象、ROP、资源限额和诊断。Dual 优先沿用 GDI，缺少普通绘制流时使用 EMF+。Only 处理 EMF+ 及 GetDC。
3. 统一回放至 SVG、PNG、JPEG 与 WebP。SVG 包含可供 Office 离线提取的 PNG fallback。保留尺寸策略、透明度、字形处理，纯 Rust 编解码。首版 macOS ARM64 使用跨平台 replay，按独立库的要求移除仅在 Windows 可用的 Pillow GDI 分支。
4. 验证四种输出、原版拒绝、生成和历史样本、真实图元。差异按路径、文字、诊断、画面分别处理。

## 独立仓库边界

rust/core 提供纯 Rust crate 和 CLI。rust/src 使用 PyO3 提供 ABI3 薄绑定。Python 负责已有类型、参数及异常映射，运行时无需 Pillow、pyclipper 或 GDI。auto 和 replay 统一使用 Rust 引擎。下游 Rust 项目可以关闭默认 CLI 特性，只链接核心库。

## 首次迁移记录

下面记录首轮移植如何对齐原始结果，方便重建参照。视口和笔刷修正之前的候选、差分、性能和产物保存在 `review-artifacts/rust-port/before-viewport`。当前实现的验收结果见下节。

- 已固定 v0.4.2 及 Git 对象，原始 Python 源码和原扩展均保存在本地 review-artifacts/rust-port/source。独立收集的 90 份输入、360 份输出尝试和 3374 项指令见同目录 corpus 和 reference。完整 64，部分 17，拒绝 9。
- 已覆盖 WMF、EMF、EMF+ Only、Dual、GetDC、DIB、对象和诊断预算。90 份输入的解析差分匹配，3374 条指令和 9 份拒绝均符合参照。89 份逐字段含二进制摘要相等，1 份内嵌的两张 PNG 压缩字节不同，RGBA 逐像素相同。证据见 ir-diff.json。
- Rust 全部渲染路径、Rust CLI 与 PyO3 协议 4 已接通。移除产品内 Python 回放和 GDI 分支，保留公开 API、错误、诊断和开发者只读命令快照。CPython 3.14.4 在无 Pillow、pyclipper、DocVortex 的环境中从 sdist 构建并安装 ABI3 wheel，通过四格式 API、CLI 检查，见 current-stage 指向的 installed/report.json。
- 旧版原生套件 837 通过，5 跳过。collect_tests.py 采集 647 个去重二进制，以标准二元组尺寸 (128,96) 重放。比较清单时如直接把 JSON 数组传给旧版会误触发等尺寸缩放，原始报告另存为 generated-run/list-typed-invalid-reference。修正参数，不改旧版逻辑。定位并修复退化 PolylineTo 的诊断计数和 BASIC 字体逐字进位。generated-run 目录下 647 项解析匹配，2588 项结果的协议、拒绝行为和 SVG 向量标记匹配。

## 本机验收结果

下文描述 1.0.0 发版前的本地原型，构建时仍使用旧版本号。固定参照使用相同 CPU、字体和 BASIC 文字排版环境。独立 Rust 消费工程关闭默认功能，在全新 target 目录离线构建。PATH 清空运行，动态链接仅有 libSystem。其 SVG 和独立 CLI 生成的内容都与 Rust 差分程序逐字节一致。没有把 Python 绑定或命令行依赖带入库。

- 20 个 Rust 单元测试、2 个 CLI 集成测试、2 个契约测试和 10 个视口与回放测试通过。契约测试中保留 631 个旧版合成输入的命令数、公开结果、拒绝、诊断指纹，共 2524 个渲染断言。跨平台测试中只过滤系统字体替换信息，本机严格差分保留全部诊断。另 16 个原生 GDI+ 或第三方图标样本参加本机对照和 Python 测试。已删除的 Python 私有回放模块对应的内部测试由 Rust 测试及旧套件采集重放覆盖，测试计数不可与旧套件直接相加。
- 本机新 Python 套件通过 442 项。Rust fmt、clippy、无默认特性编译、ruff、mypy、twine 与单 wheel 验证通过。sdist 在隔离目录回建同一份 cp311-abi3 wheel。CPython 3.11、3.12、3.13、3.14 分别在无 Pillow、pyclipper 和 DocVortex 的空环境安装，四种格式的 API 和 Python CLI 逐字节一致。3.14 上逐字段比较 737 个解析、2948 个 Python 渲染及 360 个隐藏 PATH 的独立 CLI 调用，返回值、错误及图片与 Rust SDK 一致。未做其他平台的执行验收。
- 原版和 Rust 对同一输入分别解析。主语料 90 项中 74 项逐字段相同，1 项仅有等像素 PNG 压缩差别，15 项按图核实。生成集 647 项中 640 项逐字段相同，5 项仅有等像素 PNG 压缩差别，另 2 项是同两幅 DIB 图案以 128 × 96 再次运行。Rust 分别产生 3421 和 464 条绘制指令。2948 次四格式渲染中，2880 次沿用原版的输出或拒绝契约，68 次按下述修正逐项检查。
- 四种格式在主语料各有 63 个完整结果、18 个部分结果、9 个拒绝。生成集 PNG、JPEG、WebP 各有 105 个完整结果、70 个部分结果、472 个拒绝，SVG 另有两个按原版拒绝的输入。部分结果仍携带诊断，下游可以按场景决定是否采用。

### 图面与指令差异

[逐项裁决](../tools/rust_port/viewport-macos-arm64.json)保存输入摘要、尺寸选项、两版绘制指令摘要、四种输出文件及结果字段的摘要和判定理由。每次回放须按同一组输入和选项重新匹配。例图同时检查 SVG 中的向量节点和内嵌的离线 PNG，避免只看其中一层。改变原始指令、SVG 字节或 partial 字段的反例均被拒绝。

- WMF 在没有宿主视口时使用有效逻辑窗口或 placeable 外框，保留翻转方向。尺寸图从 3 × 2 恢复为 2600 × 1900，流程图从 16 × 2 恢复为 4600 × 1918。核对边线、文字、方向和长宽比。参见 [WMF 映射](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-wmf/2678f2fe-df2e-489d-83db-713a9f6397de)。
- 甘特图的蓝色表头来自 [PATBLT](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-wmf/00e25092-a0d3-4b39-a0cf-ab49be6dddcd) 等操作的选中画刷。回放后复核白色标题和日文间距。单色与 DIB 画刷按裁剪范围铺设，SVG 保留独立文字。Dual 图元有普通绘制流时沿用该流，其中一例在支持 EMF+ 的阅读器显示红色，本实现按 GDI 中的黑白 DIB 绘制。
- 只有 EMF+ 画面的 Dual 文件按物理外框呈现。先按[分段对象](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-emfplus/978404e2-c994-4e60-bade-cb6ab78e7ffc)协议拼接，再限制嵌入层数、图像数量和工作量。核对原先空白的嵌套图表、百分比、标签及同心椭圆渐变。复杂渐变与部分 GDI+ 记录仍有近似或未覆盖项。
- 按字符集解码字体名和多字节日文，按 [Adobe Symbol 映射表](https://unicode.org/Public/MAPPINGS/VENDORS/ADOBE/symbol.txt)恢复希腊字母、乘号与括号组件。macOS 使用系统字体补足中文及半角假名。主语料在常规环境和隔离用户目录重放，结果一致。系统字体有别的平台需单独验收。

下表只列沿用原契约且有画面的结果。黑白底误差按 8 位通道的 0 到 255 标度计算。SVG 栏比较内嵌 PNG，XML 与可见向量图另行核实。

|样本|格式|解码成功|像素完全一致|黑白底可见 MAE 均值|单图最高均值|
|---|---|---:|---:|---:|---:|
|主语料|PNG|66|56|0.001579|0.028596|
|主语料|SVG|66|56|0.001860|0.042680|
|主语料|JPEG|66|56|0.011496|0.235595|
|主语料|WEBP|66|56|0.004171|0.074679|
|生成集|PNG|173|96|0.002799|0.076579|
|生成集|SVG|171|96|0.002441|0.064453|
|生成集|JPEG|173|97|0.015912|0.233398|
|生成集|WEBP|173|100|0.009336|0.098904|

主语料 40 份和生成集 301 份图像的像素差异对应[原有的逐图记录](../tools/rust_port/visual-macos-arm64.json)。主要涉及文字边缘、退化共线描边和局部取整。少数替代字形边缘和两个 Office 小图标有大于 90 的局部通道差异，已对照原图核实。再有变化必须重新检查，不能仅凭全图均值放行。

## 复现

`review-artifacts/rust-port` 保存本次参照、候选、对照图和报告。`current-stage` 指向本次隔离安装目录。`local-macos-arm64` 有 CLI、wheel、声明、校验和。`previous-build` 备份了本机旧构建产物。在新的工作副本采集参照时，`ORACLE` 需指向已安装 v0.4.2 原始扩展、DocVortex v0.11.2、旧测试依赖的隔离环境父目录，包含 `venv` 和 `source/demo`。后者仅用于收集 Office 中的图元。绑定和 Rust 库均无此依赖。重复验证只需重放候选并执行差分，参照目录禁止覆盖。

```sh
PY="$ORACLE/venv/bin/python"
R="$PWD/review-artifacts/rust-port"
tools/rust_port/setup.sh "$ORACLE"
"$PY" -IB tools/rust_port/oracle.py
PATH="$(dirname "$PY"):$PATH" PYTHONPATH="$R/source/src" "$PY" -B tools/rust_port/collect_tests.py
MF_SUITE=generated "$PY" -IB tools/rust_port/oracle.py
cargo test --manifest-path rust/Cargo.toml --locked --release -p metafile-render
cargo build --manifest-path rust/Cargo.toml --locked --release -p metafile-render
for suite in real generated; do
    export MF_SUITE="$suite"
    target="$R"
    if test "$suite" = generated; then target="$R/generated-run"; fi
    cargo run --manifest-path rust/Cargo.toml --release --locked -p metafile-render --example replay -- "$target/corpus" "$target/candidate" --render
    "$PY" -IB tools/rust_port/compare_ir.py --reviewed
    "$PY" -IB tools/rust_port/compare_render.py --reviewed --sheets
done
unset MF_SUITE
stage=$(mktemp -d "$R/wheels.XXXXX")
echo "$stage" >"$R/current-stage"
MACOSX_DEPLOYMENT_TARGET=14.0 python -m build -o "$stage/dist"
uv venv --python "$PY" "$stage/venv"
uv pip install --python "$stage/venv/bin/python" --no-deps "$stage"/dist/*.whl
"$stage/venv/bin/python" -IB tools/verify_installation.py --output "$stage/installed"
"$stage/venv/bin/python" -IB tools/rust_port/verify_bindings.py
"$PY" -IB tools/rust_port/perf.py --both-orders
```

## 性能对照

同机 macOS ARM64、CPython 3.14.4。每次使用独立进程，装入 90 份输入后先预热一次，再执行三轮并取中位数。RSS 为完整进程高水位。每种格式均更换两版的执行顺序再测一次。仅代表本次输入及环境，原始记录见 performance.json。

|输出|先运行|旧版秒数|新绑定秒数|耗时变化|旧版 MiB|新绑定 MiB|RSS 变化|
|---|---|---:|---:|---:|---:|---:|---:|
|svg|旧版|3.105|1.002|-67.7%|523.7|380.2|-27.4%|
|svg|新绑定|3.108|0.997|-67.9%|526.7|380.4|-27.8%|
|png|旧版|3.603|1.487|-58.7%|536.8|391.4|-27.1%|
|png|新绑定|3.576|1.494|-58.2%|533.0|391.2|-26.6%|
|jpeg|旧版|3.435|1.245|-63.8%|544.7|405.7|-25.5%|
|jpeg|新绑定|3.434|1.242|-63.8%|545.3|405.6|-25.6%|
|webp|旧版|4.051|1.638|-59.6%|599.1|404.9|-32.4%|
|webp|新绑定|4.050|1.647|-59.3%|598.9|405.0|-32.4%|

两种运行顺序下，四种格式的耗时均减少 58% 至 68%，RSS 减少 25.5% 至 32.4%。样本包含恢复到正常视口的大幅图片和原先为空白的图表。本表仅反映独立库的 Python 调用，DocVortex 端到端性能单独测量。

## Office 只读集成

Rust SDK 增加 identify_metafile 和 wmf_comments。前者只判别签名，后者按记录顺序借用 MFCOMMENT 数据，检查头部、偏移、声明长度、EOF、填充和记录预算，不要求 placeable 外层能绘制。宿主可以收紧记录数。具体应用的元数据解码由调用方负责，不在图形库中加入 Office 协议。签名判别和只读提取均有独立测试，计入上面的合计。

## 独立 Rust 离线包

不需要安装 Python 便可编译和使用 Rust 库，也可单独运行命令行。解压后，在包根目录按 README.md 校验文件和构建示例。示例用同一个 WMF 分别从 Rust API 和命令行输出 SVG 和 PNG。另提供 Python wheel，安装绑定时不需要该源码包。

本机目录为 `review-artifacts/rust-port/standalone-sdk`。`metafile-render-sdk-0.4.2.tar.gz` 含 8,130 个受检文件及清单，压缩后 24,019,756 字节，SHA-256 为 `9ca60889a973f83481485c6c242543f696e089ac181fd7bd16deac276ac72d62`。独立工作区只保留 `rust/core`，129 个依赖的版本、来源和校验值均与原工作区一致，含 CLI、测试和示例用到的依赖。应用关闭默认特性后，依赖树不包含 CLI 的 clap、PyO3 或 DocVortex。

可从已准备好 Cargo 依赖缓存的开发机复建。以下脚本只负责组装目录与归档。运行时无需打包工具。

```sh
dest=$(mktemp -d)
python3 tools/rust_port/package_sdk.py "$dest"
cd "$dest"
shasum -a 256 -c metafile-render-sdk-0.4.2.tar.gz.sha256
```

- 从新目录重建的归档与交付归档字节一致。解压到带中文和空格的目录，在 macOS ARM64 上禁止网络、工作区及默认 Cargo 缓存的访问，分别以 Rust 1.98.1 和 1.100.0 构建。各通过 34 项测试。另在包外使用随包的 Cargo 配置新建应用，两个版本的示例输出相同。
- 在空 PATH 中只放行受测可执行文件。90 份真实和 647 份生成输入重新解析、回放。从 2,948 项记录中仅排除耗时，结果、诊断和失败均与已核验的同版 Rust 实现相同。1,022 张成功图片以及指令、内嵌像素文件逐字节一致。原 Python 版与 Rust 的行为差异仍以上方的图面记录为准。
- 额外建立 4 个隔离环境，在 CPython 3.11.15、3.12.9、3.13.13 和 3.14.4 上分别离线安装同一份本机 wheel，全程不装 Pillow、pyclipper 或 DocVortex。各自对照来自上述归档的 737 项解析和 2,948 项结果，3.14.4 再验 360 项命令行调用。见 `proof.json`、`wheels.json`、`external.log` 及 `rust100.txt` 所指目录。

### 可直接试用的本机套件

`standalone-sdk/delivery/metafile-render-0.4.2-local-macos-arm64.tar.gz` 把同一份独立 SDK、ARM64 命令行、可选的 ABI3 wheel、声明和示例图形放在一起。归档 29,198,550 字节，SHA-256 为 `deba33764551889823f99df5cdf22467bcd75486566f177606adf7de5bc2dd74`。这是本地测试构建，直接使用随包 wheel，不能按版本号从公共索引取得本次改动。

将归档解压到新目录，逐段执行其中 README.md 的命令，禁止网络和工作区访问，使用新的 Cargo、Python 环境。首次让沙箱通过系统 shell 调用底层编译器时，动态库搜索路径被清除，rust-objcopy 无法打开工具链的 LLVM 动态库。按 rustup 通常提供的路径在 shell 内为验证进程设置同一版工具链的库目录，重新从归档执行，没有警告。两次独立编译均成功，CLI、示例应用和本地绑定生成的 SVG 完全相同，PNG 与单独验收过的 SDK 命令行字节相同。记录见 `delivery/verify.log` 和 `delivery/verify-direct.log`。
