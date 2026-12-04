//! Loopback HTTP/HTTPS proxy for AppContainer commands with network access.
//!
//! The Windows AppContainer's network isolation drops direct egress even when
//! the `internetClient` capability is enabled (verified: curl/Node time out).
//! The working path is a host-side proxy: the sandbox reaches 127.0.0.1 (after
//! a per-profile loopback exemption) and the proxy performs the real request
//! from AIO's host process. The proxy is transient (one per command), bound to
//! a random loopback port, and supports CONNECT tunnels plus plain HTTP.
//!
//! Raw TCP (SSH, database protocols) is not proxied; clients must honor the
//! standard `*_PROXY` environment variables (curl, git, npm, Node 24+ with
//! `NODE_USE_ENV_PROXY`).

use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const HEADER_LIMIT: usize = 64 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(30);

/// A running loopback proxy. Dropping it stops the accept loop.
pub(crate) struct HostProxy {
    url: String,
    addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl HostProxy {
    pub(crate) fn start() -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let shutdown = Arc::new(AtomicBool::new(false));
        let flag = shutdown.clone();
        let handle = thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        thread::spawn(move || {
                            let _ = handle_client(stream);
                        });
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(25));
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(Self {
            url: format!("http://127.0.0.1:{}", addr.port()),
            addr,
            shutdown,
            handle: Some(handle),
        })
    }

    pub(crate) fn url(&self) -> &str {
        &self.url
    }
}

impl Drop for HostProxy {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        // Wake the non-blocking accept loop.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(200));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn handle_client(mut client: TcpStream) -> std::io::Result<()> {
    client.set_read_timeout(Some(IO_TIMEOUT))?;
    client.set_write_timeout(Some(IO_TIMEOUT))?;
    let mut buffer = Vec::with_capacity(8192);
    let mut chunk = [0u8; 4096];
    loop {
        let read = client.read(&mut chunk)?;
        if read == 0 {
            return Ok(());
        }
        buffer.extend_from_slice(&chunk[..read]);
        if find_headers_end(&buffer).is_some() {
            break;
        }
        if buffer.len() > HEADER_LIMIT {
            return Ok(());
        }
    }
    let split = find_headers_end(&buffer).expect("checked above");
    let head = String::from_utf8_lossy(&buffer[..split]).into_owned();
    let body = &buffer[split..];
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut request_parts = request_line.split_whitespace();
    let method = request_parts.next().unwrap_or_default();
    let target = request_parts.next().unwrap_or_default();

    if method.eq_ignore_ascii_case("CONNECT") {
        let upstream = connect_target(target, 443)?;
        client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;
        return tunnel(client, upstream);
    }

    // Plain HTTP proxy request: absolute-form URI, origin server on port 80.
    let Some(rest) = target.strip_prefix("http://") else {
        return Ok(());
    };
    let (authority, path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, "/"),
    };
    let mut upstream = connect_target(authority, 80)?;
    let mut forwarded = format!("{method} {path} HTTP/1.1\r\n");
    let mut has_connection = false;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("proxy-connection:") {
            continue;
        }
        if lower.starts_with("connection:") {
            has_connection = true;
        }
        forwarded.push_str(line);
        forwarded.push_str("\r\n");
    }
    if !has_connection {
        forwarded.push_str("Connection: close\r\n");
    }
    forwarded.push_str("\r\n");
    upstream.write_all(forwarded.as_bytes())?;
    if !body.is_empty() {
        upstream.write_all(body)?;
    }
    std::io::copy(&mut upstream, &mut client)?;
    Ok(())
}

fn find_headers_end(buffer: &[u8]) -> Option<usize> {
    buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|index| index + 4)
}

fn connect_target(target: &str, default_port: u16) -> std::io::Result<TcpStream> {
    let address = if target
        .rsplit_once(':')
        .is_some_and(|(_, port)| !port.is_empty() && port.chars().all(|ch| ch.is_ascii_digit()))
    {
        target.to_string()
    } else {
        format!("{target}:{default_port}")
    };
    let stream = TcpStream::connect(&address)?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    Ok(stream)
}

fn tunnel(mut client: TcpStream, mut upstream: TcpStream) -> std::io::Result<()> {
    let mut client_reader = client.try_clone()?;
    let mut upstream_writer = upstream.try_clone()?;
    let forward = thread::spawn(move || {
        let _ = std::io::copy(&mut client_reader, &mut upstream_writer);
        let _ = upstream_writer.shutdown(Shutdown::Write);
    });
    let _ = std::io::copy(&mut upstream, &mut client);
    let _ = client.shutdown(Shutdown::Write);
    let _ = forward.join();
    Ok(())
}
