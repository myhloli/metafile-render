use serde::Serialize;
use std::str::FromStr;

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum MetafileError {
    #[error("{0}")]
    Malformed(String),
    #[error("{0}")]
    ResourceLimit(String),
    #[error("{0}")]
    Unsupported(String),
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Encode(String),
}
impl MetafileError {
    /// 转为稳定错误码，调用方无需匹配错误消息。
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Malformed(_) => "malformed",
            Self::ResourceLimit(_) => "resource_limit",
            Self::Unsupported(_) => "unsupported",
            Self::Invalid(_) => "invalid_argument",
            Self::Encode(_) => "metafile_error",
        }
    }
}
pub type Result<T> = std::result::Result<T, MetafileError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MetafileSourceFormat {
    Wmf,
    Emf,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MetafileBackend {
    #[default]
    Auto,
    Replay,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MetafileOutputFormat {
    #[default]
    Png,
    Jpeg,
    Webp,
    Svg,
}
impl MetafileOutputFormat {
    /// 返回与真实编码对应的媒体类型。
    pub const fn media_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Svg => "image/svg+xml",
        }
    }
}
impl FromStr for MetafileOutputFormat {
    type Err = MetafileError;
    /// 解析公开 API 的四个输出名称。CLI 单独处理文件后缀。
    fn from_str(value: &str) -> Result<Self> {
        match value {
            "png" => Ok(Self::Png),
            "jpeg" => Ok(Self::Jpeg),
            "webp" => Ok(Self::Webp),
            "svg" => Ok(Self::Svg),
            _ => Err(MetafileError::Invalid(format!(
                "unsupported metafile output format: {value}"
            ))),
        }
    }
}
impl FromStr for MetafileBackend {
    type Err = MetafileError;
    /// 解析显式请求的回放模式。
    fn from_str(value: &str) -> Result<Self> {
        match value {
            "auto" => Ok(Self::Auto),
            "replay" => Ok(Self::Replay),
            _ => Err(MetafileError::Invalid(format!(
                "unsupported metafile backend: {value}"
            ))),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EmfPlusMode {
    None,
    Dual,
    Only,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DiagnosticLevel {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct RecordLocation {
    pub record_type: Option<u32>,
    pub record_index: Option<usize>,
    pub offset: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MetafileDiagnostic {
    pub code: &'static str,
    pub level: DiagnosticLevel,
    pub message: String,
    #[serde(flatten)]
    pub location: RecordLocation,
}
#[derive(Debug, Clone, Serialize)]
pub struct MetafileRenderResult {
    #[serde(skip)]
    pub data: Vec<u8>,
    pub output_format: MetafileOutputFormat,
    pub media_type: &'static str,
    pub width: u32,
    pub height: u32,
    pub source_format: MetafileSourceFormat,
    pub emfplus_mode: EmfPlusMode,
    pub partial: bool,
    pub diagnostics: Vec<MetafileDiagnostic>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderOptions {
    pub output_format: MetafileOutputFormat,
    pub dpi: u32,
    pub size_hint: Option<(u64, u64)>,
    pub backend: MetafileBackend,
}
impl Default for RenderOptions {
    /// 缺省以 200 DPI 输出透明 PNG。
    fn default() -> Self {
        Self {
            output_format: MetafileOutputFormat::Png,
            dpi: 200,
            size_hint: None,
            backend: MetafileBackend::Auto,
        }
    }
}
