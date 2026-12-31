//! UI-facing change flow with pause/resume support for Garena captchas.

use crate::client::{AvatarClient, LoginOutcome};
use crate::error::{AvatarError, CoreResult};
use crate::http;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

const CAPTCHA_HOST: &str = "captcha.garena.com";
const CAPTCHA_PORT: u16 = 80;
const CAPTCHA_PATH_PREFIX: &str = "/image?key=";
const CAPTCHA_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_MODEL_BYTES: usize = 32;

struct Session {
    client: AvatarClient,
    image: Vec<u8>,
    model: String,
    captcha_key: String,
}

static SESSIONS: OnceLock<Mutex<HashMap<u64, Session>>> = OnceLock::new();
static NEXT_HANDLE: AtomicU64 = AtomicU64::new(1);

/// JSON returned to Android (and usable by any other front end).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChangeResponse {
    pub ok: bool,
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handle: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub captcha_image: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl ChangeResponse {
    fn done() -> Self {
        Self {
            ok: true,
            code: "done".to_string(),
            handle: None,
            captcha_image: None,
            detail: None,
        }
    }

    fn error(error: &AvatarError) -> Self {
        Self {
            ok: false,
            code: error.code().to_string(),
            handle: None,
            captcha_image: None,
            detail: error.detail().map(str::to_string),
        }
    }

    fn captcha(handle: u64, image: &[u8]) -> Self {
        Self {
            ok: false,
            code: "captcha_required".to_string(),
            handle: Some(handle),
            captcha_image: Some(STANDARD.encode(image)),
            detail: None,
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self)
            .unwrap_or_else(|_| r#"{"ok":false,"code":"internal_error"}"#.to_string())
    }
}

/// Starts a login + avatar-change attempt.
///
/// A normal result is terminal. If Garena requires a captcha, the response
/// carries a session handle and the captcha image as base64; call
/// [`continue_captcha`] with the answer to resume the same session.
pub fn change_avatar(account: &str, password: &str, image: &[u8], model: &str) -> ChangeResponse {
    if account.trim().is_empty() || password.is_empty() || image.is_empty() {
        return ChangeResponse::error(&AvatarError::InvalidArgument);
    }

    let model = sanitize_model(model);
    let mut client = match AvatarClient::new() {
        Ok(client) => client,
        Err(error) => return ChangeResponse::error(&error),
    };

    match client.login(account, password) {
        Ok(LoginOutcome::LoggedIn) => finish_avatar_change(client, image, &model),
        Ok(LoginOutcome::CaptchaRequired { captcha_key }) => {
            create_captcha_session(client, image, &model, captcha_key)
        }
        Err(error) => ChangeResponse::error(&error),
    }
}

/// Resumes a session that is waiting for Garena's captcha answer.
pub fn continue_captcha(handle: u64, answer: &str) -> ChangeResponse {
    let answer = answer.trim();
    if answer.is_empty() {
        return ChangeResponse::error(&AvatarError::InvalidArgument);
    }
    let Some(mut session) = take_session(handle) else {
        return ChangeResponse::error(&AvatarError::InvalidState);
    };

    match session.client.submit_captcha(&session.captcha_key, answer) {
        Ok(LoginOutcome::LoggedIn) => {
            finish_avatar_change(session.client, &session.image, &session.model)
        }
        Ok(LoginOutcome::CaptchaRequired { captcha_key }) => {
            match fetch_captcha_image(&captcha_key) {
                Ok(image) => {
                    session.captcha_key = captcha_key;
                    store_session(handle, session);
                    ChangeResponse::captcha(handle, &image)
                }
                Err(error) => ChangeResponse::error(&error),
            }
        }
        Err(error) => ChangeResponse::error(&error),
    }
}

/// Drops a pending captcha session and closes its Garena connection.
pub fn cancel(handle: u64) {
    let _ = take_session(handle);
}

fn finish_avatar_change(mut client: AvatarClient, image: &[u8], model: &str) -> ChangeResponse {
    match client.change_avatar(image, model) {
        Ok(()) => ChangeResponse::done(),
        Err(error) => ChangeResponse::error(&error),
    }
}

fn create_captcha_session(
    client: AvatarClient,
    image: &[u8],
    model: &str,
    captcha_key: String,
) -> ChangeResponse {
    let captcha_image = match fetch_captcha_image(&captcha_key) {
        Ok(image) => image,
        Err(error) => return ChangeResponse::error(&error),
    };
    let handle = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
    store_session(
        handle,
        Session {
            client,
            image: image.to_vec(),
            model: model.to_string(),
            captcha_key,
        },
    );
    ChangeResponse::captcha(handle, &captcha_image)
}

fn fetch_captcha_image(key: &str) -> CoreResult<Vec<u8>> {
    let path = format!("{CAPTCHA_PATH_PREFIX}{}", encode_uri_component(key));
    let response =
        http::get(CAPTCHA_HOST, CAPTCHA_PORT, &path, CAPTCHA_TIMEOUT).map_err(|err| {
            let detail = err
                .detail()
                .map(|d| format!("stage=captcha_fetch {d}"))
                .unwrap_or_else(|| format!("stage=captcha_fetch {}", err.code()));
            AvatarError::Detailed(Box::new(AvatarError::CaptchaFetchError), detail)
        })?;
    if response.status != 200 || response.body.is_empty() {
        return Err(AvatarError::Detailed(
            Box::new(AvatarError::CaptchaFetchError),
            format!(
                "stage=captcha_fetch http={} body_bytes={}",
                response.status,
                response.body.len()
            ),
        ));
    }
    Ok(response.body)
}

fn sanitize_model(model: &str) -> String {
    let mut cleaned = String::with_capacity(MAX_MODEL_BYTES);
    for ch in model.chars() {
        let replacement = if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
            ch
        } else {
            '_'
        };
        if cleaned.len() + replacement.len_utf8() > MAX_MODEL_BYTES {
            break;
        }
        cleaned.push(replacement);
    }
    if cleaned.is_empty() {
        "Android".to_string()
    } else {
        cleaned
    }
}

