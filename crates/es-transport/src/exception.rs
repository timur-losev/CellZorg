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
//   ElasticsearchException.java (readException: the JDK codes and what
//     each reads; ElasticsearchException(StreamInput): message, cause)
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

use es_codec::stream::{StreamIn, StreamOut};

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

/// An exception as read from the wire, as far as its chain of classes and
/// messages: each one's message comes before its cause, so the chain can
/// be read without the fields of each class that follow it (which a
/// reader would need to know every class to read).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadException {
    /// the class's simple name (its id or code when unknown)
    pub class: String,
    pub message: Option<String>,
    pub cause: Option<Box<ReadException>>,
}

impl ReadException {
    /// "class: message", as Throwable.toString
    fn describe_one(&self) -> String {
        match &self.message {
            Some(m) => format!("{}: {m}", self.class),
            None => self.class.clone(),
        }
    }

    /// Throwable.toString of this exception, each cause after it.
    pub fn describe(&self) -> String {
        let mut text = self.describe_one();
        let mut cause = self.cause.as_deref();
        while let Some(c) = cause {
            text.push_str("; nested: ");
            text.push_str(&c.describe_one());
            cause = c.cause.as_deref();
        }
        text
    }

    /// The innermost exception (ExceptionsHelper.unwrapCause does it for
    /// the wrapping ones; a remote error's root is what the peer threw).
    pub fn root(&self) -> &ReadException {
        let mut e = self;
        while let Some(c) = e.cause.as_deref() {
            e = c;
        }
        e
    }
}

/// The class of each JDK exception code ElasticsearchException.readException
/// knows, and whether its message and cause follow the code directly.
fn jdk_class(code: i32) -> Option<(&'static str, bool)> {
    Some(match code {
        1 => ("CorruptIndexException", false),
        2 => ("IndexFormatTooNewException", false),
        3 => ("IndexFormatTooOldException", false),
        4 => ("NullPointerException", false),
        5 => ("NumberFormatException", false),
        6 => ("IllegalArgumentException", true),
        7 => ("AlreadyClosedException", true),
        8 => ("EOFException", false),
        9 => ("SecurityException", true),
        10 => ("StringIndexOutOfBoundsException", false),
        11 => ("ArrayIndexOutOfBoundsException", false),
        12 => ("FileNotFoundException", false),
        13 => ("FileSystemException", false),
        14 => ("IllegalStateException", true),
        15 => ("LockObtainFailedException", true),
        16 => ("InterruptedException", false),
        17 => ("IOException", true),
        18 => ("EsRejectedExecutionException", false),
        _ => return None,
    })
}

/// StreamInput.readOptionalException (ElasticsearchException.readException),
/// as far as the chain of classes and messages.
pub fn read_exception(input: &mut StreamIn<'_>) -> es_codec::stream::Result<Option<ReadException>> {
    if !input.read_bool()? {
        return Ok(None);
    }
    let code = input.read_vint()?;
    if code == 0 {
        let id = input.read_vint()?;
        let class = crate::exception_ids::ES_EXCEPTIONS
            .binary_search_by_key(&id, |(i, _)| *i)
            .map(|i| crate::exception_ids::ES_EXCEPTIONS[i].1.to_string())
            .unwrap_or_else(|_| format!("ElasticsearchException[{id}]"));
        let message = input.read_optional_string()?;
        let cause = read_exception(input)?.map(Box::new);
        return Ok(Some(ReadException { class, message, cause }));
    }
    let Some((class, message_and_cause)) = jdk_class(code) else {
        return Err(es_codec::stream::StreamError(format!("no such exception for id: {code}")));
    };
    let (message, cause) = match code {
        _ if message_and_cause => (input.read_optional_string()?, read_exception(input)?.map(Box::new)),
        // CorruptIndexException: its message, the resource, then the cause
        1 => {
            let message = input.read_optional_string()?;
            input.read_optional_string()?;
            (message, read_exception(input)?.map(Box::new))
        }
        4 | 5 | 8 | 10 | 11 | 12 | 16 => (input.read_optional_string()?, None),
        18 => {
            input.read_bool()?;
            (input.read_optional_string()?, None)
        }
        // the index format exceptions and FileSystemException compose
        // their messages from fields
        _ => (None, None),
    };
    Ok(Some(ReadException { class: class.to_string(), message, cause }))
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

    #[test]
    fn the_chain_reads_back() {
        let e = WireException::remote_transport("n1", "127.0.0.1:9300", "x:y", WireException::illegal_state("bad"));
        let mut out = StreamOut::new();
        e.write(&mut out);
        let bytes = out.into_bytes();
        let r = read_exception(&mut StreamIn::new(&bytes)).unwrap().unwrap();
        assert_eq!(r.class, "RemoteTransportException");
        assert_eq!(r.root().class, "IllegalStateException");
        assert_eq!(r.describe(), "RemoteTransportException: [n1][127.0.0.1:9300][x:y]; nested: IllegalStateException: bad");
    }
}
