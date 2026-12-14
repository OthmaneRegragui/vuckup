use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// Application-wide error type. Every fallible operation returns [`AppResult`].
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("not found: {0}")]
    NotFound(String),

    #[error("bad request: {0}")]
    BadRequest(String),

    #[error("conflict: {0}")]
    Conflict(String),

    #[error("unauthorized: {0}")]
    Unauthorized(String),

    #[error("engine error: {0}")]
    Engine(String),

    #[error("secret store error: {0}")]
    Secret(String),

    #[error("keystone error: {0}")]
    Keystone(String),

    #[error("internal error: {0}")]
    Internal(String),
}

pub type AppResult<T> = Result<T, AppError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    NotFound,
    BadRequest,
    Conflict,
    Unauthorized,
    EngineError,
    SecretError,
    KeystoneError,
    InternalError,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotFound => "NOT_FOUND",
            Self::BadRequest => "BAD_REQUEST",
            Self::Conflict => "CONFLICT",
            Self::Unauthorized => "UNAUTHORIZED",
            Self::EngineError => "ENGINE_ERROR",
            Self::SecretError => "SECRET_ERROR",
            Self::KeystoneError => "KEYSTONE_ERROR",
            Self::InternalError => "INTERNAL_ERROR",
        }
    }

    pub fn status_code(self) -> StatusCode {
        match self {
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::BadRequest => StatusCode::BAD_REQUEST,
            Self::Conflict => StatusCode::CONFLICT,
            Self::Unauthorized => StatusCode::UNAUTHORIZED,
            Self::EngineError | Self::SecretError | Self::KeystoneError | Self::InternalError => {
                StatusCode::INTERNAL_SERVER_ERROR
            }
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::NotFound => "Resource Not Found",
            Self::BadRequest => "Invalid Request",
            Self::Conflict => "Resource Conflict",
            Self::Unauthorized => "Authentication Required",
            Self::EngineError => "Database Engine Error",
            Self::SecretError => "Secret Store Error",
            Self::KeystoneError => "Keystone Error",
            Self::InternalError => "Internal Server Error",
        }
    }
}

impl AppError {
    pub fn error_code(&self) -> ErrorCode {
        match self {
            Self::NotFound(_) => ErrorCode::NotFound,
            Self::BadRequest(_) => ErrorCode::BadRequest,
            Self::Conflict(_) => ErrorCode::Conflict,
            Self::Unauthorized(_) => ErrorCode::Unauthorized,
            Self::Engine(_) => ErrorCode::EngineError,
            Self::Secret(_) => ErrorCode::SecretError,
            Self::Keystone(_) => ErrorCode::KeystoneError,
            Self::Internal(_) => ErrorCode::InternalError,
        }
    }

    pub fn status_code(&self) -> StatusCode {
        self.error_code().status_code()
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ProblemDetails {
    #[serde(rename = "type")]
    pub problem_type: String,
    pub title: String,
    pub status: u16,
    pub detail: String,
}

impl From<&AppError> for ProblemDetails {
    fn from(error: &AppError) -> Self {
        let code = error.error_code();
        Self {
            problem_type: format!("/errors/{}", code.as_str()),
            title: code.title().to_string(),
            status: code.status_code().as_u16(),
            detail: error.to_string(),
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = self.status_code();
        let body = json!(ProblemDetails::from(&self));
        (status, axum::Json(body)).into_response()
    }
}

impl From<std::io::Error> for AppError {
    fn from(err: std::io::Error) -> Self {
        Self::Internal(format!("I/O error: {err}"))
    }
}

impl From<serde_json::Error> for AppError {
    fn from(err: serde_json::Error) -> Self {
        Self::Internal(format!("JSON error: {err}"))
    }
}

impl From<rusqlite::Error> for AppError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Internal(format!("metadata database error: {err}"))
    }
}

impl From<reqwest::Error> for AppError {
    fn from(err: reqwest::Error) -> Self {
        Self::Keystone(format!("HTTP request failed: {err}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_codes_match_error_kinds() {
        assert_eq!(
            AppError::NotFound("x".into()).status_code(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            AppError::BadRequest("x".into()).status_code(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            AppError::Conflict("x".into()).status_code(),
            StatusCode::CONFLICT
        );
        assert_eq!(
            AppError::Unauthorized("x".into()).status_code(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            AppError::Engine("x".into()).status_code(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }

    #[test]
    fn problem_details_are_serializable() {
        let problem = ProblemDetails::from(&AppError::Engine("pg_dump missing".into()));
        assert_eq!(problem.status, 500);
        assert_eq!(problem.problem_type, "/errors/ENGINE_ERROR");
        assert!(problem.detail.contains("pg_dump missing"));
    }
}
