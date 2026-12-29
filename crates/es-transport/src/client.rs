// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/transport/:
//   TcpTransport.java (openConnection, initiateConnection,
//     ChannelsConnectedListener: the profile's channels, the TCP handshake
//     over the first, outboundConnectionCount, NodeChannels: a channel that
//     closes closes the connection)
//   TransportHandshaker.java (sendHandshake with V9_HANDSHAKE_VERSION,
//     HandshakeResponseHandler: ensureCompatibleVersion)
//   OutboundHandler.java (sendRequest), InboundHandler.java (handleResponse,
//     handleException), InboundDecoder.java (a client channel refuses requests)
//   TransportService.java (handshake: HANDSHAKE_ACTION_NAME, the cluster name
//     predicate and Version.isCompatible checks, HandshakeResponse(StreamInput))
//   ConnectTransportException.java, ActionTransportException.java (their
//     messages), ReceiveTimeoutTransportException.java,
//     NodeDisconnectedException.java
//
// An outbound connection to a node: its channels, the transport version
// the TCP handshake negotiated, and requests sent over the channels in
// turn, each answered by the response with its request id. JVM artifact:
// the event loop and the pooled buffers; each channel here has a thread
// that reads its responses and hands each one to the request waiting for
// it.

use std::collections::HashMap;
use std::io::BufReader;
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use es_codec::stream::{StreamIn, StreamOut};

use crate::discovery::DiscoveryNode;
use crate::exception::ReadException;
use crate::framing::{self, ChannelType, Direction, MessageLength, ThreadHeaders};
use crate::handshake;
use crate::server::{read_fully, send};
use crate::stats::COUNTERS;
use crate::version::TransportVersion;

/// TransportService's request id generator (ResponseHandlers.newRequestId).
static REQUEST_ID: AtomicI64 = AtomicI64::new(0);

fn new_request_id() -> i64 {
    REQUEST_ID.fetch_add(1, Ordering::Relaxed) + 1
}

/// Why a request got no response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestError {
    /// the error response of the peer
    Remote(ReadException),
    /// the connection closed or failed before the response
    /// (NodeDisconnectedException, ConnectTransportException), or the
    /// response could not be read
    Transport(String),
    /// ReceiveTimeoutTransportException
    Timeout(String),
}

impl RequestError {
    pub fn describe(&self) -> String {
        match self {
            RequestError::Remote(e) => e.describe(),
            RequestError::Transport(m) | RequestError::Timeout(m) => m.clone(),
        }
    }
}

type Reply = Result<Vec<u8>, RequestError>;

struct OutChannel {
    writer: Mutex<TcpStream>,
}

/// What the channels of a connection share.
struct Shared {
    node: DiscoveryNode,
    pending: Mutex<HashMap<i64, mpsc::Sender<Reply>>>,
    closed: AtomicBool,
    on_close: Mutex<Vec<Box<dyn FnOnce() + Send>>>,
    streams: Mutex<Vec<TcpStream>>,
}

impl Shared {
    /// NodeChannels.close / closeAndFail: every channel closes, the waiting
    /// requests fail, the close listeners run once.
    fn close(&self, reason: &str) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        for s in self.streams.lock().unwrap().iter() {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
        let waiting: Vec<_> = self.pending.lock().unwrap().drain().collect();
        for (_, tx) in waiting {
            let _ = tx.send(Err(RequestError::Transport(format!(
                "[{}][{}] {reason}",
                self.node.name,
                self.node.address.describe()
            ))));
        }
        let listeners: Vec<_> = self.on_close.lock().unwrap().drain(..).collect();
        for l in listeners {
            l();
        }
    }
}

/// An open connection to a node (Transport.Connection).
pub struct Connection {
    shared: Arc<Shared>,
    channels: Vec<OutChannel>,
    next: AtomicUsize,
    version: TransportVersion,
}

/// ConnectTransportException's message: "[name][address] reason"
fn connect_error(node: &DiscoveryNode, reason: impl std::fmt::Display) -> String {
    format!("[{}][{}] {reason}", node.name, node.address.describe())
}

