// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   transport/TcpTransport.java (handleException: how a channel's failures
//     close it, an HTTP request answered first)
//   transport/InboundHandler.java (messageReceived, handleRequest,
//     handleHandshakeRequest: the thread context a request restores, the
//     handshake, the error response)
//   transport/InboundAggregator.java (a request for an action without a
//     handler is short-circuited to ActionNotFoundTransportException)
//   transport/TransportKeepAlive.java (receiveKeepAlive: a server channel
//     answers each ping with a ping)
//   transport/TransportService.java (the handshake action and its
//     handler, HandshakeRequest, HandshakeResponse)
//   transport/TcpTransportChannel.java, and
//   modules/transport-netty4/src/main/java/org/elasticsearch/transport/netty4/Netty4TcpChannel.java
//     (their toString, which handshake refusals name)
//
// The server side of the transport layer: each accepted connection reads
// messages and answers them. The node registers TransportService's
// handshake and the cluster state a remote cluster connection sniffs nodes
// with, answered in order, and the actions its services handle (the search
// of a cross-cluster search), each run on a thread of its own as
// Elasticsearch runs them on their executors, the connection reading on
// meanwhile; any other request is answered with the error a node gives for
// an action it has no handler for.
//
// JVM artifact: Netty's event loops and the channel pipeline - replaced by
// a thread for each connection over blocking sockets.

use std::io::{BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use es_codec::stream::{StreamIn, StreamOut};

use crate::discovery::DiscoveryNode;
use crate::exception::WireException;
use crate::framing::{self, ChannelType, Direction, FrameError, Header, MessageLength};
use crate::handshake;
use crate::stats::{self, COUNTERS};

/// What the server needs to know about its node.
#[derive(Clone)]
pub struct ServerContext {
    pub node_name: String,
    /// the local node, as the TransportService handshake describes it
    pub local_node: DiscoveryNode,
    pub cluster_name: String,
    /// Version.CURRENT's id and Build.current().hash()
    pub version_id: i32,
    pub build_hash: String,
    /// the cluster state at the moment of a request: its nodes, and the
    /// parts of its indices the request asks for
    pub served_state: Arc<
        dyn Fn(&crate::cluster_state::RemoteClusterStateRequest) -> Result<crate::cluster_state::ServedState, WireException> + Send + Sync,
    >,
    /// the actions the node's services handle, by name
    pub handlers: Vec<(&'static str, RequestHandler)>,
}

/// A service's handler of an action's requests: given the request body
/// and the sender's version, the response body or the failure.
pub type RequestHandler = Arc<dyn Fn(&[u8], crate::version::TransportVersion) -> Result<Vec<u8>, WireException> + Send + Sync>;

/// TransportService.HANDSHAKE_ACTION_NAME
pub const TRANSPORT_HANDSHAKE_ACTION_NAME: &str = "internal:transport/handshake";

/// The actions with a request handler (RequestHandlers).
fn registered(action: &str) -> Option<&'static str> {
    [TRANSPORT_HANDSHAKE_ACTION_NAME, crate::cluster_state::ACTION_NAME].into_iter().find(|a| *a == action)
}

/// TransportService's handshake handler: a HandshakeRequest (only the
/// parent task id), answered with a HandshakeResponse - the node's
/// version, build hash, DiscoveryNode and cluster name.
fn handle_transport_handshake(body: &[u8], request_id: i64, ctx: &ServerContext) -> Result<Vec<u8>, WireException> {
    let mut input = StreamIn::new(body);
    let node = input.read_string().map_err(io_exception)?;
    if !node.is_empty() {
        input.read_long().map_err(io_exception)?;
    }
    verify_request_read_fully(&input, request_id, TRANSPORT_HANDSHAKE_ACTION_NAME)?;
    let mut out = StreamOut::new();
    out.write_vint(ctx.version_id);
    out.write_string(&ctx.build_hash);
    ctx.local_node.write_to(&mut out);
    out.write_string(&ctx.cluster_name);
    Ok(out.into_bytes())
}

/// TransportRemoteClusterStateAction
fn handle_cluster_state(body: &[u8], header: &Header, ctx: &ServerContext) -> Result<Vec<u8>, WireException> {
    let mut input = StreamIn::new(body);
    let request = crate::cluster_state::RemoteClusterStateRequest::read(&mut input, header.version).map_err(io_exception)?;
    verify_request_read_fully(&input, header.request_id, crate::cluster_state::ACTION_NAME)?;
    let state = (ctx.served_state)(&request)?;
    crate::cluster_state::respond(&request, &state, header.version)
}

/// A request that cannot be read: its stream's failure.
fn io_exception(e: es_codec::stream::StreamError) -> WireException {
    WireException { kind: crate::exception::Kind::Jdk(crate::exception::JdkKind::Io), message: Some(e.0), cause: None }
}

/// InboundHandler.verifyRequestReadFully
fn verify_request_read_fully(input: &StreamIn<'_>, request_id: i64, action: &str) -> Result<(), WireException> {
    if input.remaining() == 0 {
        return Ok(());
    }
    // read() consumed one byte before available() is asked
    Err(WireException::illegal_state(format!(
        "Message not fully read (request) for requestId [{request_id}], action [{action}], available [{}]; resetting",
        input.remaining() - 1
    )))
}

/// Serve on sockets already bound (the transport's bound addresses): one
/// accepting thread for each.
pub fn start(listeners: Vec<TcpListener>, ctx: ServerContext) -> std::io::Result<()> {
    let ctx = Arc::new(ctx);
    for listener in listeners {
        let ctx = ctx.clone();
        std::thread::Builder::new().name("transport_server_worker".into()).spawn(move || accept(listener, ctx))?;
    }
    Ok(())
}

fn accept(listener: TcpListener, ctx: Arc<ServerContext>) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new().name("transport_worker".into()).spawn(move || {
            let _ = handle_connection(stream, &ctx);
        });
        // no thread for it: the connection is dropped, closing it
        drop(spawned);
    }
}

