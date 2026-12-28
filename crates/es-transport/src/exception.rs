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
//     each reads; ElasticsearchException(StreamInput): message, cause;
//     getExceptionName)
//   ElasticsearchStatusException.java, common/ParsingException.java,
//     common/io/stream/NotSerializableExceptionWrapper.java (their fields)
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
//
// An exception the node raised itself goes out as its class when the
// class is a plain one (exception_ids: it writes nothing after the common
// fields), as ElasticsearchStatusException or ParsingException with their
// fields, and otherwise as the NotSerializableExceptionWrapper
// Elasticsearch uses for a class it cannot write, which renders under the
// original exception's name and status.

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
    /// any other Elasticsearch exception: its id, body headers, metadata
    /// (keys with their `es.` prefix) and the fields of its class
    Named { id: i32, headers: Vec<(String, Vec<String>)>, metadata: Vec<(String, Vec<String>)>, fields: ClassFields },
}

/// The fields an exception class writes after the common ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClassFields {
    /// a plain class
    None,
    /// ElasticsearchStatusException: its RestStatus's name
    Status(String),
    /// ParsingException: its line and column (-1 when unknown)
    Parsing(i32, i32),
    /// NotSerializableExceptionWrapper: the name it renders as and its
    /// RestStatus's name
    Wrapper { name: String, status: String },
}

impl EsKind {
    fn id(&self) -> i32 {
        match self {
            EsKind::ActionNotFound { .. } => 101,
            EsKind::RemoteTransport => 103,
            EsKind::Named { id, .. } => *id,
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
                match k {
                    EsKind::Named { headers, metadata, .. } => {
                        write_map_of_lists(out, headers);
                        write_map_of_lists(out, metadata);
                    }
                    _ => {
                        out.write_vint(0);
                        out.write_vint(0);
                    }
                }
                match k {
                    EsKind::ActionNotFound { action } => out.write_optional_string(action.as_deref()),
                    EsKind::RemoteTransport => {}
                    EsKind::Named { fields, .. } => match fields {
                        ClassFields::None => {}
                        ClassFields::Status(status) => out.write_string(status),
                        ClassFields::Parsing(line, column) => {
                            out.write_int(*line);
                            out.write_int(*column);
                        }
                        ClassFields::Wrapper { name, status } => {
                            out.write_string(name);
                            out.write_string(status);
                        }
                    },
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
            .binary_search_by_key(&id, |(i, _, _)| *i)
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

/// StreamOutput.writeMap of string lists (writeMapOfLists)
fn write_map_of_lists(out: &mut StreamOut, map: &[(String, Vec<String>)]) {
    out.write_vint(map.len() as i32);
    for (k, values) in map {
        out.write_string(k);
        out.write_string_collection(values);
    }
}

/// ElasticsearchException.getExceptionName of a class: its simple name in
/// underscore case (an underscore before each upper-case letter but the
/// first).
pub fn exception_name(simple_name: &str) -> String {
    let mut out = String::with_capacity(simple_name.len() + 8);
    for (i, c) in simple_name.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// An exception the node raised, as it goes on the wire: the JDK
/// exceptions with a code by their code, an Elasticsearch exception by
/// its class (see the file comment), each cause the same way.
pub fn from_es_exception(e: &es_index::errors::EsException) -> WireException {
    let message = if e.null_reason { None } else { Some(e.reason.clone()) };
    let cause = e.caused_by.as_deref().map(|c| Box::new(from_es_exception(c)));
    if !e.is_elasticsearch {
        let jdk = match e.error_type.as_str() {
            "illegal_argument_exception" => Some(JdkKind::IllegalArgument),
            "illegal_state_exception" => Some(JdkKind::IllegalState),
            "i_o_exception" => Some(JdkKind::Io),
            _ => None,
        };
        if let Some(jdk) = jdk {
            return WireException { kind: Kind::Jdk(jdk), message, cause };
        }
    }
    let class = crate::exception_ids::ES_EXCEPTIONS.iter().find(|(_, name, _)| exception_name(name) == e.error_type);
    let status = es_index::errors::status_name(e.status).to_string();
    let (id, fields) = match class {
        Some((id, _, true)) => (*id, ClassFields::None),
        Some((145, _, _)) => (145, ClassFields::Status(status)),
        Some((40, _, _)) => {
            let (line, column) = e.parse_location.map(|(l, c)| (l as i32, c as i32)).unwrap_or((-1, -1));
            (40, ClassFields::Parsing(line, column))
        }
        _ => (62, ClassFields::Wrapper { name: e.error_type.clone(), status }),
    };
    let metadata = e.metadata.iter().map(|(k, v)| (format!("es.{k}"), v.clone())).collect();
    WireException { kind: Kind::Es(EsKind::Named { id, headers: Vec::new(), metadata, fields }), message, cause }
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