impl Connection {
    /// TcpTransport.openConnection: `channels` sockets to the node's
    /// address, each within the connect timeout, then the TCP handshake
    /// over the first, whose negotiated version every channel speaks.
    pub fn open(node: &DiscoveryNode, channels: usize, connect_timeout: Duration) -> Result<Connection, String> {
        let address: SocketAddr = node.address.socket_addr();
        let mut streams = Vec::new();
        for _ in 0..channels.max(1) {
            let stream = TcpStream::connect_timeout(&address, connect_timeout).map_err(|e| {
                if e.kind() == std::io::ErrorKind::TimedOut {
                    connect_error(node, format_args!("connect_timeout[{}]", time_string(connect_timeout)))
                } else if e.kind() == std::io::ErrorKind::ConnectionRefused {
                    // Netty's AnnotatedConnectException (the address added
                    // to the JDK's ConnectException), as its cause
                    connect_error(node, format_args!("connect_exception; nested: Connection refused: /{address}; nested: Connection refused"))
                } else {
                    connect_error(node, format_args!("connect_exception; nested: {e}"))
                }
            })?;
            let _ = stream.set_nodelay(true);
            streams.push(stream);
        }
        let shared = Arc::new(Shared {
            node: node.clone(),
            pending: Mutex::new(HashMap::new()),
            closed: AtomicBool::new(false),
            on_close: Mutex::new(Vec::new()),
            streams: Mutex::new(Vec::new()),
        });
        let mut out_channels = Vec::new();
        for stream in &streams {
            let reader = stream.try_clone().map_err(|e| connect_error(node, e))?;
            shared.streams.lock().unwrap().push(stream.try_clone().map_err(|e| connect_error(node, e))?);
            out_channels.push(OutChannel { writer: Mutex::new(stream.try_clone().map_err(|e| connect_error(node, e))?) });
            let s = shared.clone();
            std::thread::spawn(move || read_loop(reader, &s));
        }
        let mut connection = Connection {
            shared,
            channels: out_channels,
            next: AtomicUsize::new(0),
            version: handshake::v9_handshake_version(),
        };
        match connection.tcp_handshake(connect_timeout) {
            Ok(version) => {
                connection.version = version;
                COUNTERS.outbound_connections.fetch_add(1, Ordering::Relaxed);
                Ok(connection)
            }
            Err(e) => {
                connection.shared.close("handshake failed");
                Err(e)
            }
        }
    }

    /// TransportHandshaker.sendHandshake over the first channel, then
    /// ensureCompatibleVersion over the response.
    fn tcp_handshake(&self, timeout: Duration) -> Result<TransportVersion, String> {
        let node = &self.shared.node;
        let stream_version = handshake::v9_handshake_version();
        let mut body = StreamOut::new();
        handshake::write_request(&mut body, stream_version, TransportVersion::current(), crate::RELEASE_VERSION);
        let reply = self.send_on(0, handshake::HANDSHAKE_ACTION_NAME, true, stream_version, &body.into_bytes(), timeout);
        let bytes = match reply {
            Ok(b) => b,
            Err(RequestError::Timeout(_)) => {
                return Err(connect_error(node, format_args!("handshake_timeout[{}]", time_string(timeout))));
            }
            Err(RequestError::Remote(e)) => {
                return Err(connect_error(node, format_args!("general node connection failure; nested: handshake failed; nested: {}", e.describe())));
            }
            Err(RequestError::Transport(m)) => {
                return Err(connect_error(node, format_args!("general node connection failure; nested: {m}")));
            }
        };
        let mut input = StreamIn::new(&bytes);
        let read = (|| -> es_codec::stream::Result<(TransportVersion, String)> {
            let version = TransportVersion::from_id(input.read_vint()?);
            Ok((version, input.read_string()?))
        })();
        let (remote, release) = read.map_err(|e| connect_error(node, format_args!("general node connection failure; nested: {}", e.0)))?;
        let channel = self.describe_channel(0);
        handshake::ensure_compatible_version(TransportVersion::current(), remote, &release, &channel).map_err(|e| {
            connect_error(node, format_args!("general node connection failure; nested: {}", e.message.unwrap_or_default()))
        })
    }

    fn describe_channel(&self, i: usize) -> String {
        let w = self.channels[i].writer.lock().unwrap();
        match (w.local_addr(), w.peer_addr()) {
            (Ok(l), Ok(r)) => format!(
                "Netty4TcpChannel{{localAddress={}, remoteAddress={}, profile=default}}",
                crate::server::socket_string(&l),
                crate::server::socket_string(&r)
            ),
            _ => "Netty4TcpChannel{closed}".to_string(),
        }
    }

