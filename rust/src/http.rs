//! Small HTTP/1.1 client for Garena's upload and captcha endpoints.
//!
//! The supplied Garena flow uses plain HTTP for these two endpoints, so this
//! module deliberately does not pull in a TLS stack. It supports fixed-length,
//! chunked and close-delimited response bodies.

use crate::error::{AvatarError, CoreResult};
use crate::net::{connect_addr, connect_tcp};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_HEADER_LINES: usize = 256;
const MAX_RESPONSE_BODY: usize = 24 * 1024 * 1024;
const GARENA_USER_AGENT: &str = "GarenaGas/2.4.6.107 (Linux; Android 13) light";

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

pub fn post(
    host: &str,
    port: u16,
    path: &str,
    content_type: &str,
    body: &[u8],
    timeout: Duration,
) -> CoreResult<HttpResponse> {
    let host_header = host_header(host, port);
    let head = format!(
        "POST {path} HTTP/1.1\r\nHost: {host_header}\r\nAccept: */*\r\nConnection: close\r\nUser-Agent: {GARENA_USER_AGENT}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    request(host, port, head.as_bytes(), Some(body), timeout)
}

/// POST to a pinned resolved address (Host header still uses `host`), so a
/// multi-request upload sequence stays on the same server node.
pub fn post_to(
    host: &str,
    addr: SocketAddr,
    path: &str,
    content_type: &str,
    body: &[u8],
    timeout: Duration,
) -> CoreResult<HttpResponse> {
    let host_header = host_header(host, addr.port());
    let head = format!(
        "POST {path} HTTP/1.1\r\nHost: {host_header}\r\nAccept: */*\r\nConnection: close\r\nUser-Agent: {GARENA_USER_AGENT}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let stream = connect_addr(&addr, timeout)
        .map_err(|e| AvatarError::NetworkError(format!("stage=http_connect {host}@{addr} {e}")))?;
    send_request(
        stream,
        &format!("{host}@{addr}"),
        head.as_bytes(),
        Some(body),
        timeout,
    )
}

pub fn get(host: &str, port: u16, path: &str, timeout: Duration) -> CoreResult<HttpResponse> {
    let host_header = host_header(host, port);
    let head = format!(
        "GET {path} HTTP/1.1\r\nHost: {host_header}\r\nAccept: */*\r\nConnection: close\r\n\r\n"
    );
    request(host, port, head.as_bytes(), None, timeout)
}

fn host_header(host: &str, port: u16) -> String {
    if port == 80 {
        host.to_string()
    } else {
        format!("{host}:{port}")
    }
}

fn request(
    host: &str,
    port: u16,
    head: &[u8],
    body: Option<&[u8]>,
    timeout: Duration,
) -> CoreResult<HttpResponse> {
    let stream = connect_tcp(host, port, timeout)
        .map_err(|e| AvatarError::NetworkError(format!("stage=http_connect {host}:{port} {e}")))?;
    send_request(stream, &format!("{host}:{port}"), head, body, timeout)
}

fn send_request(
    mut stream: TcpStream,
    label: &str,
    head: &[u8],
    body: Option<&[u8]>,
    timeout: Duration,
) -> CoreResult<HttpResponse> {
    stream
        .set_read_timeout(Some(timeout))
        .map_err(|e| AvatarError::NetworkError(format!("stage=http_set_timeout {e}")))?;
    stream
        .set_write_timeout(Some(timeout))
        .map_err(|e| AvatarError::NetworkError(format!("stage=http_set_timeout {e}")))?;
    stream
        .write_all(head)
        .map_err(|e| AvatarError::NetworkError(format!("stage=http_write_head {label} {e}")))?;
    if let Some(body) = body {
        stream.write_all(body).map_err(|e| {
            AvatarError::NetworkError(format!(
                "stage=http_write_body {label} bytes={} {e}",
                body.len()
            ))
        })?;
    }
    stream
        .flush()
        .map_err(|e| AvatarError::NetworkError(format!("stage=http_flush {e}")))?;
    read_response(stream)
}

fn read_response(stream: TcpStream) -> CoreResult<HttpResponse> {
    let mut reader = BufReader::new(stream);
    let mut header_bytes = 0usize;
    loop {
        let line = read_line(&mut reader, MAX_HEADER_BYTES.saturating_sub(header_bytes))?;
        header_bytes = header_bytes.saturating_add(line.len());
        let status = parse_status_line(&line)?;
        let mut headers: HashMap<String, String> = HashMap::new();
        let mut headers_complete = false;
        for _ in 0..MAX_HEADER_LINES {
            let line = read_line(&mut reader, MAX_HEADER_BYTES.saturating_sub(header_bytes))?;
            header_bytes = header_bytes.saturating_add(line.len());
            if line.is_empty() {
                headers_complete = true;
                break;
            }
            if header_bytes >= MAX_HEADER_BYTES {
                return Err(AvatarError::HttpError(format!(
                    "stage=http_headers too large ({header_bytes} bytes)"
                )));
            }
            if let Some(colon) = line.iter().position(|byte| *byte == b':') {
                let name = String::from_utf8_lossy(&line[..colon])
                    .trim()
                    .to_ascii_lowercase();
                let value = String::from_utf8_lossy(&line[colon + 1..])
                    .trim()
                    .to_string();
                headers.insert(name, value);
            }
        }
        if !headers_complete {
            return Err(AvatarError::HttpError(format!(
                "stage=http_headers incomplete (>{MAX_HEADER_LINES} lines)"
            )));
        }
        if (100..200).contains(&status) {
            // Skip an interim response such as "100 Continue" and read the real one.
            continue;
        }
        let body = if status == 204 || status == 304 {
            Vec::new()
        } else if headers
            .get("transfer-encoding")
            .map(|value| value.to_ascii_lowercase().contains("chunked"))
            .unwrap_or(false)
        {
            read_chunked_body(&mut reader)?
        } else if let Some(length) = headers.get("content-length") {
            let length: usize = length.parse().map_err(|_| {
                AvatarError::HttpError(format!("stage=http_content_length invalid: {length:?}"))
            })?;
            if length > MAX_RESPONSE_BODY {
                return Err(AvatarError::HttpError(format!(
                    "stage=http_content_length too large: {length}"
                )));
            }
            let mut body = vec![0u8; length];
            reader.read_exact(&mut body).map_err(|e| {
                AvatarError::NetworkError(format!("stage=http_read_body len={length} {e}"))
            })?;
            body
        } else {
            read_to_end_limited(&mut reader, MAX_RESPONSE_BODY)?
        };
        return Ok(HttpResponse { status, body });
    }
}

fn read_line<R: BufRead>(reader: &mut R, remaining: usize) -> CoreResult<Vec<u8>> {
    if remaining == 0 {
        return Err(AvatarError::HttpError(
            "stage=http_read_line header limit reached".into(),
        ));
    }
    let limit = remaining.min(MAX_HEADER_BYTES);
    let mut line = Vec::new();
    let read = reader
        .by_ref()
        .take(limit as u64)
        .read_until(b'\n', &mut line)
        .map_err(|e| AvatarError::NetworkError(format!("stage=http_read_line {e}")))?;
    if read == 0 {
        return Err(AvatarError::NetworkError(
            "stage=http_read_line connection closed with no response".into(),
        ));
    }
    if !line.ends_with(b"\n") {
        return Err(AvatarError::HttpError(format!(
            "stage=http_read_line missing newline (len={read})"
        )));
    }
    while matches!(line.last(), Some(b'\n' | b'\r')) {
        line.pop();
    }
    Ok(line)
}

fn parse_status_line(line: &[u8]) -> CoreResult<u16> {
    let text = std::str::from_utf8(line).map_err(|_| {
        AvatarError::HttpError(format!(
            "stage=http_status_line not utf8: {:?}",
            String::from_utf8_lossy(line)
        ))
    })?;
    let mut parts = text.split_whitespace();
    let version = parts
        .next()
        .ok_or_else(|| AvatarError::HttpError("stage=http_status_line empty".into()))?;
    if !version.starts_with("HTTP/") {
        return Err(AvatarError::HttpError(format!(
            "stage=http_status_line bad: {text:?}"
        )));
    }
    parts
        .next()
        .ok_or_else(|| {
            AvatarError::HttpError(format!("stage=http_status_line missing code: {text:?}"))
        })?
        .parse::<u16>()
        .map_err(|_| AvatarError::HttpError(format!("stage=http_status_line bad code: {text:?}")))
}

fn read_chunked_body<R: BufRead>(reader: &mut R) -> CoreResult<Vec<u8>> {
    let mut body = Vec::new();
    let mut chunk_count = 0usize;
    loop {
        chunk_count += 1;
        if chunk_count > 100_000 {
            return Err(AvatarError::HttpError(
                "stage=http_chunked too many chunks".into(),
            ));
        }
        let line = read_line(reader, MAX_HEADER_BYTES)?;
        let text = std::str::from_utf8(&line)
            .map_err(|_| AvatarError::HttpError("stage=http_chunked size line not utf8".into()))?;
        let size_text = text.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_text, 16).map_err(|_| {
            AvatarError::HttpError(format!("stage=http_chunked bad size: {size_text:?}"))
        })?;
        if size == 0 {
            // Consume optional trailers until the terminating empty line.
            for _ in 0..MAX_HEADER_LINES {
                let trailer = read_line(reader, MAX_HEADER_BYTES)?;
                if trailer.is_empty() {
                    break;
                }
            }
            return Ok(body);
        }
        if size > MAX_RESPONSE_BODY || body.len().saturating_add(size) > MAX_RESPONSE_BODY {
            return Err(AvatarError::HttpError(format!(
                "stage=http_chunked size too large: {size}"
            )));
        }
        let old_len = body.len();
        body.resize(old_len + size, 0);
        reader.read_exact(&mut body[old_len..]).map_err(|e| {
            AvatarError::NetworkError(format!("stage=http_read_chunk size={size} {e}"))
        })?;
        let mut crlf = [0u8; 2];
        reader
            .read_exact(&mut crlf)
            .map_err(|e| AvatarError::NetworkError(format!("stage=http_read_chunk_crlf {e}")))?;
        if crlf != *b"\r\n" {
            return Err(AvatarError::HttpError(format!(
                "stage=http_chunked missing crlf: {crlf:?}"
            )));
        }
    }
}

fn read_to_end_limited<R: Read>(reader: &mut R, limit: usize) -> CoreResult<Vec<u8>> {
    let mut body = Vec::new();
    let read = reader
        .take((limit as u64).saturating_add(1))
        .read_to_end(&mut body)
        .map_err(|e| AvatarError::NetworkError(format!("stage=http_read_to_end {e}")))?;
    if read > limit {
        return Err(AvatarError::HttpError(format!(
            "stage=http_body too large (>{limit})"
        )));
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    fn serve_once(response: &'static [u8]) -> (u16, thread::JoinHandle<()>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            stream.write_all(response).unwrap();
        });
        (port, handle)
    }

    #[test]
    fn parses_content_length_response() {
        let (port, handle) = serve_once(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 5\r\n\r\nhello",
        );
        let response = get("127.0.0.1", port, "/", Duration::from_secs(3)).unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.body, b"hello");
        handle.join().unwrap();
    }

    #[test]
    fn parses_chunked_response() {
        let (port, handle) = serve_once(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n",
        );
        let response = get("127.0.0.1", port, "/", Duration::from_secs(3)).unwrap();
        assert_eq!(response.body, b"hello world");
        handle.join().unwrap();
    }

    #[test]
    fn captures_non_success_status() {
        let (port, handle) =
            serve_once(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 7\r\n\r\ndenied!");
        let response = get("127.0.0.1", port, "/", Duration::from_secs(3)).unwrap();
        assert_eq!(response.status, 403);
        assert_eq!(response.body, b"denied!");
        handle.join().unwrap();
    }

    #[test]
    fn post_sends_body_and_content_type() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let request_bytes = read_http_request(&mut stream);
            let request = String::from_utf8_lossy(&request_bytes);
            assert!(request.starts_with("POST /upload HTTP/1.1\r\n"));
            assert!(request.contains("Content-Type: multipart/form-data; boundary=xyz\r\n"));
            assert!(request.ends_with("\r\n\r\npayload"));
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .unwrap();
        });
        let response = post(
            "127.0.0.1",
            port,
            "/upload",
            "multipart/form-data; boundary=xyz",
            b"payload",
            Duration::from_secs(3),
        )
        .unwrap();
        assert_eq!(response.status, 200);
        handle.join().unwrap();
    }

    /// Reads headers and exactly Content-Length body bytes. A single `read`
    /// is not enough because headers and body can arrive in separate writes.
    fn read_http_request(stream: &mut TcpStream) -> Vec<u8> {
        let mut request = Vec::new();
        let mut buffer = [0u8; 4096];
        let mut expected_length = None;
        loop {
            let read = stream.read(&mut buffer).unwrap();
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            if expected_length.is_none() {
                if let Some(header_end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&request[..header_end]);
                    let content_length = headers
                        .lines()
                        .find_map(|line| {
                            line.strip_prefix("Content-Length: ")
                                .and_then(|value| value.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    expected_length = Some(header_end + 4 + content_length);
                }
            }
            if expected_length.is_some_and(|end| request.len() >= end) {
                break;
            }
        }
        request
    }
}
