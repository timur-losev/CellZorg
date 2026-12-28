// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   transport/TransportHandshaker.java (the handshake versions, the action,
//     handleHandshake, ensureCompatibleVersion, HandshakeRequest,
//     HandshakeResponse)
//   transport/TransportRequest.java, tasks/TaskId.java (the parent task id
//     every request starts with)
//
// The first exchange on a new connection. The initiator sends its
// transport version (and, from the v9 handshake on, its release version)
// in a message whose header carries a fixed handshake version every
// release can read; the other end answers with the version both should
// use: its own when the initiator's is newer, else the initiator's when it
// knows it, else the newest it knows below it. An initiator older than the
// minimum compatible version is refused.

use es_codec::stream::{StreamIn, StreamOut};

use crate::exception::WireException;
use crate::version::TransportVersion;

/// TransportHandshaker.HANDSHAKE_ACTION_NAME
pub const HANDSHAKE_ACTION_NAME: &str = "internal:tcp/handshake";

/// V8_HANDSHAKE_VERSION: 7.17.0's transport version
pub fn v8_handshake_version() -> TransportVersion {
    TransportVersion::from_id(7_17_00_99)
}

/// V9_HANDSHAKE_VERSION
pub fn v9_handshake_version() -> TransportVersion {
    TransportVersion::from_id(8_800_00_0)
}

/// ALLOWED_HANDSHAKE_VERSIONS
pub fn allowed_handshake_versions() -> [TransportVersion; 2] {
    [v8_handshake_version(), v9_handshake_version()]
}

/// A HandshakeRequest as it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandshakeRequest {
    pub transport_version: TransportVersion,
    pub release_version: String,
}

/// TransportRequest(StreamInput): the parent task id, the node id (empty
/// for none) then the task's long id.
fn read_parent_task_id(input: &mut StreamIn<'_>) -> es_codec::stream::Result<()> {
    let node = input.read_string()?;
    if !node.is_empty() {
        input.read_long()?;
    }
    Ok(())
}

/// The handshake's own writeTo for a request (with no parent task).
pub fn write_request(out: &mut StreamOut, stream_version: TransportVersion, local: TransportVersion, release: &str) {
    out.write_string("");
    let mut message = StreamOut::new();
    message.write_vint(local.id());
    if stream_version.supports(v9_handshake_version()) {
        message.write_string(release);
    }
    let bytes = message.into_bytes();
    out.write_vint(bytes.len() as i32);
    out.write_bytes(&bytes);
}

impl HandshakeRequest {
    /// HandshakeRequest(StreamInput) on a stream of the header's version.
    pub fn read(input: &mut StreamIn<'_>, stream_version: TransportVersion) -> es_codec::stream::Result<HandshakeRequest> {
        read_parent_task_id(input)?;
        let len = input.read_vint()?;
        if len < 0 {
            return Err(es_codec::stream::StreamError(format!("Negative array size [{len}]")));
        }
        let bytes = input.read_bytes(len as usize)?;
        let mut message = StreamIn::new(bytes);
        let transport_version = TransportVersion::from_id(message.read_vint()?);
        let release_version = if stream_version.supports(v9_handshake_version()) {
            message.read_string()?
        } else {
            transport_version.to_release_version()
        };
        Ok(HandshakeRequest { transport_version, release_version })
    }
}

/// TransportHandshaker.handleHandshake: the response body, or the error
/// the channel answers with. `channel` is the TcpTransportChannel's
/// toString, which the refusal names.
pub fn handle_handshake(
    body: &[u8],
    request_id: i64,
    stream_version: TransportVersion,
    channel: &str,
) -> Result<Vec<u8>, WireException> {
    let mut input = StreamIn::new(body);
    let request = HandshakeRequest::read(&mut input, stream_version)
        .map_err(|e| WireException { kind: crate::exception::Kind::Jdk(crate::exception::JdkKind::Io), message: Some(e.0), cause: None })?;
    if input.remaining() > 0 {
        // stream.read() consumed one byte before available() is asked
        return Err(WireException::illegal_state(format!(
            "Handshake request not fully read for requestId [{request_id}], action [{HANDSHAKE_ACTION_NAME}], available [{}]; resetting",
            input.remaining() - 1
        )));
    }
    let version = ensure_compatible_version(TransportVersion::current(), request.transport_version, &request.release_version, channel)?;
    let mut out = StreamOut::new();
    // HandshakeResponse.writeTo
    out.write_vint(version.id());
    if stream_version.supports(v9_handshake_version()) {
        out.write_string(crate::RELEASE_VERSION);
    }
    Ok(out.into_bytes())
}

