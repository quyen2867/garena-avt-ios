use std::io;
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

/// Resolves a host and connects to the first reachable address.
pub fn connect_tcp(host: &str, port: u16, timeout: Duration) -> io::Result<TcpStream> {
    let addrs = (host, port).to_socket_addrs()?;
    let mut last_error = None;
    let mut saw_address = false;
    for addr in addrs {
        saw_address = true;
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(err) => last_error = Some(err),
        }
    }
    Err(last_error.unwrap_or_else(|| {
        if saw_address {
            io::Error::other("connection failed")
        } else {
            io::Error::new(io::ErrorKind::AddrNotAvailable, "host did not resolve")
        }
    }))
}
