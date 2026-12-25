// SPDX-License-Identifier: AGPL-3.0-only
// Method: original (a minimal blocking HTTP/1.1 client for the requests a
// reindex from a remote cluster sends; one connection per request).
//
// The request goes out as `METHOD path?query HTTP/1.1` with a Host header,
// the headers given and, with a body, its Content-Length; the response is
// read whole: its status line as sent, its headers, its body (by
// Content-Length, chunked, or up to the end of the connection). The
// connection gets the connect timeout, its reads and writes the socket
// timeout (zero: none). Plain http only: a TLS connection is the caller's
// refusal to make.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// A response as read off the connection.
pub(crate) struct HttpResponse {
    /// the status line without its line end, e.g. `HTTP/1.1 400 Bad Request`
    pub status_line: String,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    /// None for a response without an entity (HEAD, 1xx, 204, 304); an
    /// empty body otherwise
    pub body: Option<Vec<u8>>,
}

impl HttpResponse {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// Why a request got no response.
pub(crate) enum HttpError {
    /// no connection could be made (refused, unreachable, unresolvable)
    Connect(std::io::Error),
    /// a read or write waited longer than the socket timeout; the number
    /// of the connection (counted over the process) it happened on
    SocketTimeout { timeout_ms: u64, connection: u64 },
    /// the connection failed after it was made, or the response is not
    /// HTTP
    Io(String),
}

/// The connections made so far, numbered from 0.
static CONNECTIONS: AtomicU64 = AtomicU64::new(0);

/// Sends one request to `host:port` (a bracketed IPv6 literal allowed)
/// and reads its response.
#[allow(clippy::too_many_arguments)]
pub(crate) fn send(
    host: &str,
    port: u16,
    method: &str,
    path_and_query: &str,
    headers: &[(String, String)],
    body: Option<&[u8]>,
    connect_timeout: Duration,
    socket_timeout: Duration,
) -> Result<HttpResponse, HttpError> {
    let bare = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
    let addrs: Vec<_> = (bare, port).to_socket_addrs().map_err(HttpError::Connect)?.collect();
    let mut last = std::io::Error::new(std::io::ErrorKind::NotFound, "no address to connect to");
    let mut stream = None;
    for addr in addrs {
        let attempt = if connect_timeout.is_zero() {
            TcpStream::connect(addr)
        } else {
            TcpStream::connect_timeout(&addr, connect_timeout)
        };
        match attempt {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(e) => last = e,
        }
    }
    let stream = stream.ok_or(HttpError::Connect(last))?;
    let connection = CONNECTIONS.fetch_add(1, Ordering::Relaxed);
    let timeout = (!socket_timeout.is_zero()).then_some(socket_timeout);
    stream.set_read_timeout(timeout).ok();
    stream.set_write_timeout(timeout).ok();
    stream.set_nodelay(true).ok();
    let io = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => {
            HttpError::SocketTimeout { timeout_ms: socket_timeout.as_millis() as u64, connection }
        }
        _ => HttpError::Io(e.to_string()),
    };
    let host_header = if port == 80 { host.to_string() } else { format!("{host}:{port}") };
    let mut head = format!("{method} {path_and_query} HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\n");
    for (n, v) in headers {
        head.push_str(&format!("{n}: {v}\r\n"));
    }
    if let Some(b) = body {
        head.push_str(&format!("Content-Length: {}\r\n", b.len()));
    }
    head.push_str("\r\n");
    let mut bytes = head.into_bytes();
    if let Some(b) = body {
        bytes.extend_from_slice(b);
    }
    let mut writer = stream.try_clone().map_err(io)?;
    writer.write_all(&bytes).map_err(io)?;
    let mut r = BufReader::new(stream);
    let line = |r: &mut BufReader<TcpStream>| -> Result<String, HttpError> {
        let mut buf = Vec::new();
        r.read_until(b'\n', &mut buf).map_err(io)?;
        Ok(buf.iter().map(|&c| c as char).collect::<String>().trim_end_matches(['\r', '\n']).to_string())
    };
    let status_line = line(&mut r)?;
    let status = status_line
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|_| status_line.starts_with("HTTP/"))
        .ok_or_else(|| HttpError::Io(format!("The target server failed to respond with a valid HTTP response [{status_line}]")))?;
    let mut response_headers = Vec::new();
    loop {
        let l = line(&mut r)?;
        if l.is_empty() {
            break;
        }
        if let Some((n, v)) = l.split_once(':') {
            response_headers.push((n.trim().to_string(), v.trim().to_string()));
        }
    }
    let header = |name: &str| response_headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone());
    let body = if method == "HEAD" || status / 100 == 1 || status == 204 || status == 304 {
        None
    } else if header("transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        let mut out = Vec::new();
        loop {
            let size_line = line(&mut r)?;
            let size = usize::from_str_radix(size_line.trim().split(';').next().unwrap_or("0"), 16)
                .map_err(|_| HttpError::Io(format!("Bad chunk header: {size_line}")))?;
            if size == 0 {
                break;
            }
            let mut chunk = vec![0u8; size + 2];
            r.read_exact(&mut chunk).map_err(io)?;
            out.extend_from_slice(&chunk[..size]);
        }
        Some(out)
    } else if let Some(len) = header("content-length").and_then(|v| v.parse::<usize>().ok()) {
        let mut out = vec![0u8; len];
        r.read_exact(&mut out).map_err(io)?;
        Some(out)
    } else {
        let mut out = Vec::new();
        r.read_to_end(&mut out).map_err(io)?;
        Some(out)
    };
    Ok(HttpResponse { status_line, status, headers: response_headers, body })
}