/// TransportHandshaker.ensureCompatibleVersion
pub fn ensure_compatible_version(
    local: TransportVersion,
    remote: TransportVersion,
    release_version: &str,
    channel: &str,
) -> Result<TransportVersion, WireException> {
    if TransportVersion::is_compatible(remote) {
        if TransportVersion::min(remote, local) == local {
            return Ok(local);
        }
        let best = remote.best_known_version();
        if best != TransportVersion::zero() {
            if best != remote {
                eprintln!(
                    "[WARN ][o.e.t.TransportHandshaker] Negotiating transport handshake with remote node with version [{release_version}/{remote}] received on [{channel}] which appears to be from a chronologically-newer release with a numerically-older version compared to this node's version [{}/{local}]. Upgrading to this version from a chronologically-newer release may not work reliably and is not recommended. Falling back to transport protocol version [{best}].",
                    crate::RELEASE_VERSION
                );
            }
            return Ok(best);
        }
    }
    let message = format!(
        "Rejecting unreadable transport handshake from remote node with version [{release_version}/{remote}] received on [{channel}] since this node has version [{}/{local}] which has an incompatible wire format.",
        crate::RELEASE_VERSION
    );
    eprintln!("[WARN ][o.e.t.TransportHandshaker] {message}");
    Err(WireException::illegal_state(message))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(version: i32, release: &str) -> Vec<u8> {
        let mut out = StreamOut::new();
        write_request(&mut out, v9_handshake_version(), TransportVersion::from_id(version), release);
        out.into_bytes()
    }

    #[test]
    fn the_newer_side_proposes_its_own_version() {
        let current = TransportVersion::current().id();
        let body = handle_handshake(&request(current + 1000, "9.7.0"), 1, v9_handshake_version(), "c").unwrap();
        let mut input = StreamIn::new(&body);
        assert_eq!(input.read_vint().unwrap(), current);
        assert_eq!(input.read_string().unwrap(), "9.6.0");
    }

    #[test]
    fn an_older_known_version_is_used_as_is() {
        let body = handle_handshake(&request(9_250_000, "9.2.0"), 1, v9_handshake_version(), "c").unwrap();
        assert_eq!(StreamIn::new(&body).read_vint().unwrap(), 9_250_000);
    }

    #[test]
    fn incompatible_versions_are_refused() {
        let e = handle_handshake(&request(8_000_099, "8.0.0"), 1, v9_handshake_version(), "chan").unwrap_err();
        assert_eq!(
            e.message.as_deref(),
            Some("Rejecting unreadable transport handshake from remote node with version [8.0.0/8000099] received on [chan] since this node has version [9.6.0/9610006] which has an incompatible wire format.")
        );
    }

    #[test]
    fn trailing_bytes_are_refused() {
        let mut body = request(9_250_000, "9.2.0");
        body.extend_from_slice(&[1, 2, 3]);
        let e = handle_handshake(&body, 5, v9_handshake_version(), "c").unwrap_err();
        assert_eq!(
            e.message.as_deref(),
            Some("Handshake request not fully read for requestId [5], action [internal:tcp/handshake], available [2]; resetting")
        );
    }

    #[test]
    fn a_v8_handshake_carries_no_release() {
        let mut out = StreamOut::new();
        write_request(&mut out, v8_handshake_version(), TransportVersion::from_id(8_841_000), "ignored");
        let r = HandshakeRequest::read(&mut StreamIn::new(&out.into_bytes()), v8_handshake_version()).unwrap();
        assert_eq!(r.transport_version.id(), 8_841_000);
        assert_eq!(r.release_version, TransportVersion::from_id(8_841_000).to_release_version());
    }
}
