//! Framed TCP connection for Garena's GXX endpoint.

use crate::error::{AvatarError, CoreResult};
use crate::net::connect_tcp;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

const MAX_GXX_FRAME_BYTES: usize = 8 * 1024 * 1024;
const READ_CHUNK: usize = 16 * 1024;

pub struct GxxConnection {
    stream: TcpStream,
    buffered: Vec<u8>,
    default_timeout: Duration,
}

impl GxxConnection {
    pub fn connect(host: &str, port: u16, timeout: Duration) -> CoreResult<Self> {
        let stream = connect_tcp(host, port, timeout).map_err(|e| {
            AvatarError::NetworkError(format!("stage=gxx_connect {host}:{port} {e}"))
        })?;
        stream
            .set_read_timeout(Some(timeout))
            .map_err(|e| AvatarError::NetworkError(format!("stage=gxx_set_timeout {e}")))?;
        stream
            .set_write_timeout(Some(timeout))
            .map_err(|e| AvatarError::NetworkError(format!("stage=gxx_set_timeout {e}")))?;
        Ok(Self {
            stream,
            buffered: Vec::new(),
            default_timeout: timeout,
        })
    }

    pub fn send(&mut self, packet: &[u8]) -> CoreResult<()> {
        self.stream.write_all(packet).map_err(|e| {
            AvatarError::NetworkError(format!("stage=gxx_send bytes={} {e}", packet.len()))
        })
    }

    pub fn read_frame(&mut self) -> CoreResult<Vec<u8>> {
        self.stream
            .set_read_timeout(Some(self.default_timeout))
            .map_err(|e| AvatarError::NetworkError(format!("stage=gxx_set_timeout {e}")))?;
        loop {
            if self.buffered.len() >= 4 {
                let length =
                    u32::from_le_bytes(self.buffered[..4].try_into().expect("four bytes")) as usize;
                if length > MAX_GXX_FRAME_BYTES {
                    return Err(AvatarError::IntegrityError);
                }
                let total = 4usize
                    .checked_add(length)
                    .ok_or(AvatarError::IntegrityError)?;
                if self.buffered.len() >= total {
                    let frame = self.buffered[..total].to_vec();
                    self.buffered.drain(..total);
                    return Ok(frame);
                }
            }

            let mut chunk = [0u8; READ_CHUNK];
            match self.stream.read(&mut chunk) {
                Ok(0) => {
                    return Err(AvatarError::NetworkError(format!(
                        "stage=gxx_read closed buffered={}",
                        self.buffered.len()
                    )))
                }
                Ok(n) => {
                    if self.buffered.len().saturating_add(n) > MAX_GXX_FRAME_BYTES + 4 {
                        return Err(AvatarError::IntegrityError);
                    }
                    self.buffered.extend_from_slice(&chunk[..n]);
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(AvatarError::NetworkError(format!("stage=gxx_read {e}"))),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn sends_frames_and_reads_them_back_in_order() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut first = vec![0u8; 4 + 5];
            stream.read_exact(&mut first).unwrap();
            assert_eq!(&first[4..], b"hello");
            // Deliberately split one frame across multiple TCP writes.
            let second = [7, 0, 0, 0, b'w', b'o', b'r', b'l', b'd', b'!', b'!'];
            stream.write_all(&second[..3]).unwrap();
            thread::sleep(Duration::from_millis(20));
            stream.write_all(&second[3..]).unwrap();
            thread::sleep(Duration::from_millis(100));
        });
        let mut client = GxxConnection::connect("127.0.0.1", port, Duration::from_secs(3)).unwrap();
        client
            .send(&[5, 0, 0, 0, b'h', b'e', b'l', b'l', b'o'])
            .unwrap();
        assert_eq!(client.read_frame().unwrap(), b"\x07\x00\x00\x00world!!");
        server.join().unwrap();
    }
}