    pub fn node(&self) -> &DiscoveryNode {
        &self.shared.node
    }

    /// The transport version the handshake negotiated.
    pub fn version(&self) -> TransportVersion {
        self.version
    }

    pub fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::SeqCst)
    }

    /// Transport.Connection.close
    pub fn close(&self) {
        self.shared.close("disconnected");
    }

    /// Runs `f` once when the connection closes (at once when it is closed).
    pub fn add_close_listener(&self, f: Box<dyn FnOnce() + Send>) {
        if self.is_closed() {
            f();
            return;
        }
        self.shared.on_close.lock().unwrap().push(f);
        if self.is_closed() {
            let listeners: Vec<_> = self.shared.on_close.lock().unwrap().drain(..).collect();
            for l in listeners {
                l();
            }
        }
    }

    /// TransportService.sendRequest over the next channel in turn: the
    /// response body, or why there is none.
    pub fn request(&self, action: &str, body: &[u8], timeout: Duration) -> Reply {
        let i = self.next.fetch_add(1, Ordering::Relaxed) % self.channels.len();
        self.send_on(i, action, false, self.version, body, timeout)
    }

    fn send_on(&self, i: usize, action: &str, handshake: bool, version: TransportVersion, body: &[u8], timeout: Duration) -> Reply {
        let node = &self.shared.node;
        if self.is_closed() {
            return Err(RequestError::Transport(format!("[{}][{}][{action}] disconnected", node.name, node.address.describe())));
        }
        let id = new_request_id();
        let (tx, rx) = mpsc::channel();
        self.shared.pending.lock().unwrap().insert(id, tx);
        let message = framing::serialize(Direction::Request, action, id, handshake, version, &ThreadHeaders::default(), body);
        let sent = send(&mut self.channels[i].writer.lock().unwrap(), &message);
        if let Err(e) = sent {
            self.shared.pending.lock().unwrap().remove(&id);
            self.shared.close("closed exceptionally");
            return Err(RequestError::Transport(format!(
                "[{}][{}][{action}] failure to send; nested: {e}",
                node.name,
                node.address.describe()
            )));
        }
        match rx.recv_timeout(timeout) {
            Ok(reply) => reply,
            Err(_) => {
                self.shared.pending.lock().unwrap().remove(&id);
                Err(RequestError::Timeout(format!(
                    "[{}][{}][{action}] request_id [{id}] timed out after [{}ms]",
                    node.name,
                    node.address.describe(),
                    timeout.as_millis()
                )))
            }
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.shared.close("disconnected");
    }
}

/// TimeValue.toString of a timeout: its largest whole unit.
fn time_string(d: Duration) -> String {
    let ms = d.as_millis() as i64;
    if ms % 1000 != 0 || ms == 0 {
        format!("{ms}ms")
    } else if ms % 60_000 != 0 {
        format!("{}s", ms / 1000)
    } else {
        format!("{}m", ms / 60_000)
    }
}

