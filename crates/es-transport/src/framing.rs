// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   transport/TcpHeader.java (the fixed header, writeHeader)
//   transport/TransportStatus.java (the status bits)
//   transport/TransportKeepAlive.java (the ping message)
//   transport/TcpTransport.java (readMessageLength, readHeaderBuffer and
//     its HTTP, TLS and format checks)
//   transport/InboundDecoder.java (readHeader, the version checks)
//   transport/Header.java (finishParsingHeader)
//   transport/OutboundHandler.java (serialize: the variable header, the
//     status of a response)
//   common/util/concurrent/ThreadContext.java (readHeadersFromStream,
//     writeTo: the headers a message carries)
//
// A transport message is `E` `S`, a big-endian int counting the bytes that
// follow, the request id (long), a status byte, the sender's transport
// version (int) and the size of the variable header (int); then the
// variable header (the thread context's request headers and response
// headers, and for a request its action name) and the body. Six bytes
// `E` `S` -1 are a keep-alive ping.
//
// JVM artifact: the decoder's incremental fragments over recycled pages -
// replaced by reading whole messages from a buffered stream.

use es_codec::stream::{StreamIn, StreamOut};

use crate::version::TransportVersion;

pub const MARKER_BYTES_SIZE: usize = 2;
pub const MESSAGE_LENGTH_SIZE: usize = 4;
/// the marker and the length: what precedes the counted bytes
pub const BYTES_REQUIRED_FOR_MESSAGE_SIZE: usize = MARKER_BYTES_SIZE + MESSAGE_LENGTH_SIZE;
const REQUEST_ID_SIZE: usize = 8;
const STATUS_SIZE: usize = 1;
const VERSION_ID_SIZE: usize = 4;
const VARIABLE_HEADER_SIZE: usize = 4;
/// TcpHeader.HEADER_SIZE
pub const HEADER_SIZE: usize =
    BYTES_REQUIRED_FOR_MESSAGE_SIZE + REQUEST_ID_SIZE + STATUS_SIZE + VERSION_ID_SIZE + VARIABLE_HEADER_SIZE;
/// TransportKeepAlive.PING_DATA_SIZE
pub const PING_DATA_SIZE: i32 = -1;
/// TransportKeepAlive's PING_MESSAGE
pub const PING_MESSAGE: [u8; 6] = [b'E', b'S', 0xff, 0xff, 0xff, 0xff];

pub const STATUS_REQRES: u8 = 1 << 0;
pub const STATUS_ERROR: u8 = 1 << 1;
pub const STATUS_COMPRESS: u8 = 1 << 2;
pub const STATUS_HANDSHAKE: u8 = 1 << 3;

/// What the first six bytes of a message tell: a ping, or the number of
/// bytes that follow them.
#[derive(Debug, PartialEq, Eq)]
pub enum MessageLength {
    Ping,
    Message(usize),
}

/// The ways readMessageLength refuses a stream, each closing the channel.
#[derive(Debug, PartialEq, Eq)]
pub enum FrameError {
    /// HttpRequestOnTransportException: the server answers its message as
    /// raw bytes before it closes the channel
    HttpRequest(String),
    /// StreamCorruptedException
    StreamCorrupted(String),
    /// IllegalArgumentException
    IllegalArgument(String),
    /// IllegalStateException
    IllegalState(String),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FrameError::HttpRequest(m) | FrameError::StreamCorrupted(m) | FrameError::IllegalArgument(m) | FrameError::IllegalState(m) => {
                f.write_str(m)
            }
        }
    }
}

/// TcpTransport.THIRTY_PER_HEAP_SIZE: 30% of the JVM's maximum heap. The
/// node has no heap; the limit stands at its value for the 1 GiB default
/// heap of a small node, as a bound on what one message may make it
/// allocate.
pub const MAX_MESSAGE_SIZE: i64 = (1024 * 1024 * 1024) * 3 / 10;

