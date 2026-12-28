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
//   transport/TcpTransportChannel.java, and
//   modules/transport-netty4/src/main/java/org/elasticsearch/transport/netty4/Netty4TcpChannel.java
//     (their toString, which handshake refusals name)
//
// The server side of the transport layer: each accepted connection reads
// messages and answers them in order. The node registers no transport
// action yet, so a request other than the handshake is answered with the
// error a node gives for an action it has no handler for.
//
// JVM artifact: Netty's event loops and the channel pipeline - replaced by
// a thread for each connection over blocking sockets.

use std::io::{BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;

use es_codec::stream::StreamOut;

use crate::exception::WireException;
use crate::framing::{self, ChannelType, Direction, FrameError, Header, MessageLength};
use crate::handshake;

/// What the server needs to know about its node.
#[derive(Debug, Clone)]
pub struct ServerContext {
    pub node_name: String,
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
fn socket_string(a: &SocketAddr) -> String {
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
fn network_address(a: &SocketAddr) -> String {
    match a {
        SocketAddr::V4(v4) => format!("{}:{}", v4.ip(), v4.port()),
        SocketAddr::V6(v6) => format!("[{}]:{}", v6.ip(), v6.port()),
    }
}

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

fn handle_connection(stream: TcpStream, ctx: &ServerContext) -> std::io::Result<()> {
    let channel = Channel { local: stream.local_addr()?, remote: stream.peer_addr()? };
    let _ = stream.set_nodelay(true);
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    loop {
        let mut head = [0u8; framing::BYTES_REQUIRED_FOR_MESSAGE_SIZE];
        if read_fully(&mut reader, &mut head)?.is_none() {
            return Ok(());
        }
        let length = match framing::read_message_length(&head) {
            Ok(l) => l,
            Err(e) => return close_on(e, &channel, &mut writer),
        };
        let size = match length {
            MessageLength::Ping => {
                writer.write_all(&framing::PING_MESSAGE)?;
                continue;
            }
            MessageLength::Message(n) => n,
        };
        let mut message = vec![0u8; size];
        if read_fully(&mut reader, &mut message)?.is_none() {
            return Ok(());
        }
        let (header, body_at) = match framing::read_header(&message, ChannelType::Server) {
            Ok(h) => h,
            Err(e) => return close_on(e, &channel, &mut writer),
        };
        match handle_request(&header, &message[body_at..], &channel, ctx) {
            Some(response) => writer.write_all(&response)?,
            None => {
                let _ = writer.shutdown(std::net::Shutdown::Both);
                return Ok(());
            }
        }
    }
}

/// Reads exactly `buf.len()` bytes; None at the end of the stream before
/// the first of them, an error when it ends among them.
fn read_fully(reader: &mut impl Read, buf: &mut [u8]) -> std::io::Result<Option<()>> {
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
            writer.write_all(m.as_bytes())?;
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
        Err(WireException::action_not_found(action))
    };
    Some(match result {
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_addresses_as_the_jdk_prints_them() {
        let v4: SocketAddr = "127.0.0.1:9300".parse().unwrap();
        let v6: SocketAddr = "[::1]:9301".parse().unwrap();
        assert_eq!(socket_string(&v4), "/127.0.0.1:9300");
        assert_eq!(socket_string(&v6), "/[0:0:0:0:0:0:0:1]:9301");
        assert_eq!(network_address(&v6), "[::1]:9301");
    }
}
