use thiserror::Error;

/// CLI / MCP 共通のエラー（全製品で共有する）。終了コードと JSON のエラーコードはここで決まる。
#[derive(Debug, Error)]
pub enum Error {
    #[error("{0}")]
    DeviceNotFound(String),
    #[error("{0}")]
    AmbiguousDevice(String),
    #[error("{0}")]
    InvalidArgument(String),
    /// ADIR01P: 指定した信号が信号ファイルにない
    #[error("{0}")]
    SignalNotFound(String),
    /// ADIR01P: 信号ファイルが読めない・形式が不正
    #[error("{0}")]
    SignalFile(String),
    #[error("{0}")]
    Rejected(String),
    #[error("{0}")]
    Timeout(String),
    #[error("{0}")]
    Communication(String),
    #[error("中断されました")]
    Interrupted,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn exit_code(&self) -> i32 {
        match self {
            Error::DeviceNotFound(_) => 1,
            Error::AmbiguousDevice(_)
            | Error::InvalidArgument(_)
            | Error::SignalNotFound(_)
            | Error::SignalFile(_) => 2,
            Error::Rejected(_) => 3,
            Error::Timeout(_) | Error::Communication(_) => 4,
            Error::Interrupted => 130,
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Error::DeviceNotFound(_) => "DEVICE_NOT_FOUND",
            Error::AmbiguousDevice(_) => "AMBIGUOUS_DEVICE",
            Error::InvalidArgument(_) => "INVALID_ARGUMENT",
            Error::SignalNotFound(_) => "SIGNAL_NOT_FOUND",
            Error::SignalFile(_) => "SIGNAL_FILE_ERROR",
            Error::Rejected(_) => "DEVICE_REJECTED",
            Error::Timeout(_) => "TIMEOUT",
            Error::Communication(_) => "COMMUNICATION_ERROR",
            Error::Interrupted => "INTERRUPTED",
        }
    }

    /// `--json` やツールの結果に入れる形
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({"error": {"code": self.code(), "message": self.to_string()}})
    }
}

impl From<hidapi::HidError> for Error {
    fn from(e: hidapi::HidError) -> Self {
        Error::Communication(format!("HID エラー: {e}"))
    }
}