/// TcpTransport.readHeaderBuffer: the message length from the first six
/// bytes (a ping is length -1).
pub fn read_message_length(head: &[u8; 6]) -> Result<MessageLength, FrameError> {
    if head[0] != b'E' || head[1] != b'S' {
        let starts = |p: &str| head.starts_with(p.as_bytes());
        if ["GET", "POST", "PUT", "HEAD", "DELETE", "OPTION", "PATCH", "TRACE"].iter().any(|p| starts(p)) {
            return Err(FrameError::HttpRequest("This is not an HTTP port".into()));
        }
        if starts("HTTP") {
            return Err(FrameError::StreamCorrupted(
                "received HTTP response on transport port, ensure that transport port (not HTTP port) of a remote node is specified in the configuration".into(),
            ));
        }
        let first_bytes = format!("({:x},{:x},{:x},{:x})", head[0], head[1], head[2], head[3]);
        if appears_to_be_tls(head) {
            return Err(FrameError::StreamCorrupted(format!(
                "SSL/TLS request received but SSL/TLS is not enabled on this node, got {first_bytes}"
            )));
        }
        return Err(FrameError::StreamCorrupted(format!("invalid internal transport message format, got {first_bytes}")));
    }
    let length = i32::from_be_bytes([head[2], head[3], head[4], head[5]]);
    if length == PING_DATA_SIZE {
        return Ok(MessageLength::Ping);
    }
    if length <= 0 {
        return Err(FrameError::StreamCorrupted(format!("invalid data length: {length}")));
    }
    if i64::from(length) > MAX_MESSAGE_SIZE {
        return Err(FrameError::IllegalArgument(format!(
            "illegal transport message of size [{}] which exceeds 30% of this node's heap size [{}], closing connection",
            byte_size(i64::from(length)),
            byte_size(MAX_MESSAGE_SIZE)
        )));
    }
    Ok(MessageLength::Message(length as usize))
}

/// TcpTransport.appearsToBeTLS: a TLS record header (content type 0x15 to
/// 0x18, then major version 3).
fn appears_to_be_tls(head: &[u8; 6]) -> bool {
    (0x15..=0x18).contains(&head[0]) && head[1] == 3
}

/// ByteSizeValue.toString of a byte count
fn byte_size(bytes: i64) -> String {
    es_index::byte_size::ByteSizeValue::of_bytes(bytes).to_java_string()
}

/// A message's thread context: its request headers and response headers,
/// in the order the sender wrote them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThreadHeaders {
    pub request: Vec<(String, String)>,
    pub response: Vec<(String, Vec<String>)>,
}

impl ThreadHeaders {
    /// ThreadContext.readHeadersFromStream
    pub fn read(input: &mut StreamIn<'_>) -> es_codec::stream::Result<ThreadHeaders> {
        let mut headers = ThreadHeaders::default();
        let n = read_size(input)?;
        for _ in 0..n {
            let k = input.read_string()?;
            let v = input.read_string()?;
            headers.request.push((k, v));
        }
        let n = read_size(input)?;
        for _ in 0..n {
            let k = input.read_string()?;
            let m = read_size(input)?;
            let mut values = Vec::with_capacity(m.min(16));
            for _ in 0..m {
                values.push(input.read_string()?);
            }
            headers.response.push((k, values));
        }
        Ok(headers)
    }

    /// ThreadContextStruct.writeTo (no default headers)
    pub fn write(&self, out: &mut StreamOut) {
        out.write_vint(self.request.len() as i32);
        for (k, v) in &self.request {
            out.write_string(k);
            out.write_string(v);
        }
        out.write_vint(self.response.len() as i32);
        for (k, values) in &self.response {
            out.write_string(k);
            out.write_string_collection(values);
        }
    }
}

/// StreamInput.readArraySize: a vint that must not be negative.
fn read_size(input: &mut StreamIn<'_>) -> es_codec::stream::Result<usize> {
    let n = input.read_vint()?;
    if n < 0 {
        return Err(es_codec::stream::StreamError(format!("Negative array size [{n}]")));
    }
    if n as usize > input.remaining() {
        return Err(es_codec::stream::StreamError(format!(
            "Array size [{n}] exceeds remaining bytes [{}]",
            input.remaining()
        )));
    }
    Ok(n as usize)
}

/// Header: the fixed header and the variable header of a message.
#[derive(Debug, Clone)]
pub struct Header {
    /// the counted bytes (the message length)
    pub network_message_size: usize,
    pub request_id: i64,
    pub status: u8,
    pub version: TransportVersion,
    pub headers: ThreadHeaders,
    /// the action of a request
    pub action: Option<String>,
}

