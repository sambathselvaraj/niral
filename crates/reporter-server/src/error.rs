use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use reporter_data::DataError;
use reporter_engine::Problem;
use serde_json::json;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("sign in first")]
    SignedOut,
    #[error("{0}")]
    Forbidden(String),
    /// Also used when something exists but the user may not know about it.
    #[error("not found")]
    NotFound,
    #[error("{0}")]
    Invalid(String),
    #[error("the report has problems")]
    Problems(Vec<Problem>),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    TooMany(String),
    #[error("internal error: {0}")]
    Internal(String),
}

pub type ApiResult<T> = Result<T, ApiError>;

impl From<sqlx::Error> for ApiError {
    fn from(error: sqlx::Error) -> Self {
        if let sqlx::Error::RowNotFound = error {
            return ApiError::NotFound;
        }
        if let Some(e) = error.as_database_error() {
            if e.is_unique_violation() {
                return ApiError::Conflict("that name is already in use here".into());
            }
            if e.is_foreign_key_violation() {
                return ApiError::Conflict(
                    "it is still in use, or it refers to something that is gone".into(),
                );
            }
        }
        ApiError::Internal(error.to_string())
    }
}

impl From<DataError> for ApiError {
    fn from(error: DataError) -> Self {
        ApiError::Invalid(error.to_string())
    }
}

impl From<std::io::Error> for ApiError {
    fn from(error: std::io::Error) -> Self {
        ApiError::Internal(error.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match &self {
            ApiError::SignedOut => StatusCode::UNAUTHORIZED,
            ApiError::Forbidden(_) => StatusCode::FORBIDDEN,
            ApiError::NotFound => StatusCode::NOT_FOUND,
            ApiError::Invalid(_) | ApiError::Problems(_) => StatusCode::UNPROCESSABLE_ENTITY,
            ApiError::Conflict(_) => StatusCode::CONFLICT,
            ApiError::TooMany(_) => StatusCode::TOO_MANY_REQUESTS,
            ApiError::Internal(message) => {
                tracing::error!("{message}");
                let body = json!({"error": "something went wrong on the server"});
                return (StatusCode::INTERNAL_SERVER_ERROR, Json(body)).into_response();
            }
        };
        let problems = match &self {
            ApiError::Problems(problems) => problems.as_slice(),
            _ => &[],
        };
        (status, Json(json!({"error": self.to_string(), "problems": problems}))).into_response()
    }
}
