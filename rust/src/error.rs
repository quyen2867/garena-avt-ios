use std::fmt;

/// Stable error values shared by the Rust API, the JNI bridge and the Android UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AvatarError {
    InvalidImage,
    InvalidState,
    ServerError(String),
    IntegrityError,
    InvalidArgument,
    CaptchaRequired,
    LoginRejected,
    HttpError(String),
    NetworkError(String),
    CaptchaFetchError,
    NotLoggedIn,
    ImageTooLarge,
    UnsupportedFormat,
    Internal(String),
    Detailed(Box<AvatarError>, String),
}

impl AvatarError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidImage => "invalid_image",
            Self::InvalidState => "invalid_state",
            Self::ServerError(_) => "server_error",
            Self::IntegrityError => "integrity_error",
            Self::InvalidArgument => "invalid_argument",
            Self::CaptchaRequired => "captcha_required",
            Self::LoginRejected => "login_rejected",
            Self::HttpError(_) => "http_error",
            Self::NetworkError(_) => "network_error",
            Self::CaptchaFetchError => "captcha_fetch_failed",
            Self::NotLoggedIn => "not_logged_in",
            Self::ImageTooLarge => "image_too_large",
            Self::UnsupportedFormat => "unsupported_format",
            Self::Internal(_) => "internal_error",
            Self::Detailed(inner, _) => inner.code(),
        }
    }

    /// Maps a status code returned by the signing backend.
    pub fn from_status(code: i32) -> Self {
        match code {
            -1 => Self::InvalidImage,
            -2 => Self::InvalidState,
            -3 => Self::ServerError(String::new()),
            -4 => Self::IntegrityError,
            -5 => Self::InvalidArgument,
            -6 => Self::CaptchaRequired,
            -7 => Self::LoginRejected,
            -8 => Self::HttpError(String::new()),
            n if n < 0 => Self::Internal(format!("backend status {n}")),
            _ => Self::ServerError(String::new()),
        }
    }
}

impl AvatarError {
    /// Human-readable diagnostic detail (stage, HTTP status, body snippet,
    /// io error) shown in the UI so a screenshot identifies the exact cause.
    pub fn detail(&self) -> Option<&str> {
        let text = match self {
            Self::ServerError(d)
            | Self::HttpError(d)
            | Self::NetworkError(d)
            | Self::Internal(d)
            | Self::Detailed(_, d) => d.as_str(),
            _ => "",
        };
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }

    pub fn from_status_detail(code: i32, detail: String) -> Self {
        match Self::from_status(code) {
            Self::ServerError(_) => Self::ServerError(detail),
            Self::HttpError(_) => Self::HttpError(detail),
            Self::NetworkError(_) => Self::NetworkError(detail),
            Self::Internal(_) => Self::Internal(detail),
            other if !detail.is_empty() => Self::Detailed(Box::new(other), detail),
            other => other,
        }
    }
}

impl fmt::Display for AvatarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Internal(message) => write!(f, "internal error: {message}"),
            Self::Detailed(inner, message) => write!(f, "{}: {message}", inner.code()),
            other => f.write_str(other.code()),
        }
    }
}

impl std::error::Error for AvatarError {}

pub type CoreResult<T> = Result<T, AvatarError>;