fn encode_uri_component(input: &str) -> String {
    let mut output = String::with_capacity(input.len() * 3);
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            output.push(byte as char);
        } else {
            output.push('%');
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            output.push(HEX[(byte >> 4) as usize] as char);
            output.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    output
}

fn sessions() -> &'static Mutex<HashMap<u64, Session>> {
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock_sessions() -> MutexGuard<'static, HashMap<u64, Session>> {
    sessions()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn store_session(handle: u64, session: Session) {
    lock_sessions().insert(handle, session);
}

fn take_session(handle: u64) -> Option<Session> {
    lock_sessions().remove(&handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_are_rejected_without_touching_the_network() {
        for response in [
            change_avatar("", "password", b"image", "Android"),
            change_avatar("user", "", b"image", "Android"),
            change_avatar("user", "password", &[], "Android"),
        ] {
            assert!(!response.ok);
            assert_eq!(response.code, "invalid_argument");
            assert_eq!(response.handle, None);
            assert_eq!(response.captcha_image, None);
            assert_eq!(response.detail, None);
        }
    }

    #[test]
    fn response_json_is_stable() {
        assert_eq!(
            ChangeResponse::done().to_json(),
            r#"{"ok":true,"code":"done"}"#
        );
        assert_eq!(
            ChangeResponse::error(&AvatarError::LoginRejected).to_json(),
            r#"{"ok":false,"code":"login_rejected"}"#
        );
        assert_eq!(
            ChangeResponse::error(&AvatarError::HttpError(
                "stage=upload_header http=403".into()
            ))
            .to_json(),
            r#"{"ok":false,"code":"http_error","detail":"stage=upload_header http=403"}"#
        );
        let captcha = ChangeResponse::captcha(9, b"png");
        assert_eq!(
            captcha.to_json(),
            r#"{"ok":false,"code":"captcha_required","handle":9,"captcha_image":"cG5n"}"#
        );
    }

    #[test]
    fn uri_encoding_and_model_sanitising_are_safe() {
        assert_eq!(encode_uri_component("a b/c?d=e&f"), "a%20b%2Fc%3Fd%3De%26f");
        assert_eq!(encode_uri_component("abc-_.~123"), "abc-_.~123");
        assert_eq!(
            sanitize_model("  Pixel 9 Pro / XL  "),
            "__Pixel_9_Pro___XL__"
        );
        assert_eq!(sanitize_model(""), "Android");
        assert!(sanitize_model(&"x".repeat(100)).len() <= 32);
    }

    #[test]
    fn cancelling_unknown_handle_is_harmless() {
        cancel(987_654_321);
        assert_eq!(continue_captcha(987_654_321, "abcd").code, "invalid_state");
    }
}
