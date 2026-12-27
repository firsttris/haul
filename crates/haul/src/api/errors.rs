//! One form for the errors of the API: `{ error, code, message }`. The UI renders `error` in the
//! viewer's language (`i18n.rs`); programs read `code`, and show `message`.

use axum::extract::Request;
use axum::http::{header, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;

use super::ApiError;

fn body(error: &str) -> serde_json::Value {
    serde_json::json!({
        "error": error,
        "code": crate::i18n::key(error),
        "message": crate::i18n::render(error, "en"),
    })
}

pub(super) fn answer(status: StatusCode, error: &str) -> Response {
    (status, Json(body(error))).into_response()
}

/// A captcha answer that is not taken: the usual form, and why, for the extension and userscript.
pub(super) fn captcha_refused(why: crate::captcha::Refused) -> Response {
    let mut body = body(&crate::msg!(
        "server_api_invalidRequest",
        reason = "Forbidden"
    ));
    body["reason"] = serde_json::json!(why);
    (StatusCode::FORBIDDEN, Json(body)).into_response()
}

/// Gives the errors that axum answers itself (a body that is no JSON, a wrong id, a method that
/// does not exist) the same form: they come as plain text or without any.
pub(super) async fn uniform(req: Request, next: Next) -> Response {
    // Click'n'Load has answers of its own that web pages expect
    let click_n_load = req.uri().path().starts_with("/cnl/");
    let resp = next.run(req).await;
    let status = resp.status();
    let kind = resp.headers().get(header::CONTENT_TYPE);
    let json = kind.is_some_and(|k| k.as_bytes().starts_with(b"application/json"));
    if click_n_load || json || !(status.is_client_error() || status.is_server_error()) {
        return resp;
    }
    let (mut parts, body) = resp.into_parts();
    let text = axum::body::to_bytes(body, 64 * 1024)
        .await
        .unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let reason = match text.trim() {
        "" => status.canonical_reason().unwrap_or_default(),
        text => text,
    };
    let message = crate::msg!("server_api_invalidRequest", reason = reason);
    let mut resp = ApiError::new(status, message).into_response();
    // The others stay, such as `Allow`
    parts.headers.remove(header::CONTENT_TYPE);
    parts.headers.remove(header::CONTENT_LENGTH);
    resp.headers_mut().extend(parts.headers);
    resp
}
