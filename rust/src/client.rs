//! Synchronous Garena avatar-changing state machine.
//!
//! This is a direct port of the supplied reference flow. Network work is
//! blocking, so Android calls it from a worker thread.

use crate::backend::Backend;
use crate::error::{AvatarError, CoreResult};
use crate::gxx::GxxConnection;
use crate::http;
use crate::net::resolve_host;
use std::time::Duration;

const STAGE_IDLE: i32 = 0;
const STAGE_UPLOAD: i32 = 6;
const CODE_OK: i32 = 0;
const CODE_OTHER_PACKET: i32 = 1;
const CODE_UPLOAD_COMPLETE: i32 = 2;
const CODE_CAPTCHA_REQUIRED: i32 = -6;
const MAX_FRAMES: usize = 64;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);
/// Total attempts per chunk: the first send plus two retries.
const MAX_CHUNK_ATTEMPTS: usize = 3;
const CHUNK_RETRY_DELAY: Duration = Duration::from_millis(500);
const UPLOAD_PORT: u16 = 80;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginOutcome {
    LoggedIn,
    CaptchaRequired { captcha_key: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wanted {
    Login,
    Update,
}

enum Step {
    Next(Vec<u8>),
    Complete,
    Captcha,
    LoginDone,
    Error(AvatarError),
}

pub struct AvatarClient {
    backend: Backend,
    connection: Option<GxxConnection>,
    timeout: Duration,
}

impl AvatarClient {
    pub fn new() -> CoreResult<Self> {
        Ok(Self {
            backend: Backend::new()?,
            connection: None,
            timeout: DEFAULT_TIMEOUT,
        })
    }

    pub fn backend_version(&mut self) -> CoreResult<String> {
        self.backend.version()
    }

    fn connect(&mut self) -> CoreResult<()> {
        if self.connection.is_some() {
            return Ok(());
        }
        let (host, port) = self.backend.gxx_host()?;
        self.connection = Some(GxxConnection::connect(&host, port, self.timeout)?);
        Ok(())
    }

    fn send_and_read(
        &mut self,
        packet: &[u8],
        encrypted: bool,
        wanted: Wanted,
    ) -> CoreResult<Step> {
        let connection = self
            .connection
            .as_mut()
            .ok_or(AvatarError::Internal("not connected to GXX".into()))?;
        connection.send(packet)?;

        for _ in 0..MAX_FRAMES {
            let frame = self
                .connection
                .as_mut()
                .ok_or(AvatarError::Internal("GXX connection disappeared".into()))?
                .read_frame()?;
            let (code, response) = self.backend.handle_gxx_packet(encrypted, &frame)?;

            if code == CODE_OK && !response.is_empty() {
                return Ok(Step::Next(response));
            }
            if code == CODE_UPLOAD_COMPLETE && wanted == Wanted::Update {
                return Ok(Step::Complete);
            }
            if code == CODE_CAPTCHA_REQUIRED {
                return Ok(Step::Captcha);
            }
            if code == CODE_OTHER_PACKET {
                continue;
            }
            if code != CODE_OK {
                return Ok(Step::Error(AvatarError::from_status(code)));
            }
            if self.backend.stage()? == STAGE_IDLE && wanted == Wanted::Login {
                return Ok(Step::LoginDone);
            }
            // A successful status with no packet is not a turn to send
            // anything; keep reading as the reference client does.
        }
        Err(AvatarError::ServerError(format!(
            "stage=send_and_read wanted={wanted:?} frames>{MAX_FRAMES}"
        )))
    }

    fn captcha_outcome(&mut self) -> CoreResult<LoginOutcome> {
        Ok(LoginOutcome::CaptchaRequired {
            captcha_key: self.backend.generate_captcha_key()?,
        })
    }

    /// Drives the three-step login handshake starting from an already-created
    /// first packet. Packet two is sent in clear, the token request is encrypted.
    fn drive_login(&mut self, initial_packet: Vec<u8>) -> CoreResult<LoginOutcome> {
        let mut step = self.send_and_read(&initial_packet, false, Wanted::Login)?;
        for round in 0..3 {
            match step {
                Step::Captcha => return self.captcha_outcome(),
                Step::LoginDone => return Ok(LoginOutcome::LoggedIn),
                Step::Error(error) => return Err(error),
                Step::Complete => {
                    return Err(AvatarError::ServerError(format!(
                        "stage=login_unexpected_complete round={round}"
                    )));
                }
                Step::Next(packet) => {
                    if round == 2 {
                        // The reference client checks the post-login state
                        // after the encrypted token round.
                        let stage = self.backend.stage()?;
                        if stage == STAGE_IDLE {
                            return Ok(LoginOutcome::LoggedIn);
                        }
                        return Err(AvatarError::ServerError(format!(
                            "stage=login_incomplete round={round} backend_stage={stage}"
                        )));
                    }
                    let encrypted = round == 1;
                    step = self.send_and_read(&packet, encrypted, Wanted::Login)?;
                }
            }
        }
        Err(AvatarError::ServerError(
            "stage=login_exhausted_rounds".into(),
        ))
    }

    pub fn login(&mut self, account: &str, password: &str) -> CoreResult<LoginOutcome> {
        self.backend.reset()?;
        self.connection = None;
        let (code, initial_packet) = self.backend.start_login(account, password)?;
        if code != CODE_OK {
            return Err(AvatarError::from_status(code));
        }
        self.connect()?;
        self.drive_login(initial_packet)
    }

    pub fn submit_captcha(&mut self, captcha_key: &str, answer: &str) -> CoreResult<LoginOutcome> {
        let (code, initial_packet) = self.backend.retry_with_captcha(captcha_key, answer)?;
        if code != CODE_OK {
            return Err(AvatarError::from_status_detail(
                code,
                format!("stage=retry_with_captcha backend={code}"),
            ));
        }
        self.connect()?;
        self.drive_login(initial_packet)
    }

    pub fn change_avatar(&mut self, image: &[u8], model: &str) -> CoreResult<()> {
        if self.backend.stage()? != STAGE_IDLE {
            return Err(AvatarError::NotLoggedIn);
        }
        if self.backend.validate_image(image)?.is_none() {
            return Err(AvatarError::from_status_detail(
                -1,
                format!("stage=validate_image image_bytes={}", image.len()),
            ));
        }

        let (code, form_body) = self.backend.prepare_upload(image, model)?;
        if code != CODE_OK {
            return Err(AvatarError::from_status_detail(
                code,
                format!(
                    "stage=prepare_upload backend={code} model={model} image_bytes={}",
                    image.len()
                ),
            ));
        }
        let target = self.backend.upload_target()?;
        let content_type = self.backend.upload_content_type()?;
        let timeout = if target.timeout_ms > 0 {
            Duration::from_millis(target.timeout_ms)
        } else {
            self.timeout
        };

        // Pin one resolved upload address for header + all chunks. The
        // upload host has multiple A records and the task created by the
        // header lives on that node; re-resolving per chunk can land on
        // another node, which answers 500 "No Such Task" (seen on iOS,
        // where getaddrinfo rotates results, at chunkID=2).
        let addrs = resolve_host(&target.host, UPLOAD_PORT).map_err(|e| {
            AvatarError::NetworkError(format!(
                "stage=upload_resolve host={} image_bytes={} {e}",
                target.host,
                image.len()
            ))
        })?;
        let mut pinned = None;
        let mut last_error = None;
        for addr in &addrs {
            match http::post_to(
                &target.host,
                *addr,
                &target.path,
                &content_type,
                &form_body,
                timeout,
            ) {
                Ok(response) => {
                    pinned = Some((*addr, response));
                    break;
                }
                Err(error) => last_error = Some(error),
            }
        }
        let (upload_addr, response) = pinned.ok_or_else(|| {
            last_error.unwrap_or_else(|| {
                AvatarError::NetworkError(format!(
                    "stage=upload_header host={} no addresses",
                    target.host
                ))
            })
        })?;
        let code = self
            .backend
            .upload_header(response.status, &response.body)?;
        if code != CODE_OK {
            return Err(AvatarError::from_status_detail(
                code,
                format!(
                    "stage=upload_header backend={code} http={} host={} addr={upload_addr} image_bytes={} path={} body={}",
                    response.status,
                    target.host,
                    image.len(),
                    target.path,
                    body_snippet(&response.body)
                ),
            ));
        }

        let mut chunk_index = 0usize;
        while self.backend.stage()? == STAGE_UPLOAD {
            chunk_index += 1;
            let chunk = self
                .backend
                .upload_next_chunk()?
                .ok_or(AvatarError::InvalidState)?;
            let boundary =
                extract_chunk_boundary(&chunk.body).ok_or(AvatarError::IntegrityError)?;
            let chunk_type = format!("multipart/form-data; boundary={boundary}");
            // Up to MAX_CHUNK_ATTEMPTS sends of the same chunk on the same
            // pinned node for a transient "No Such Task" or network error
            // (timeout, reset, short read). The backend has not seen a reply
            // yet, so resending the identical chunk is safe.
            let mut attempt = 0;
            let (response, code) = loop {
                attempt += 1;
                let response = match http::post_to(
                    &target.host,
                    upload_addr,
                    &chunk.path,
                    &chunk_type,
                    &chunk.body,
                    timeout,
                ) {
                    Ok(response) => response,
                    Err(error) => {
                        if attempt < MAX_CHUNK_ATTEMPTS {
                            std::thread::sleep(CHUNK_RETRY_DELAY);
                            continue;
                        }
                        return Err(error);
                    }
                };
                let no_such_task = response.status == 500
                    && String::from_utf8_lossy(&response.body).contains("No Such Task");
                if no_such_task && attempt < MAX_CHUNK_ATTEMPTS {
                    std::thread::sleep(CHUNK_RETRY_DELAY);
                    continue;
                }
                let code = self
                    .backend
                    .upload_chunk_reply(response.status, &response.body)?;
                break (response, code);
            };
            if code != CODE_OK {
                return Err(AvatarError::from_status_detail(
                    code,
                    format!(
                        "stage=upload_chunk#{chunk_index} backend={code} http={} addr={upload_addr} image_bytes={} chunk_bytes={} attempts={attempt} path={} body={}",
                        response.status,
                        image.len(),
                        chunk.body.len(),
                        chunk.path,
                        body_snippet(&response.body)
                    ),
                ));
            }
        }

        let (code, update) = self.backend.build_user_info_update()?;
        if code != CODE_OK || update.is_empty() {
            return Err(AvatarError::from_status_detail(
                code,
                format!(
                    "stage=build_user_info_update backend={code} packet_bytes={}",
                    update.len()
                ),
            ));
        }

        match self.send_and_read(&update, true, Wanted::Update)? {
            Step::Complete => Ok(()),
            Step::Captcha => Err(AvatarError::CaptchaRequired),
            Step::Error(error) => Err(error),
            Step::Next(_) | Step::LoginDone => Err(AvatarError::ServerError(
                "stage=update_no_complete_packet".into(),
            )),
        }
    }
}

/// Short printable snippet of an HTTP response body for error detail.
fn body_snippet(body: &[u8]) -> String {
    let text: String = String::from_utf8_lossy(body)
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(200)
        .collect();
    let text = text.trim();
    if text.is_empty() {
        format!("<empty {} bytes>", body.len())
    } else {
        text.to_string()
    }
}

/// Mirrors `extractBoundary` from the reference `lib/upload.js`.
fn extract_chunk_boundary(body: &[u8]) -> Option<String> {
    let line_end = body.windows(2).position(|pair| pair == b"\r\n")?;
    if line_end < 3 || body.first() != Some(&b'-') || body.get(1) != Some(&b'-') {
        return None;
    }
    std::str::from_utf8(&body[2..line_end])
        .ok()
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_multipart_boundary_from_chunk() {
        let body = b"------garenaavatar0123456789abcdef\r\nContent-Disposition: form-data\r\n";
        assert_eq!(
            extract_chunk_boundary(body).as_deref(),
            Some("----garenaavatar0123456789abcdef")
        );
    }

    #[test]
    fn rejects_malformed_chunk_boundary() {
        assert_eq!(extract_chunk_boundary(b"not multipart"), None);
        assert_eq!(extract_chunk_boundary(b"--\r\n"), None);
    }
}
