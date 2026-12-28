// SPDX-License-Identifier: AGPL-3.0-only
// Method: original.
//
// Minimal blocking HTTP/1.1 server on std::net (one thread per connection,
// Connection: close). Enough for differential testing and the YAML
// conformance runner; a production server replaces it later. URL decoding
// (path components and query parameters) lives in the REST layer.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;

pub struct Request {
    pub method: String,
    /// the request target as sent (path and query string, still encoded)
    pub raw_uri: String,
    /// header names lowercased, in arrival order
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

pub struct Response {
    pub status: u16,
    pub body: String,
    pub headers: Vec<(String, String)>,
    /// close the connection without sending anything: what Elasticsearch's
    /// HTTP layer does when encoding the first chunk of a chunked response
    /// throws (Netty4HttpPipeliningHandler "caught exception while encoding
    /// response chunk, closing connection")
    pub close_without_reply: bool,
    /// built without the request's `filter_path`: an error body
    /// (AbstractRestChannel.newErrorBuilder) or a builder the handler
    /// asked unfiltered
    pub unfiltered: bool,
}

impl Response {
    pub fn json(status: u16, body: String) -> Response {
        Response { status, body, headers: Vec::new(), close_without_reply: false, unfiltered: false }
    }

    /// A body written by AbstractRestChannel.newErrorBuilder: `filter_path`
    /// does not apply to it.
    pub fn error_json(status: u16, body: String) -> Response {
        Response { unfiltered: true, ..Response::json(status, body) }
    }

    pub fn close_without_reply() -> Response {
        Response { close_without_reply: true, ..Response::json(500, String::new()) }
    }
}

pub type Handler = Arc<dyn Fn(Request) -> Response + Send + Sync>;

/// The stack of a connection's thread, which runs its requests: room for
/// the recursion of the deepest query a request can build (a
/// simple_query_string's nesting, `simple_query_string::MAX_NESTING`
/// levels, rewritten, weighed and scored level by level). A reservation:
/// pages are committed as the stack grows.
pub const CONNECTION_STACK_SIZE: usize = 64 << 20;

pub fn serve(addr: &str, handler: Handler) -> std::io::Result<()> {
    accept(TcpListener::bind(addr)?, handler);
    Ok(())
}

/// Serve on sockets already bound (the HTTP server's bound addresses):
/// one accepting thread for each, the last on the calling thread.
pub fn serve_listeners(mut listeners: Vec<TcpListener>, handler: Handler) -> std::io::Result<()> {
    let Some(last) = listeners.pop() else {
        return Ok(());
    };
    for listener in listeners {
        let h = handler.clone();
        std::thread::Builder::new().name("http_server_worker".into()).spawn(move || accept(listener, h))?;
    }
    accept(last, handler);
    Ok(())
}

fn accept(listener: TcpListener, handler: Handler) {
    for stream in listener.incoming() {
        let stream = match stream {
            Ok(s) => s,
            Err(_) => continue,
        };
        let h = handler.clone();
        // the node's HTTP statistics count the channel from its acceptance
        // to its close
        let channel = Channel(crate::http_stats::tracker().opened(stream.peer_addr().ok().map(|a| a.to_string())));
        let spawned = std::thread::Builder::new().stack_size(CONNECTION_STACK_SIZE).spawn(move || {
            let _ = handle_connection(stream, h, &channel);
        });
        // no thread for it: the connection is dropped, closing it
        drop(spawned);
    }
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        409 => "Conflict",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Unknown",
    }
}

/// An accepted channel's handle in the HTTP statistics; dropping it (the
/// connection's end, or no thread to serve it) records the close.
struct Channel(u64);

impl Drop for Channel {
    fn drop(&mut self) {
        crate::http_stats::tracker().closed(self.0);
    }
}

fn handle_connection(stream: TcpStream, handler: Handler, channel: &Channel) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let raw_uri = parts.next().unwrap_or("/").to_string();
    let mut content_length = 0usize;
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            let (k, v) = (k.trim().to_ascii_lowercase(), v.trim().to_string());
            if k == "content-length" {
                content_length = v.parse().unwrap_or(0);
            }
            headers.push((k, v));
        }
    }
    // http.max_content_length: an oversized request is answered 413
    // without a body, and the connection closed, before it is read
    if content_length as u64 > crate::nodes_info::MAX_CONTENT_LENGTH {
        let mut stream = stream;
        stream.write_all(b"HTTP/1.1 413 Request Entity Too Large\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")?;
        return stream.shutdown(std::net::Shutdown::Both);
    }
    let mut body = vec![0u8; content_length];
    reader.read_exact(&mut body)?;

    crate::http_stats::tracker().request(
        channel.0,
        stream.local_addr().ok().map(|a| a.to_string()),
        &crate::http_stats::RequestSeen { headers: &headers, uri: &raw_uri, body_len: body.len() as i64 },
    );
    let head = method == "HEAD";
    // AbstractHttpServerTransport.incomingRequest: the request's handling
    // time joins the NetworkService tracker the transport stats report
    // (here the whole request is handled on its connection's thread)
    let start = std::time::Instant::now();
    let resp = handler(Request { method, raw_uri, headers, body });
    es_transport::stats::network_handling_time().add_observation(start.elapsed().as_millis() as i64);
    let mut stream = stream;
    if resp.close_without_reply {
        return stream.shutdown(std::net::Shutdown::Both);
    }
    let mut out = format!("HTTP/1.1 {} {}\r\n", resp.status, reason_phrase(resp.status));
    for (k, v) in &resp.headers {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    if !resp.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) {
        out.push_str("content-type: application/json\r\n");
    }
    out.push_str(&format!("content-length: {}\r\nconnection: close\r\n\r\n", resp.body.len()));
    if !head {
        out.push_str(&resp.body);
    }
    stream.write_all(out.as_bytes())?;
    stream.flush()
}
