use std::io;
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

/// Resolves a host and connects to the first reachable address.
pub fn connect_tcp(host: &str, port: u16, timeout: Duration) -> io::Result<TcpStream> {
    // Garena endpoints are IPv4; on iOS carrier/NAT64 networks an IPv6
    // result can be tried first and stall or fail, so prefer IPv4.
    let mut addrs: Vec<_> = (host, port).to_socket_addrs()?.collect();
    addrs.sort_by_key(|addr| addr.is_ipv6());
    let deadline = Instant::now() + timeout;
    let total = addrs.len();
    let mut last_error = None;
    for (idx, addr) in addrs.iter().enumerate() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let left = (total - idx) as u32;
        let attempt_timeout = if left == 1 {
            remaining
        } else {
            // Avoid letting one dead address consume the entire budget.
            remaining.min((remaining / left).max(Duration::from_secs(5)))
        };
        match TcpStream::connect_timeout(addr, attempt_timeout) {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(err) => last_error = Some(err),
        }
    }
    Err(last_error.unwrap_or_else(|| {
        if total > 0 {
            io::Error::new(io::ErrorKind::TimedOut, "connection timed out")
        } else {
            io::Error::new(io::ErrorKind::AddrNotAvailable, "host did not resolve")
        }
    }))
}