impl Header {
    pub fn is_request(&self) -> bool {
        self.status & STATUS_REQRES == 0
    }
    pub fn is_response(&self) -> bool {
        !self.is_request()
    }
    pub fn is_error(&self) -> bool {
        self.status & STATUS_ERROR != 0
    }
    pub fn is_compressed(&self) -> bool {
        self.status & STATUS_COMPRESS != 0
    }
    pub fn is_handshake(&self) -> bool {
        self.status & STATUS_HANDSHAKE != 0
    }
}

/// The side of a connection a message arrives on (InboundDecoder.ChannelType).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelType {
    Server,
    Client,
}

/// InboundDecoder.readHeader over the counted bytes of a message (what
/// follows its first six bytes): the header and the body's offset. The
/// errors close the channel.
pub fn read_header(message: &[u8], channel: ChannelType) -> Result<(Header, usize), FrameError> {
    let corrupt = |e: es_codec::stream::StreamError| FrameError::StreamCorrupted(e.0);
    if message.len() < HEADER_SIZE - BYTES_REQUIRED_FOR_MESSAGE_SIZE {
        return Err(FrameError::StreamCorrupted(format!("invalid data length: {}", message.len())));
    }
    let mut input = StreamIn::new(message);
    let request_id = input.read_long().map_err(corrupt)?;
    let status = input.read_byte().map_err(corrupt)?;
    let version = TransportVersion::from_id(input.read_int().map_err(corrupt)?);
    let is_response = status & STATUS_REQRES != 0;
    if channel == ChannelType::Server && is_response {
        return Err(FrameError::IllegalArgument(
            "server channels do not accept inbound responses, only requests, closing channel".into(),
        ));
    } else if channel == ChannelType::Client && !is_response {
        return Err(FrameError::IllegalArgument(
            "client channels do not accept inbound requests, only responses, closing channel".into(),
        ));
    }
    if status & STATUS_HANDSHAKE != 0 {
        check_handshake_version_compatibility(version)?;
    } else {
        check_version_compatibility(version)?;
    }
    let variable_header_size = input.read_int().map_err(corrupt)?;
    if variable_header_size < 0 || variable_header_size as usize > input.remaining() {
        return Err(FrameError::StreamCorrupted(format!("invalid variable header size: {variable_header_size}")));
    }
    let start = input.position();
    let end = start + variable_header_size as usize;
    let mut variable = StreamIn::new(&message[start..end]);
    let headers = ThreadHeaders::read(&mut variable).map_err(corrupt)?;
    let action = if is_response {
        None
    } else {
        if version == crate::handshake::v8_handshake_version() {
            // the features of a v8 handshake, discarded
            let n = read_size(&mut variable).map_err(corrupt)?;
            for _ in 0..n {
                variable.read_string().map_err(corrupt)?;
            }
        }
        Some(variable.read_string().map_err(corrupt)?)
    };
    let header = Header { network_message_size: message.len(), request_id, status, version, headers, action };
    Ok((header, end))
}

/// InboundDecoder.checkHandshakeVersionCompatibility
fn check_handshake_version_compatibility(version: TransportVersion) -> Result<(), FrameError> {
    if crate::handshake::allowed_handshake_versions().contains(&version) {
        return Ok(());
    }
    let allowed: Vec<String> = crate::handshake::allowed_handshake_versions().iter().map(|v| v.to_string()).collect();
    Err(FrameError::IllegalState(format!(
        "Received message from unsupported version: [{version}] allowed versions are: [{}]",
        allowed.join(", ")
    )))
}

/// InboundDecoder.checkVersionCompatibility
fn check_version_compatibility(version: TransportVersion) -> Result<(), FrameError> {
    if TransportVersion::is_compatible(version) {
        return Ok(());
    }
    Err(FrameError::IllegalState(format!(
        "Received message from unsupported version: [{}] minimal compatible version is: [{}]",
        version.to_release_version(),
        TransportVersion::minimum_compatible().to_release_version()
    )))
}

/// The direction of an outbound message (OutboundHandler.MessageDirection).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Request,
    Response,
    ResponseError,
}