/// The responses of one channel, each to the request waiting for it,
/// until the channel closes (which closes the connection).
fn read_loop(stream: TcpStream, shared: &Shared) {
    let mut reader = BufReader::new(stream);
    let reason = loop {
        let mut head = [0u8; framing::BYTES_REQUIRED_FOR_MESSAGE_SIZE];
        match read_fully(&mut reader, &mut head) {
            Ok(Some(())) => {}
            Ok(None) => break "disconnected".to_string(),
            Err(e) => break format!("closed exceptionally; nested: {e}"),
        }
        COUNTERS.rx_size.fetch_add(head.len() as i64, Ordering::Relaxed);
        let size = match framing::read_message_length(&head) {
            Ok(MessageLength::Ping) => continue,
            Ok(MessageLength::Message(n)) => n,
            Err(e) => break format!("closed exceptionally; nested: {e:?}"),
        };
        let mut message = vec![0u8; size];
        match read_fully(&mut reader, &mut message) {
            Ok(Some(())) => {}
            Ok(None) => break "disconnected".to_string(),
            Err(e) => break format!("closed exceptionally; nested: {e}"),
        }
        COUNTERS.rx_size.fetch_add(size as i64, Ordering::Relaxed);
        let (header, body_at) = match framing::read_header(&message, ChannelType::Client) {
            Ok(h) => h,
            Err(e) => {
                eprintln!("[WARN ][o.e.t.TcpTransport] exception caught on transport layer, closing connection: {e:?}");
                break format!("closed exceptionally; nested: {e:?}");
            }
        };
        COUNTERS.rx_count.fetch_add(1, Ordering::Relaxed);
        let Some(tx) = shared.pending.lock().unwrap().remove(&header.request_id) else {
            // InboundHandler: a response no handler waits for (timed out)
            continue;
        };
        let decompressed = match header.is_compressed() {
            true => Some(crate::compression::decompress(&message[body_at..])),
            false => None,
        };
        let body = match &decompressed {
            Some(Ok(b)) => &b[..],
            _ => &message[body_at..],
        };
        let reply = if let Some(Err(e)) = &decompressed {
            Err(RequestError::Transport(format!("failed to decompress the response: {e}")))
        } else if header.is_error() {
            match crate::exception::read_exception(&mut StreamIn::new(body)) {
                Ok(Some(mut e)) => {
                    // the classes whose fields are not read keep it partial
                    e.full = crate::exception::read_full_exception(&mut StreamIn::new(body)).ok().flatten().map(Box::new);
                    Err(RequestError::Remote(e))
                }
                Ok(None) => Err(RequestError::Transport("an error response without an exception".into())),
                Err(e) => Err(RequestError::Transport(format!("Failed to deserialize exception response from stream; nested: {}", e.0))),
            }
        } else {
            Ok(body.to_vec())
        };
        let _ = tx.send(reply);
    };
    shared.close(&reason);
}

/// TransportService.HandshakeResponse
#[derive(Debug, Clone)]
pub struct HandshakeResponse {
    pub version: i32,
    pub build_hash: String,
    pub node: DiscoveryNode,
    pub cluster_name: String,
}

/// TransportService.handshake: the HandshakeRequest (a request with no
/// parent task) and the checks of its response. `expected_cluster` is
/// the cluster name the response must name (None: any).
pub fn transport_handshake(
    connection: &Connection,
    timeout: Duration,
    expected_cluster: Option<&str>,
    local_version: i32,
    local_build_hash: &str,
) -> Result<HandshakeResponse, String> {
    let node = connection.node().clone();
    let mut body = StreamOut::new();
    body.write_string("");
    let bytes = connection
        .request(crate::server::TRANSPORT_HANDSHAKE_ACTION_NAME, &body.into_bytes(), timeout)
        .map_err(|e| e.describe())?;
    let mut input = StreamIn::new(&bytes);
    let version = input.read_vint().map_err(|e| e.0)?;
    let build_hash = input.read_string().map_err(|e| e.0)?;
    let remote = DiscoveryNode::read(&mut input).map_err(|e| e.0)?;
    if version == local_version && build_hash != local_build_hash {
        eprintln!(
            "[WARN ][o.e.t.TransportService] remote node [{}] is build [{build_hash}] of version [{}] but this node is build [{local_build_hash}] of version [{}] which has an incompatible wire format",
            remote.describe(),
            crate::discovery::version_string(version),
            crate::RELEASE_VERSION
        );
    }
    let cluster_name = input.read_string().map_err(|e| e.0)?;
    if let Some(expected) = expected_cluster {
        if cluster_name != expected {
            return Err(format!(
                "handshake with [{}] failed: remote cluster name [{cluster_name}] does not match expected remote cluster name [{expected}]",
                node.describe()
            ));
        }
    }
    if !crate::discovery::is_compatible_version(version) {
        return Err(format!(
            "handshake with [{}] failed: remote node version [{}] is incompatible with local node version [{}]",
            node.describe(),
            crate::discovery::version_string(version),
            crate::RELEASE_VERSION
        ));
    }
    Ok(HandshakeResponse { version, build_hash, node: remote, cluster_name })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeouts_read_as_time_values() {
        assert_eq!(time_string(Duration::from_secs(30)), "30s");
        assert_eq!(time_string(Duration::from_millis(1500)), "1500ms");
        assert_eq!(time_string(Duration::from_secs(120)), "2m");
    }
}
