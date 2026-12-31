//! 连续字节 ROP 内核；输出直接写入 Python bytes，避免逐字节对象与中间副本。

use pyo3::prelude::*;
use pyo3::types::PyBytes;

use metafile_render::kernels::{fill_bytes, Operation};

/// 一次分配最终 bytes，释放 GIL 后只访问存活的不可变输入与独占输出切片。
#[pyfunction]
pub(crate) fn bitwise_channel_bytes<'py>(
    py: Python<'py>,
    destination: &[u8],
    source: &[u8],
    operation: &str,
) -> PyResult<Bound<'py, PyBytes>> {
    let operation = Operation::parse(operation);
    let size = operation.output_size(destination, source);
    PyBytes::new_with(py, size, |output| {
        // new_with 持有尚未返回的 bytes；此时没有其他 Python 引用可读写其缓冲区。
        py.detach(|| fill_bytes(output, destination, source, operation));
        Ok(())
    })
}
