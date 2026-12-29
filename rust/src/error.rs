use std::fmt;

/// Stable error values shared by the Rust API, the JNI bridge and the Android UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AvatarError {
    InvalidImage,
    InvalidState,
    ServerError,
    IntegrityError,
    InvalidArgument,
    CaptchaRequired,
    LoginRejected,
    HttpError,
    NetworkError,
    CaptchaFetchError,
    NotLoggedIn,
    ImageTooLarge,
    UnsupportedFormat,
    Internal(String),
}

impl AvatarError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidImage => "invalid_image",
            Self::InvalidState => "invalid_state",
            Self::ServerError => "server_error",
            Self::IntegrityError => "integrity_error",
            Self::InvalidArgument => "invalid_argument",
            Self::CaptchaRequired => "captcha_required",
            Self::LoginRejected => "login_rejected",
            Self::HttpError => "http_error",
            Self::NetworkError => "network_error",
            Self::CaptchaFetchError => "captcha_fetch_failed",
            Self::NotLoggedIn => "not_logged_in",
            Self::ImageTooLarge => "image_too_large",
            Self::UnsupportedFormat => "unsupported_format",
            Self::Internal(_) => "internal_error",
        }
    }

    /// Maps a status code returned by the signing backend.
    pub fn from_status(code: i32) -> Self {
        match code {
            -1 => Self::InvalidImage,
            -2 => Self::InvalidState,
            -3 => Self::ServerError,
            -4 => Self::IntegrityError,
            -5 => Self::InvalidArgument,
            -6 => Self::CaptchaRequired,
            -7 => Self::LoginRejected,
            -8 => Self::HttpError,
            n if n < 0 => Self::Internal(format!("backend status {n}")),
            _ => Self::ServerError,
        }
    }
}

impl fmt::Display for AvatarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Internal(message) => write!(f, "internal error: {message}"),
            other => f.write_str(other.code()),
        }
    }
}

impl std::error::Error for AvatarError {}

pub type CoreResult<T> = Result<T, AvatarError>;
