//! CPython ABI3 适配层，借用不可变输入并在释放 GIL 后调用独立 Rust 库。
mod rop;
use metafile_render::{
    kernels::{decode_transform_impl, MappedPoints, Matrix, PointError},
    MetafileError, RenderOptions,
};
use pyo3::{
    exceptions::{PyMemoryError, PyRuntimeError, PyValueError},
    prelude::*,
    types::PyBytes,
};
use std::sync::atomic::{AtomicUsize, Ordering};

static RENDERS: AtomicUsize = AtomicUsize::new(0);

/// 在绑定边界保留原始错误码和信息，由 Python 转换为原有异常类。
fn render_error(e: MetafileError) -> PyErr {
    PyValueError::new_err((e.code(), e.to_string()))
}

/// 从不可变输入一次生成最终结果，元数据不包含图片的数值数组。
#[pyfunction]
fn render<'py>(
    py: Python<'py>,
    data: &[u8],
    output_format: &str,
    dpi: u32,
    backend: &str,
    size_hint: Option<(u64, u64)>,
) -> PyResult<(Bound<'py, PyBytes>, String)> {
    let opts = RenderOptions {
        output_format: output_format.parse().map_err(render_error)?,
        dpi,
        size_hint,
        backend: backend.parse().map_err(render_error)?,
    };
    let out = py
        .detach(|| metafile_render::render_metafile(data, opts))
        .map_err(render_error)?;
    RENDERS.fetch_add(1, Ordering::Relaxed);
    let meta = serde_json::to_string(&out).map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
    Ok((PyBytes::new(py, &out.data), meta))
}

/// 只为开发工具导出解析结果，常规渲染完全在 Rust 内消费图元指令。
#[pyfunction]
fn parse(py: Python<'_>, data: &[u8], dpi: u32, size_hint: Option<(u64, u64)>) -> PyResult<String> {
    let opts = RenderOptions {
        dpi,
        size_hint,
        ..Default::default()
    };
    py.detach(|| {
        let doc = metafile_render::parse_metafile(data, opts).map_err(render_error)?;
        serde_json::to_string(&doc).map_err(|e| PyRuntimeError::new_err(e.to_string()))
    })
}

/// 报告已经成功返回的原生渲染次数，便于独立进程验收。
#[pyfunction]
fn render_count() -> usize {
    RENDERS.load(Ordering::Relaxed)
}

/// 将内部校验失败转换成内部接口异常，保留既有异常种类。
fn point_error(error: PointError) -> PyErr {
    match error {
        PointError::Count => PyValueError::new_err("point count exceeds native limit"),
        PointError::Boundary => PyValueError::new_err("point array exceeds byte boundary"),
        PointError::Matrix => PyValueError::new_err("matrix exceeds coordinate budget"),
        PointError::Coordinate => PyValueError::new_err("mapped point exceeds coordinate budget"),
        PointError::Allocation => PyMemoryError::new_err("cannot allocate mapped points"),
    }
}

/// 一次越过绑定边界处理完整点列，返回已校验坐标与最后一个逻辑点。
#[pyfunction]
fn decode_transform_points(
    py: Python<'_>,
    data: &[u8],
    offset: usize,
    count: usize,
    compact: bool,
    matrix: Matrix,
) -> PyResult<MappedPoints> {
    // data 借用不可变 Python bytes，释放 GIL 期间调用栈仍持有其所有权。
    py.detach(|| decode_transform_impl(data, offset, count, compact, matrix))
        .map_err(point_error)
}

/// 注册点列、ROP 内核与接口身份，确保加载器和发行物可核验。
#[pymodule]
fn _metafile_points(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add("PROTOCOL_VERSION", 4)?;
    module.add_function(wrap_pyfunction!(render, module)?)?;
    module.add_function(wrap_pyfunction!(parse, module)?)?;
    module.add_function(wrap_pyfunction!(render_count, module)?)?;
    module.add(
        "BUILD_PROFILE",
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
    )?;
    module.add_function(wrap_pyfunction!(decode_transform_points, module)?)?;
    module.add_function(wrap_pyfunction!(rop::bitwise_channel_bytes, module)?)?;
    Ok(())
}