/// InetSocketAddress.toString of a socket's address: `/`, the address
/// (IPv6 in brackets, in full form), `:` and the port.
pub(crate) fn socket_string(a: &SocketAddr) -> String {
    match a {
        SocketAddr::V4(v4) => format!("/{}:{}", v4.ip(), v4.port()),
        SocketAddr::V6(v6) => {
            let groups: Vec<String> = v6.ip().segments().iter().map(|g| format!("{g:x}")).collect();
            let scope = if v6.scope_id() != 0 { format!("%{}", v6.scope_id()) } else { String::new() };
            format!("/[{}{scope}]:{}", groups.join(":"), v6.port())
        }
    }
}

/// NetworkAddress.format of a socket's address (the RemoteTransportException
/// message): the shortest form, IPv6 in brackets.
pub(crate) fn network_address(a: &SocketAddr) -> String {
    match a {
        SocketAddr::V4(v4) => format!("{}:{}", v4.ip(), v4.port()),
        SocketAddr::V6(v6) => format!("[{}]:{}", v6.ip(), v6.port()),
    }
}

#[derive(Clone, Copy)]
struct Channel {
    local: SocketAddr,
    remote: SocketAddr,
}

impl Channel {
    /// Netty4TcpChannel.toString
    fn describe(&self) -> String {
        format!(
            "Netty4TcpChannel{{localAddress={}, remoteAddress={}, profile=default}}",
            socket_string(&self.local),
            socket_string(&self.remote)
        )
    }
}

/// An accepted channel in the statistics' open channels, until dropped.
struct Accepted;

impl Accepted {
    fn new() -> Accepted {
        COUNTERS.server_open.fetch_add(1, Ordering::Relaxed);
        Accepted
    }
}

impl Drop for Accepted {
    fn drop(&mut self) {
        COUNTERS.server_open.fetch_sub(1, Ordering::Relaxed);
    }
}

/// OutboundHandler.internalSend: the bytes written, counted with the time
/// they took once they are.
pub(crate) fn send(writer: &mut TcpStream, bytes: &[u8]) -> std::io::Result<()> {
    let start = Instant::now();
    writer.write_all(bytes)?;
    COUNTERS.tx_count.fetch_add(1, Ordering::Relaxed);
    COUNTERS.tx_size.fetch_add(bytes.len() as i64, Ordering::Relaxed);
    stats::outbound_handling_time().add_observation(start.elapsed().as_millis() as i64);
    Ok(())
}

