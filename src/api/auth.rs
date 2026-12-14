use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::error::AppError;
use crate::AppState;

/// Name of the HttpOnly session cookie set by the admin login flow.
pub const SESSION_COOKIE: &str = "vuckup_session";
const SESSION_MAX_AGE: u32 = 7 * 24 * 60 * 60;

/// Authentication gate. `/api/health` and the login endpoints stay public so
/// the UI can discover the auth mode and sign in. Everything else accepts
/// either a bearer API token or a valid browser session cookie.
pub(super) async fn require_token(
    State(state): State<Arc<AppState>>,
    request: Request,
    next: Next,
) -> Response {
    // The middleware sits inside a router nested at `/api`, so it sees paths
    // with the prefix stripped (`/health`); accept both spellings.
    if matches!(
        request.uri().path(),
        "/health"
            | "/api/health"
            | "/auth/login"
            | "/api/auth/login"
            | "/auth/logout"
            | "/api/auth/logout"
            | "/auth/session"
            | "/api/auth/session"
    ) {
        return next.run(request).await;
    }
    if !state.auth_required() || is_authenticated(&state, request.headers()) {
        return next.run(request).await;
    }
    AppError::Unauthorized("sign in required".into()).into_response()
}

/// True when the request carries a valid API token or admin session.
pub fn is_authenticated(state: &AppState, headers: &HeaderMap) -> bool {
    if let Some(expected) = state.settings.api_token.as_deref() {
        if let Some(token) = bearer_token(headers) {
            if constant_time_eq(token.as_bytes(), expected.as_bytes()) {
                return true;
            }
        }
    }
    session_token(headers)
        .map(|token| state.sessions.is_valid(&token))
        .unwrap_or(false)
}

/// Validate the admin password in constant time.
pub fn password_matches(state: &AppState, password: &str) -> bool {
    state
        .settings
        .admin_password
        .as_deref()
        .map(|expected| constant_time_eq(password.as_bytes(), expected.as_bytes()))
        .unwrap_or(false)
}

pub fn session_cookie(token: &str) -> HeaderValue {
    let value = format!(
        "{SESSION_COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={SESSION_MAX_AGE}"
    );
    HeaderValue::from_str(&value).expect("session cookie is always header-safe")
}

pub fn clear_session_cookie() -> HeaderValue {
    HeaderValue::from_static(
        "vuckup_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0; Expires=Thu, 01 Jan 1970 00:00:00 GMT",
    )
}

pub fn session_token(headers: &HeaderMap) -> Option<String> {
    let cookie = headers.get(header::COOKIE)?.to_str().ok()?;
    for part in cookie.split(';') {
        let part = part.trim();
        let (name, value) = part.split_once('=')?;
        if name == SESSION_COOKIE && !value.is_empty() {
            return Some(value.to_string());
        }
    }
    None
}

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    if scheme.eq_ignore_ascii_case("bearer") && !token.is_empty() {
        Some(token)
    } else {
        None
    }
}

pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right) {
        diff |= a ^ b;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn constant_time_eq_matches_only_equal_values() {
        assert!(constant_time_eq(b"secret", b"secret"));
        assert!(!constant_time_eq(b"secret", b"secreT"));
        assert!(!constant_time_eq(b"secret", b"secret2"));
        assert!(!constant_time_eq(b"", b"x"));
    }

    #[test]
    fn bearer_scheme_is_case_insensitive() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer abc"),
        );
        assert_eq!(bearer_token(&headers), Some("abc"));

        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("bearer xyz"),
        );
        assert_eq!(bearer_token(&headers), Some("xyz"));
    }

    #[test]
    fn session_cookie_is_parsed_from_the_cookie_header() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            HeaderValue::from_static("theme=light; vuckup_session=abc123; other=1"),
        );
        assert_eq!(session_token(&headers).as_deref(), Some("abc123"));
    }
}
