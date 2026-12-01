use thiserror::Error;

/// Unified application error type that never exposes internal details or stack traces.
#[derive(Debug, Error)]
pub enum AppError {
    #[error("찾을 수 없습니다")]
    NotFound,
    #[error("로그인이 필요합니다")]
    Unauthorized,
    #[error("권한이 없습니다")]
    Forbidden,
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    Locked(String),
    #[error("{0}")]
    PayloadTooLarge(String),
    #[error("서비스를 일시적으로 사용할 수 없습니다")]
    ServiceUnavailable,
    #[error("서버 오류")]
    Internal(String),
}

impl AppError {
    pub fn status_code(&self) -> u16 {
        match self {
            Self::NotFound => 404,
            Self::Unauthorized => 401,
            Self::Forbidden => 403,
            Self::BadRequest(_) => 400,
            Self::Locked(_) => 423,
            Self::PayloadTooLarge(_) => 413,
            Self::ServiceUnavailable => 503,
            Self::Internal(_) => 500,
        }
    }

    pub fn public_message(&self) -> &str {
        match self {
            Self::NotFound => "찾을 수 없습니다",
            Self::Unauthorized => "로그인이 필요합니다",
            Self::Forbidden => "권한이 없습니다",
            Self::BadRequest(msg) | Self::Locked(msg) | Self::PayloadTooLarge(msg) => msg.as_str(),
            Self::ServiceUnavailable => "서비스를 일시적으로 사용할 수 없습니다",
            Self::Internal(_) => "서버 오류",
        }
    }
}