/// The outbound side of a connection, shared by the threads that answer
/// its requests.
type Writer = Arc<Mutex<TcpStream>>;

fn lock(writer: &Writer) -> std::sync::MutexGuard<'_, TcpStream> {
    writer.lock().unwrap_or_else(|e| e.into_inner())
}

fn handle_connection(stream: TcpStream, ctx: &Arc<ServerContext>) -> std::io::Result<()> {
    let _accepted = Accepted::new();
    let channel = Channel { local: stream.local_addr()?, remote: stream.peer_addr()? };
    let _ = stream.set_nodelay(true);
    let writer: Writer = Arc::new(Mutex::new(stream.try_clone()?));
    let mut reader = BufReader::new(stream);
    loop {
        let mut head = [0u8; framing::BYTES_REQUIRED_FOR_MESSAGE_SIZE];
        if read_fully(&mut reader, &mut head)?.is_none() {
            return Ok(());
        }
        COUNTERS.rx_size.fetch_add(head.len() as i64, Ordering::Relaxed);
        let length = match framing::read_message_length(&head) {
            Ok(l) => l,
            Err(e) => return close_on(e, &channel, &mut lock(&writer)),
        };
        let size = match length {
            MessageLength::Ping => {
                // TransportKeepAlive.receiveKeepAlive: a server channel answers
                send(&mut lock(&writer), &framing::PING_MESSAGE)?;
                continue;
            }
            MessageLength::Message(n) => n,
        };
        let mut message = vec![0u8; size];
        if read_fully(&mut reader, &mut message)?.is_none() {
            return Ok(());
        }
        COUNTERS.rx_size.fetch_add(size as i64, Ordering::Relaxed);
        let (header, body_at) = match framing::read_header(&message, ChannelType::Server) {
            Ok(h) => h,
            Err(e) => return close_on(e, &channel, &mut lock(&writer)),
        };
        COUNTERS.rx_count.fetch_add(1, Ordering::Relaxed);
        let start = Instant::now();
        // InboundDecoder: a compressed request's content (after its
        // variable header) read back through its scheme's decompressor; a
        // compressed handshake is refused below
        let mut header = header;
        let decompressed;
        let body = if header.is_compressed() && header.is_request() && !header.is_handshake() {
            match crate::compression::decompress(&message[body_at..]) {
                Ok(b) => {
                    header.status &= !framing::STATUS_COMPRESS;
                    decompressed = b;
                    &decompressed[..]
                }
                Err(m) => return close_on(FrameError::IllegalState(m), &channel, &mut lock(&writer)),
            }
        } else {
            &message[body_at..]
        };
        let response = match fork(&header, body, channel, ctx, &writer) {
            true => Some(None),
            false => handle_request(&header, body, &channel, ctx).map(Some),
        };
        let sent = match &response {
            Some(Some(r)) => send(&mut lock(&writer), r),
            _ => Ok(()),
        };
        stats::network_handling_time().add_observation(start.elapsed().as_millis() as i64);
        sent?;
        if response.is_none() {
            let _ = lock(&writer).shutdown(std::net::Shutdown::Both);
            return Ok(());
        }
    }
}

