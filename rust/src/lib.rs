//! Garena Avatar Changer core.
//!
//! Ported to iOS from https://github.com/Yakayna/Garena-Avatar-Changer
//! (MIT, see ../../LICENSE and ../../NOTICE; the bundled
//! `vendor/sign_cos.wasm` binary is not MIT-licensed).
//!
//! The SwiftUI app is a thin UI around this crate through the C FFI in
//! [`ffi`]. The same API can be used from tests:
//!
//! ```no_run
//! let image = std::fs::read("avatar.jpg").unwrap();
//! let result = garena_avatar_core::change_avatar("account", "password", &image, "iPhone");
//! println!("{}", result.to_json());
//! ```

pub mod api;
pub mod backend;
pub mod client;
pub mod error;
pub mod ffi;
pub mod gxx;
pub mod http;
pub mod image_processing;
mod net;

pub use api::{cancel, change_avatar, continue_captcha, ChangeResponse};
pub use error::{AvatarError, CoreResult};

pub const CORE_VERSION: &str = env!("CARGO_PKG_VERSION");