/// OutboundHandler.serialize, uncompressed: the header, the thread
/// context, a request's action, then the body.
pub fn serialize(
    direction: Direction,
    action: &str,
    request_id: i64,
    handshake: bool,
    version: TransportVersion,
    headers: &ThreadHeaders,
    body: &[u8],
) -> Vec<u8> {
    let mut variable = StreamOut::new();
    headers.write(&mut variable);
    if direction == Direction::Request {
        if version == crate::handshake::v8_handshake_version() {
            variable.write_vint(0);
        }
        variable.write_string(action);
    }
    let variable = variable.into_bytes();
    let mut status = 0u8;
    if direction != Direction::Request {
        status |= STATUS_REQRES;
    }
    if handshake {
        status |= STATUS_HANDSHAKE;
    }
    if direction == Direction::ResponseError {
        status |= STATUS_ERROR;
    }
    let mut out = Vec::with_capacity(HEADER_SIZE + variable.len() + body.len());
    out.extend_from_slice(b"ES");
    let size = HEADER_SIZE - BYTES_REQUIRED_FOR_MESSAGE_SIZE + variable.len() + body.len();
    out.extend_from_slice(&(size as i32).to_be_bytes());
    out.extend_from_slice(&request_id.to_be_bytes());
    out.push(status);
    out.extend_from_slice(&version.id().to_be_bytes());
    out.extend_from_slice(&(variable.len() as i32).to_be_bytes());
    out.extend_from_slice(&variable);
    out.extend_from_slice(body);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(b: &[u8]) -> [u8; 6] {
        let mut h = [0u8; 6];
        h.copy_from_slice(&b[..6]);
        h
    }

    #[test]
    fn foreign_protocols_are_named() {
        assert_eq!(read_message_length(&head(b"GET / HTTP/1.1")), Err(FrameError::HttpRequest("This is not an HTTP port".into())));
        assert!(matches!(read_message_length(&head(b"HTTP/1.1 200")), Err(FrameError::StreamCorrupted(m)) if m.starts_with("received HTTP response")));
        assert_eq!(
            read_message_length(&head(&[0x16, 3, 1, 0, 0xa5, 1])),
            Err(FrameError::StreamCorrupted("SSL/TLS request received but SSL/TLS is not enabled on this node, got (16,3,1,0)".into()))
        );
        assert_eq!(
            read_message_length(&head(b"abcdef")),
            Err(FrameError::StreamCorrupted("invalid internal transport message format, got (61,62,63,64)".into()))
        );
    }

    #[test]
    fn lengths_and_pings() {
        assert_eq!(read_message_length(&PING_MESSAGE), Ok(MessageLength::Ping));
        assert_eq!(read_message_length(&head(&[b'E', b'S', 0, 0, 0, 0x1d])), Ok(MessageLength::Message(0x1d)));
        assert_eq!(read_message_length(&head(&[b'E', b'S', 0xff, 0xff, 0xff, 0xfe])), Err(FrameError::StreamCorrupted("invalid data length: -2".into())));
        assert_eq!(
            read_message_length(&head(&[b'E', b'S', 0x7f, 0xff, 0xff, 0xff])),
            Err(FrameError::IllegalArgument(
                "illegal transport message of size [1.9gb] which exceeds 30% of this node's heap size [307.1mb], closing connection".into()
            ))
        );
    }

    #[test]
    fn a_handshake_response_round_trips() {
        // ES 9.6.0's answer to a handshake, as captured from a live node
        let captured: Vec<u8> = [
            "45530000001d0000000000000007090086470000000002000096c6ca0405392e362e30",
        ]
        .concat()
        .as_bytes()
        .chunks(2)
        .map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap())
        .collect();
        let mut body = StreamOut::new();
        body.write_vint(9_610_006);
        body.write_string("9.6.0");
        let ours = serialize(
            Direction::Response,
            "internal:tcp/handshake",
            7,
            true,
            crate::handshake::v9_handshake_version(),
            &ThreadHeaders::default(),
            &body.into_bytes(),
        );
        assert_eq!(ours, captured);
        let (h, at) = read_header(&captured[6..], ChannelType::Client).unwrap();
        assert!(h.is_response() && h.is_handshake() && !h.is_error());
        assert_eq!((h.request_id, h.version.id(), at), (7, 8_800_000, 19));
    }
}