/// Reads exactly `buf.len()` bytes; None at the end of the stream before
/// the first of them, an error when it ends among them.
pub(crate) fn read_fully(reader: &mut impl Read, buf: &mut [u8]) -> std::io::Result<Option<()>> {
    let mut at = 0;
    while at < buf.len() {
        match reader.read(&mut buf[at..]) {
            Ok(0) if at == 0 => return Ok(None),
            Ok(0) => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => at += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(Some(()))
}

/// TcpTransport.handleException for the failures of reading a message:
/// an HTTP client is told so, the rest are logged; the channel closes.
fn close_on(e: FrameError, channel: &Channel, writer: &mut TcpStream) -> std::io::Result<()> {
    match &e {
        FrameError::HttpRequest(m) => {
            send(writer, m.as_bytes())?;
        }
        FrameError::StreamCorrupted(m) => {
            eprintln!("[WARN ][o.e.t.TcpTransport] {m}, [{}], closing connection", channel.describe());
        }
        FrameError::IllegalArgument(m) | FrameError::IllegalState(m) => {
            eprintln!(
                "[WARN ][o.e.t.TcpTransport] exception caught on transport layer [{}], closing connection: {m}",
                channel.describe()
            );
        }
    }
    let _ = writer.shutdown(std::net::Shutdown::Both);
    Ok(())
}

/// A request for an action of the node's services: handed to a thread of
/// its own, which sends the response when it has it (false for any other
/// message, and for a request that cannot get a thread, answered in turn).
fn fork(header: &Header, body: &[u8], channel: Channel, ctx: &Arc<ServerContext>, writer: &Writer) -> bool {
    if !header.is_request() || header.is_handshake() || header.is_compressed() {
        return false;
    }
    let Some(action) = header.action.as_deref() else { return false };
    let Some((name, handler)) = ctx.handlers.iter().find(|(a, _)| *a == action) else { return false };
    let (name, handler) = (*name, handler.clone());
    let (header_copy, body, ctx_copy, writer) = (header.clone(), body.to_vec(), ctx.clone(), writer.clone());
    stats::add_request_stats(name, (header.network_message_size + framing::BYTES_REQUIRED_FOR_MESSAGE_SIZE) as i32);
    let spawned = std::thread::Builder::new().name(format!("transport_action[{name}]")).spawn(move || {
        let result = handler(&body, header_copy.version);
        let response = respond(result, &header_copy, name, &channel, &ctx_copy);
        stats::add_response_stats(name, response.len() as i32);
        let _ = send(&mut lock(&writer), &response);
    });
    spawned.is_ok()
}

/// InboundHandler.handleRequest: the response message to a request; None
/// when the channel closes instead (a handshake that fails,
/// handleHandshakeRequest).
fn handle_request(header: &Header, body: &[u8], channel: &Channel, ctx: &ServerContext) -> Option<Vec<u8>> {
    let action = header.action.as_deref().unwrap_or_default();
    let result = if header.is_handshake() {
        let outcome = if header.is_compressed() {
            // the node reads no compressed message (DIVERGENCES D-0135)
            Err(WireException::illegal_state("compressed transport messages are not supported yet"))
        } else {
            let described = format!(
                "TcpTransportChannel{{req={}}}{{{}}}{{{}}}",
                header.request_id,
                handshake::HANDSHAKE_ACTION_NAME,
                channel.describe()
            );
            handshake::handle_handshake(body, header.request_id, header.version, &described)
        };
        match outcome {
            Ok(r) => Ok(r),
            Err(e) => {
                eprintln!(
                    "[WARN ][o.e.t.InboundHandler] error processing handshake version [{}] received on [{}], closing channel: {}",
                    header.version,
                    channel.describe(),
                    e.message.as_deref().unwrap_or_default()
                );
                return None;
            }
        }
    } else {
        match registered(action) {
            Some(name) => {
                if header.is_compressed() {
                    // the node reads no compressed message (DIVERGENCES D-0135)
                    eprintln!(
                        "[WARN ][o.e.t.InboundHandler] compressed request for action [{action}] received on [{}], closing channel: compressed transport messages are not supported yet",
                        channel.describe()
                    );
                    return None;
                }
                stats::add_request_stats(name, (header.network_message_size + framing::BYTES_REQUIRED_FOR_MESSAGE_SIZE) as i32);
                let result = match name {
                    TRANSPORT_HANDSHAKE_ACTION_NAME => handle_transport_handshake(body, header.request_id, ctx),
                    _ => handle_cluster_state(body, header, ctx),
                };
                let response = respond(result, header, action, channel, ctx);
                stats::add_response_stats(name, response.len() as i32);
                return Some(response);
            }
            None => Err(WireException::action_not_found(action)),
        }
    };
    Some(respond(result, header, action, channel, ctx))
}

/// TcpTransportChannel.sendResponse: the response message, or the error
/// response (OutboundHandler.sendErrorResponse).
fn respond(result: Result<Vec<u8>, WireException>, header: &Header, action: &str, channel: &Channel, ctx: &ServerContext) -> Vec<u8> {
    match result {
        Ok(response) => framing::serialize(
            Direction::Response,
            action,
            header.request_id,
            header.is_handshake(),
            header.version,
            &header.headers,
            &response,
        ),
        Err(e) => {
            // OutboundHandler.sendErrorResponse
            let wrapped = WireException::remote_transport(&ctx.node_name, &network_address(&channel.local), action, e);
            let mut out = StreamOut::new();
            wrapped.write(&mut out);
            framing::serialize(
                Direction::ResponseError,
                action,
                header.request_id,
                false,
                header.version,
                &header.headers,
                &out.into_bytes(),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> ServerContext {
        ServerContext {
            node_name: "n1".into(),
            local_node: DiscoveryNode {
                name: "n1".into(),
                id: "id".into(),
                ephemeral_id: "eph".into(),
                host_name: "127.0.0.1".into(),
                host_address: "127.0.0.1".into(),
                address: crate::discovery::TransportAddress { address: vec![127, 0, 0, 1], host_string: "127.0.0.1".into(), port: 9300 },
                attributes: vec![("k".into(), "v".into())],
                roles: vec!["data".into(), "master".into()],
                version: 9_06_00_99,
                min_index_version: 8_00_00_99,
                min_read_only_index_version: 7_00_00_99,
                max_index_version: 9_000_000,
                external_id: "n1".into(),
            },
            cluster_name: "c".into(),
            version_id: 9_06_00_99,
            build_hash: "h".into(),
            served_state: Arc::new(|_| Err(WireException::illegal_state("no state"))),
            handlers: Vec::new(),
        }
    }

    #[test]
    fn the_transport_handshake_describes_the_node() {
        let body = handle_transport_handshake(&[0], 3, &context()).unwrap();
        let mut input = StreamIn::new(&body);
        assert_eq!(input.read_vint().unwrap(), 9_06_00_99);
        assert_eq!(input.read_string().unwrap(), "h");
        for want in ["n1", "id", "eph", "127.0.0.1", "127.0.0.1"] {
            assert_eq!(input.read_string().unwrap(), want);
        }
        assert_eq!(input.read_byte().unwrap(), 4);
        assert_eq!(input.read_bytes(4).unwrap(), &[127, 0, 0, 1]);
        assert_eq!(input.read_string().unwrap(), "127.0.0.1");
        assert_eq!(input.read_int().unwrap(), 9300);
        assert_eq!(input.read_vint().unwrap(), 1);
        assert_eq!((input.read_string().unwrap(), input.read_string().unwrap()), ("k".into(), "v".into()));
        assert_eq!(input.read_vint().unwrap(), 2);
        assert_eq!((input.read_string().unwrap(), input.read_string().unwrap(), input.read_bool().unwrap()), ("data".into(), "d".into(), true));
        assert_eq!((input.read_string().unwrap(), input.read_string().unwrap(), input.read_bool().unwrap()), ("master".into(), "m".into(), false));
        for want in [9_06_00_99, 8_00_00_99, 7_00_00_99, 9_000_000] {
            assert_eq!(input.read_vint().unwrap(), want);
        }
        assert_eq!(input.read_string().unwrap(), "n1");
        assert_eq!(input.read_string().unwrap(), "c");
        assert_eq!(input.remaining(), 0);
    }

    #[test]
    fn trailing_request_bytes_are_refused() {
        let e = handle_transport_handshake(&[0, 1, 2, 3], 3, &context()).unwrap_err();
        assert_eq!(
            e.message.as_deref(),
            Some("Message not fully read (request) for requestId [3], action [internal:transport/handshake], available [2]; resetting")
        );
    }

    #[test]
    fn socket_addresses_as_the_jdk_prints_them() {
        let v4: SocketAddr = "127.0.0.1:9300".parse().unwrap();
        let v6: SocketAddr = "[::1]:9301".parse().unwrap();
        assert_eq!(socket_string(&v4), "/127.0.0.1:9300");
        assert_eq!(socket_string(&v6), "/[0:0:0:0:0:0:0:1]:9301");
        assert_eq!(network_address(&v6), "[::1]:9301");
    }
}
