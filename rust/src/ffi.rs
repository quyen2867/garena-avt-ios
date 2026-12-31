//! C FFI used by the SwiftUI iOS shell (see GarenaAvt/GarenaCore.swift and
//! GarenaAvt/garena_core.h). Mirrors the Android JNI bridge: normal results
//! come back as JSON strings; only argument errors use a JSON error too, so
//! Swift never has to handle exceptions. Returned strings/buffers are owned
//! by Rust and must be released with `garena_free_string` /
//! `garena_free_buffer`.

use crate::image_processing;
use crate::{api, CORE_VERSION};
use std::ffi::{c_char, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};

fn json_error(code: &str) -> *mut c_char {
    json_error_detail(code, None)
}

fn json_error_detail(code: &str, detail: Option<&str>) -> *mut c_char {
    let json = match detail {
        Some(detail) => {
            serde_json::json!({"ok": false, "code": code, "detail": detail}).to_string()
        }
        None => format!(r#"{{"ok":false,"code":"{code}"}}"#),
    };
    CString::new(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

fn to_c_string(text: String) -> *mut c_char {
    CString::new(text)
        .map(|s| s.into_raw())
        .unwrap_or_else(|_| json_error("internal_error"))
}

/// # Safety
/// `ptr` must be null or a valid NUL-terminated C string.
unsafe fn read_c_string(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    CStr::from_ptr(ptr).to_str().ok().map(|s| s.to_string())
}

/// # Safety
/// `ptr`/`len` must describe a valid readable byte slice, or `ptr` null
/// with `len` 0.
unsafe fn read_bytes<'a>(ptr: *const u8, len: usize) -> Option<&'a [u8]> {
    if ptr.is_null() {
        if len == 0 {
            Some(&[])
        } else {
            None
        }
    } else {
        Some(std::slice::from_raw_parts(ptr, len))
    }
}

/// Starts login + avatar change. Returns a JSON string:
/// `{"ok":true,"code":"done"}` on success,
/// `{"ok":false,"code":"captcha_required","handle":N,"captcha_image":"<base64>"}`
/// when a captcha is needed (resume with `garena_continue_captcha`), or
/// `{"ok":false,"code":"<error>"}` otherwise. Free with `garena_free_string`.
///
/// # Safety
/// All pointers must be valid as described in `read_c_string`/`read_bytes`.
#[no_mangle]
pub unsafe extern "C" fn garena_change_avatar(
    account: *const c_char,
    password: *const c_char,
    image: *const u8,
    image_len: usize,
    model: *const c_char,
) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let (Some(account), Some(password), Some(image), Some(model)) = (
            read_c_string(account),
            read_c_string(password),
            read_bytes(image, image_len),
            read_c_string(model),
        ) else {
            return json_error("invalid_argument");
        };
        to_c_string(api::change_avatar(&account, &password, image, &model).to_json())
    }));
    outcome.unwrap_or_else(|_| json_error("internal_error"))
}

/// Resumes a captcha session. Same JSON contract as `garena_change_avatar`.
///
/// # Safety
/// `answer` must be a valid NUL-terminated C string or null.
#[no_mangle]
pub unsafe extern "C" fn garena_continue_captcha(
    handle: u64,
    answer: *const c_char,
) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        if handle == 0 {
            return json_error("invalid_state");
        }
        let Some(answer) = read_c_string(answer) else {
            return json_error("invalid_argument");
        };
        to_c_string(api::continue_captcha(handle, &answer).to_json())
    }));
    outcome.unwrap_or_else(|_| json_error("internal_error"))
}

/// Drops a pending captcha session and closes its Garena connection.
#[no_mangle]
pub extern "C" fn garena_cancel(handle: u64) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if handle > 0 {
            api::cancel(handle);
        }
    }));
}

/// Prepares an image (decode, EXIF rotate, center-crop, 512x512, re-encode).
/// On success returns 0 and writes a Rust-owned buffer to `out`/`out_len`
/// (free with `garena_free_buffer`). On failure returns a JSON error string
/// pointer cast through `out_error`... see header: returns non-zero and
/// `*out_error` holds a JSON string to free with `garena_free_string`.
///
/// # Safety
/// Pointers must be valid; `out`, `out_len`, `out_error` must be writable.
#[no_mangle]
pub unsafe extern "C" fn garena_prepare_image(
    image: *const u8,
    image_len: usize,
    out: *mut *mut u8,
    out_len: *mut usize,
    out_error: *mut *mut c_char,
) -> i32 {
    if out.is_null() || out_len.is_null() || out_error.is_null() {
        return -1;
    }
    *out = std::ptr::null_mut();
    *out_len = 0;
    *out_error = std::ptr::null_mut();
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let Some(image) = read_bytes(image, image_len) else {
            return Err(("invalid_argument", None));
        };
        image_processing::prepare_avatar(image)
            .map(|prepared| prepared.bytes)
            .map_err(|error| {
                (
                    error.code(),
                    error
                        .detail()
                        .map(str::to_string)
                        .or_else(|| Some(format!("input_bytes={}", image.len()))),
                )
            })
    }));
    match outcome {
        Ok(Ok(bytes)) => {
            let len = bytes.len();
            let mut boxed = bytes.into_boxed_slice();
            *out = boxed.as_mut_ptr();
            *out_len = len;
            std::mem::forget(boxed);
            0
        }
        Ok(Err((code, detail))) => {
            *out_error = json_error_detail(code, detail.as_deref());
            1
        }
        Err(_) => {
            *out_error = json_error("internal_error");
            1
        }
    }
}

/// Core version string. Free with `garena_free_string`.
#[no_mangle]
pub extern "C" fn garena_version() -> *mut c_char {
    to_c_string(CORE_VERSION.to_string())
}

/// # Safety
/// `ptr` must come from one of the `garena_*` functions above, or be null.
#[no_mangle]
pub unsafe extern "C" fn garena_free_string(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(CString::from_raw(ptr));
    }
}

/// # Safety
/// `ptr`/`len` must come from `garena_prepare_image`, or `ptr` be null.
#[no_mangle]
pub unsafe extern "C" fn garena_free_buffer(ptr: *mut u8, len: usize) {
    if !ptr.is_null() {
        drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(ptr, len)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffi_rejects_null_arguments_with_json() {
        unsafe {
            let result = garena_change_avatar(
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                std::ptr::null(),
            );
            assert!(!result.is_null());
            let json = CStr::from_ptr(result).to_str().unwrap().to_string();
            garena_free_string(result);
            assert_eq!(json, r#"{"ok":false,"code":"invalid_argument"}"#);
        }
    }

    #[test]
    fn ffi_prepare_image_roundtrip() {
        let png = include_bytes!("../tests/fixtures/avatar_512.png");
        unsafe {
            let mut out: *mut u8 = std::ptr::null_mut();
            let mut out_len: usize = 0;
            let mut out_error: *mut c_char = std::ptr::null_mut();
            let code = garena_prepare_image(
                png.as_ptr(),
                png.len(),
                &mut out,
                &mut out_len,
                &mut out_error,
            );
            assert_eq!(code, 0);
            assert!(!out.is_null() && out_len > 0);
            garena_free_buffer(out, out_len);
        }
    }
}
