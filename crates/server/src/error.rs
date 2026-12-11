//! API errors: `{"error": "<code>", "message": "<human text>"}` (contract "Errors").

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

#[derive(Debug)]
pub enum ApiError {
    BadRequest(String),
    Unauthorized,
    InvalidCredentials,
    BadOrigin,
    NotFound,
    /// Optimistic-lock or uniqueness conflict; carries the current item when known.
    Conflict(String, Option<Value>),
    Cycle(String),
    Validation(String),
    /// The request body is larger than the route accepts.
    TooLarge(String),
    Internal(String),
}

pub type ApiResult<T> = Result<T, ApiError>;

impl ApiError {
    pub fn validation(msg: impl Into<String>) -> ApiError {
        ApiError::Validation(msg.into())
    }

    pub fn bad_request(msg: impl Into<String>) -> ApiError {
        ApiError::BadRequest(msg.into())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code, message, current) = match self {
            ApiError::BadRequest(m) => (StatusCode::BAD_REQUEST, "bad_request", m, None),
            ApiError::Unauthorized => (StatusCode::UNAUTHORIZED, "unauthorized", "로그인이 필요합니다.".to_string(), None),
            ApiError::InvalidCredentials => (
                StatusCode::UNAUTHORIZED,
                "invalid_credentials",
                "아이디 또는 비밀번호가 맞지 않습니다.".to_string(),
                None,
            ),
            ApiError::BadOrigin => (
                StatusCode::FORBIDDEN,
                "bad_origin",
                "요청의 Origin이 서버 주소와 다릅니다.".to_string(),
                None,
            ),
            ApiError::NotFound => (StatusCode::NOT_FOUND, "not_found", "찾을 수 없습니다.".to_string(), None),
            ApiError::Conflict(m, current) => (StatusCode::CONFLICT, "conflict", m, current),
            ApiError::Cycle(m) => (StatusCode::CONFLICT, "cycle", m, None),
            ApiError::Validation(m) => (StatusCode::UNPROCESSABLE_ENTITY, "validation", m, None),
            ApiError::TooLarge(m) => (StatusCode::PAYLOAD_TOO_LARGE, "too_large", m, None),
            ApiError::Internal(m) => {
                eprintln!("kjko-workspace: internal error: {m}");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal",
                    "서버 내부 오류가 발생했습니다.".to_string(),
                    None,
                )
            }
        };
        let mut body = json!({"error": code, "message": message});
        if let Some(current) = current {
            body["current"] = current;
        }
        (status, Json(body)).into_response()
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        match &e {
            sqlx::Error::RowNotFound => ApiError::NotFound,
            sqlx::Error::Database(db) if db.is_unique_violation() => ApiError::Conflict("이미 같은 항목이 있습니다.".to_string(), None),
            sqlx::Error::Database(db) if db.is_foreign_key_violation() => ApiError::Validation("참조하는 항목이 없습니다.".to_string()),
            _ => ApiError::Internal(e.to_string()),
        }
    }
}

impl From<serde_json::Error> for ApiError {
    fn from(e: serde_json::Error) -> Self {
        ApiError::Internal(format!("json: {e}"))
    }
}
