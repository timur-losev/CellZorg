// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   ElasticsearchException.java (writeException, writeTo, writeStackTraces,
//     the exception ids: ACTION_NOT_FOUND_TRANSPORT_EXCEPTION 101,
//     REMOTE_TRANSPORT_EXCEPTION 103)
//   transport/ActionTransportException.java (buildMessage)
//   transport/ActionNotFoundTransportException.java
//   transport/RemoteTransportException.java
//
// The wire form of an exception: a boolean (present), then either one of
// the JDK exceptions with a fixed code (6 IllegalArgumentException, 14
// IllegalStateException, ...) followed by its message, cause and stack
// trace, or code 0 and the id of a registered Elasticsearch exception
// followed by its message, cause, stack trace, suppressed exceptions,
// headers, metadata and the fields of its class.
//
// JVM artifact: the stack trace elements. They name frames of the Java
// implementation; the node writes an empty trace (DIVERGENCES D-0135).

use es_codec::stream::StreamOut;

/// A JDK exception's code in writeException.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JdkKind {
    IllegalArgument,
    IllegalState,
    Io,
}

impl JdkKind {
    fn code(self) -> i32 {
        match self {
            JdkKind::IllegalArgument => 6,
            JdkKind::IllegalState => 14,
            JdkKind::Io => 17,
        }
    }
}

/// The class of an Elasticsearch exception and the fields it writes after
/// the common ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EsKind {
    /// ActionNotFoundTransportException: its action
    ActionNotFound { action: Option<String> },
    /// RemoteTransportException
    RemoteTransport,
}

impl EsKind {
    fn id(&self) -> i32 {
        match self {
            EsKind::ActionNotFound { .. } => 101,
            EsKind::RemoteTransport => 103,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Jdk(JdkKind),
    Es(EsKind),
}

/// An exception to put on the wire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireException {
    pub kind: Kind,
    pub message: Option<String>,
    pub cause: Option<Box<WireException>>,
}

impl WireException {
    pub fn illegal_state(message: impl Into<String>) -> WireException {
        WireException { kind: Kind::Jdk(JdkKind::IllegalState), message: Some(message.into()), cause: None }
    }

    pub fn illegal_argument(message: impl Into<String>) -> WireException {
        WireException { kind: Kind::Jdk(JdkKind::IllegalArgument), message: Some(message.into()), cause: None }
    }

    /// new ActionNotFoundTransportException(action)
    pub fn action_not_found(action: &str) -> WireException {
        WireException {
            kind: Kind::Es(EsKind::ActionNotFound { action: Some(action.to_string()) }),
            message: Some(format!("No handler for action [{action}]")),
            cause: None,
        }
    }

    /// new RemoteTransportException(nodeName, localAddress, action, error),
    /// as OutboundHandler.sendErrorResponse wraps every error it sends.
    /// `address` is NetworkAddress.format of the channel's local address.
    pub fn remote_transport(node_name: &str, address: &str, action: &str, cause: WireException) -> WireException {
        WireException {
            kind: Kind::Es(EsKind::RemoteTransport),
            message: Some(format!("[{node_name}][{address}][{action}]")),
            cause: Some(Box::new(cause)),
        }
    }

    /// StreamOutput.writeException
    pub fn write(&self, out: &mut StreamOut) {
        out.write_bool(true);
        match &self.kind {
            Kind::Jdk(k) => {
                out.write_vint(k.code());
                out.write_optional_string(self.message.as_deref());
                write_optional(self.cause.as_deref(), out);
                write_stack_traces(out);
            }
            Kind::Es(k) => {
                out.write_vint(0);
                out.write_vint(k.id());
                // ElasticsearchException.writeTo
                out.write_optional_string(self.message.as_deref());
                write_optional(self.cause.as_deref(), out);
                write_stack_traces(out);
                // the body headers and the metadata
                out.write_vint(0);
                out.write_vint(0);
                match k {
                    EsKind::ActionNotFound { action } => out.write_optional_string(action.as_deref()),
                    EsKind::RemoteTransport => {}
                }
            }
        }
    }
}

fn write_optional(e: Option<&WireException>, out: &mut StreamOut) {
    match e {
        Some(e) => e.write(out),
        None => out.write_bool(false),
    }
}

/// writeStackTraces: no frames, no suppressed exceptions.
fn write_stack_traces(out: &mut StreamOut) {
    out.write_vint(0);
    out.write_vint(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remote_action_not_found() {
        let e = WireException::remote_transport("n1", "127.0.0.1:9300", "x:y", WireException::action_not_found("x:y"));
        assert_eq!(e.message.as_deref(), Some("[n1][127.0.0.1:9300][x:y]"));
        let mut out = StreamOut::new();
        e.write(&mut out);
        let mut want = vec![1, 0, 103, 1, 25];
        want.extend_from_slice(b"[n1][127.0.0.1:9300][x:y]");
        // the cause: present, code 0, id 101, its message
        want.extend_from_slice(&[1, 0, 101, 1, 27]);
        want.extend_from_slice(b"No handler for action [x:y]");
        // no cause, no frames, no suppressed, no headers, no metadata, the action
        want.extend_from_slice(&[0, 0, 0, 0, 0, 1, 3]);
        want.extend_from_slice(b"x:y");
        // the outer exception's frames, suppressed, headers and metadata
        want.extend_from_slice(&[0, 0, 0, 0]);
        assert_eq!(out.into_bytes(), want);
    }
}
