// SPDX-License-Identifier: AGPL-3.0-only
// Method: original (a minimal HTTP/1.1 client; the request encoding follows
// what the low-level Java REST client puts on the wire: path parts quoted
// as java.net.URI quotes a path and made ASCII by URI.toASCIIString, query
// parameters form-encoded as URLEncodedUtils.format does, header values
// read as ISO-8859-1).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

pub struct Response {
    pub method: String,
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

impl Response {
    pub fn header_values(&self, name: &str) -> Vec<String> {
        self.headers.iter().filter(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone()).collect()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// One path part, quoted the way the Java client builds the request path:
/// java.net.URI keeps unreserved, punctuation, '@' and non-ASCII
/// characters, the request line is its ASCII form, and '/' inside a part is
/// escaped by hand.
pub fn encode_path_part(part: &str) -> String {
    let mut out = String::new();
    for c in part.chars() {
        let keep = c.is_ascii_alphanumeric() || "_-!.~'()*,;:$&+=@".contains(c);
        if keep {
            out.push(c);
        } else {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

/// application/x-www-form-urlencoded, as URLEncodedUtils.format.
pub fn form_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Appends a line to the file the YAML_RUNNER_TRACE environment variable
/// names, if any: a diagnostic trace of every request and how it ended.
fn trace(line: &str) {
    if let Ok(path) = std::env::var("YAML_RUNNER_TRACE") {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "{line}");
        }
    }
}

pub fn request(
    host: &str,
    method: &str,
    path_and_query: &str,
    headers: &[(String, String)],
    body: Option<&[u8]>,
) -> Result<Response, String> {
    let started = std::time::Instant::now();
    trace(&format!("> {method} {path_and_query}"));
    let result = send(host, method, path_and_query, headers, body);
    let outcome = match &result {
        Ok(r) => r.status.to_string(),
        Err(e) => format!("error: {e}"),
    };
    trace(&format!("< {} in {} ms", outcome, started.elapsed().as_millis()));
    result
}

fn send(
    host: &str,
    method: &str,
    path_and_query: &str,
    headers: &[(String, String)],
    body: Option<&[u8]>,
) -> Result<Response, String> {
    let mut stream = TcpStream::connect(host).map_err(|e| format!("connect {host}: {e}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(300))).ok();
    stream.set_nodelay(true).ok();
    let mut req = format!("{method} {path_and_query} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
    for (n, v) in headers {
        req.push_str(&format!("{n}: {v}\r\n"));
    }
    if let Some(b) = body {
        req.push_str(&format!("Content-Length: {}\r\n", b.len()));
    }
    req.push_str("\r\n");
    let mut bytes = req.into_bytes();
    if let Some(b) = body {
        bytes.extend_from_slice(b);
    }
    stream.write_all(&bytes).map_err(|e| format!("write: {e}"))?;
    let mut r = BufReader::new(stream);
    let mut status_line = Vec::new();
    r.read_until(b'\n', &mut status_line).map_err(|e| format!("read: {e}"))?;
    let status_line = latin1(&status_line);
    let mut parts = status_line.trim_end().splitn(3, ' ');
    let _version = parts.next();
    let status: u16 = parts.next().and_then(|s| s.parse().ok()).ok_or_else(|| format!("bad status line [{status_line}]"))?;
    let reason = parts.next().unwrap_or("").to_string();
    let mut headers_out = Vec::new();
    loop {
        let mut line = Vec::new();
        r.read_until(b'\n', &mut line).map_err(|e| format!("read: {e}"))?;
        let line = latin1(&line);
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        if let Some((n, v)) = line.split_once(':') {
            headers_out.push((n.trim().to_string(), v.trim().to_string()));
        }
    }
    let resp_header = |name: &str| headers_out.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone());
    let no_body = method == "HEAD" || status / 100 == 1 || status == 204 || status == 304;
    let body = if no_body {
        None
    } else if resp_header("transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        let mut out = Vec::new();
        loop {
            let mut size_line = Vec::new();
            r.read_until(b'\n', &mut size_line).map_err(|e| format!("read: {e}"))?;
            let size_text = latin1(&size_line);
            let size = usize::from_str_radix(size_text.trim().split(';').next().unwrap_or("0"), 16)
                .map_err(|_| format!("bad chunk size [{size_text}]"))?;
            if size == 0 {
                break;
            }
            let mut chunk = vec![0u8; size + 2];
            r.read_exact(&mut chunk).map_err(|e| format!("read: {e}"))?;
            out.extend_from_slice(&chunk[..size]);
        }
        Some(out)
    } else if let Some(len) = resp_header("content-length").and_then(|v| v.parse::<usize>().ok()) {
        let mut out = vec![0u8; len];
        r.read_exact(&mut out).map_err(|e| format!("read: {e}"))?;
        Some(out)
    } else {
        let mut out = Vec::new();
        r.read_to_end(&mut out).map_err(|e| format!("read: {e}"))?;
        Some(out)
    };
    // an entity of length zero is no entity for the Java client
    let body = body.filter(|b| !b.is_empty() || resp_header("content-type").is_some());
    Ok(Response { method: method.to_string(), status, reason, headers: headers_out, body })
}

fn latin1(b: &[u8]) -> String {
    b.iter().map(|&c| c as char).collect()
}
