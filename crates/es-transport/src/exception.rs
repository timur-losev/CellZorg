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
//     common/io/stream/NotSerializableExceptionWrapper.java,
//     script/ScriptException.java (their fields)
//
// The wire form of an exception: a boolean (present), then either one of
// the JDK exceptions with a fixed code (6 IllegalArgumentException, 14
// IllegalStateException, ...) followed by its message, cause (not for the
// classes that drop it: NumberFormatException and others) and stack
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
    NullPointer,
    NumberFormat,
    IllegalArgument,
    AlreadyClosed,
    Eof,
    Security,
    StringIndexOutOfBounds,
    ArrayIndexOutOfBounds,
    FileNotFound,
    IllegalState,
    Interrupted,
    Io,
}

impl JdkKind {
    fn code(self) -> i32 {
        match self {
            JdkKind::NullPointer => 4,
            JdkKind::NumberFormat => 5,
            JdkKind::IllegalArgument => 6,
            JdkKind::AlreadyClosed => 7,
            JdkKind::Eof => 8,
            JdkKind::Security => 9,
            JdkKind::StringIndexOutOfBounds => 10,
            JdkKind::ArrayIndexOutOfBounds => 11,
            JdkKind::FileNotFound => 12,
            JdkKind::IllegalState => 14,
            JdkKind::Interrupted => 16,
            JdkKind::Io => 17,
        }
    }

    /// writeException writes the cause of the class (the ones it does not
    /// are written without)
    fn writes_cause(self) -> bool {
        !matches!(
            self,
            JdkKind::NullPointer
                | JdkKind::NumberFormat
                | JdkKind::Eof
                | JdkKind::StringIndexOutOfBounds
                | JdkKind::ArrayIndexOutOfBounds
                | JdkKind::FileNotFound
                | JdkKind::Interrupted
        )
    }

    /// The kind of a JDK exception by the name it renders under
    fn of_error_type(error_type: &str) -> Option<JdkKind> {
        Some(match error_type {
            "null_pointer_exception" => JdkKind::NullPointer,
            "number_format_exception" => JdkKind::NumberFormat,
            "illegal_argument_exception" => JdkKind::IllegalArgument,
            "already_closed_exception" => JdkKind::AlreadyClosed,
            "e_o_f_exception" => JdkKind::Eof,
            "security_exception" => JdkKind::Security,
            "string_index_out_of_bounds_exception" => JdkKind::StringIndexOutOfBounds,
            "array_index_out_of_bounds_exception" => JdkKind::ArrayIndexOutOfBounds,
            "file_not_found_exception" => JdkKind::FileNotFound,
            "illegal_state_exception" => JdkKind::IllegalState,
            "interrupted_exception" => JdkKind::Interrupted,
            "i_o_exception" => JdkKind::Io,
            _ => return None,
        })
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
    /// ScriptException: the script stack, the script, its language and
    /// the position (offset, start, end)
    Script { stack: Vec<String>, script: String, lang: String, position: Option<(i32, i32, i32)> },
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

    /// An Elasticsearch exception of a class that writes no fields of its
    /// own (CoordinationStateRejectedException and its like), by its simple
    /// name
    pub fn plain(class: &str, message: impl Into<String>) -> WireException {
        let id = crate::exception_ids::ES_EXCEPTIONS
            .iter()
            .find(|r| r.1 == class && r.2.is_empty())
            .map(|r| r.0)
            .unwrap_or_else(|| panic!("[{class}] is not an exception class without fields of its own"));
        WireException {
            kind: Kind::Es(EsKind::Named { id, headers: Vec::new(), metadata: Vec::new(), fields: ClassFields::None }),
            message: Some(message.into()),
            cause: None,
        }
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
                if k.writes_cause() {
                    write_optional(self.cause.as_deref(), out);
                }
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
                        ClassFields::Script { stack, script, lang, position } => {
                            out.write_string_collection(stack);
                            out.write_string(script);
                            out.write_string(lang);
                            out.write_bool(position.is_some());
                            if let Some((offset, start, end)) = position {
                                out.write_int(*offset);
                                out.write_int(*start);
                                out.write_int(*end);
                            }
                        }
                    },
                }
            }
        }
    }
}

/// A ScriptException's own fields, from the members it renders
/// (script_stack, script, lang and position)
fn script_fields(e: &es_index::errors::EsException) -> Option<ClassFields> {
    let own: serde_json::Value = serde_json::from_str(&format!("{{{}}}", e.own_xcontent.as_deref()?)).ok()?;
    let stack = own.get("script_stack")?.as_array()?.iter().map(|f| f.as_str().map(str::to_string)).collect::<Option<Vec<_>>>()?;
    let script = own.get("script")?.as_str()?.to_string();
    let lang = own.get("lang")?.as_str()?.to_string();
    let position = match own.get("position") {
        None => None,
        Some(p) => {
            let int = |k: &str| p.get(k).and_then(serde_json::Value::as_i64).map(|v| v as i32);
            Some((int("offset")?, int("start")?, int("end")?))
        }
    };
    Some(ClassFields::Script { stack, script, lang, position })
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
    /// the whole exception, when the fields of all its classes are known
    pub full: Option<Box<FullException>>,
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

    /// The chain of classes and messages of an exception read in full,
    /// which it keeps
    pub fn of_full(full: FullException) -> ReadException {
        ReadException {
            class: full.class.clone(),
            message: full.message.clone(),
            cause: full.cause.as_deref().cloned().map(|c| Box::new(ReadException::of_full(c))),
            full: Some(Box::new(full)),
        }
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
            .binary_search_by_key(&id, |r| r.0)
            .map(|i| crate::exception_ids::ES_EXCEPTIONS[i].1.to_string())
            .unwrap_or_else(|_| format!("ElasticsearchException[{id}]"));
        let message = input.read_optional_string()?;
        let cause = read_exception(input)?.map(Box::new);
        return Ok(Some(ReadException { class, message, cause, full: None }));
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
    Ok(Some(ReadException { class: class.to_string(), message, cause, full: None }))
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
/// first), less an `Elasticsearch` prefix.
pub fn exception_name(simple_name: &str) -> String {
    let simple_name = simple_name.strip_prefix("Elasticsearch").filter(|r| !r.is_empty()).unwrap_or(simple_name);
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
        if let Some(jdk) = JdkKind::of_error_type(&e.error_type) {
            return WireException { kind: Kind::Jdk(jdk), message, cause };
        }
    }
    let class = crate::exception_ids::ES_EXCEPTIONS.iter().find(|r| exception_name(r.1) == e.error_type);
    let status = es_index::errors::status_name(e.status).to_string();
    let (id, fields) = match class {
        Some((id, _, "", ..)) => (*id, ClassFields::None),
        Some((145, ..)) => (145, ClassFields::Status(status)),
        Some((40, ..)) => {
            let (line, column) = e.parse_location.map(|(l, c)| (l as i32, c as i32)).unwrap_or((-1, -1));
            (40, ClassFields::Parsing(line, column))
        }
        // ScriptException: its fields as it renders them
        Some((143, ..)) => match script_fields(e) {
            Some(fields) => (143, fields),
            None => (62, ClassFields::Wrapper { name: e.error_type.clone(), status }),
        },
        _ => (62, ClassFields::Wrapper { name: e.error_type.clone(), status }),
    };
    // NotSerializableExceptionWrapper(Throwable): the wrapped exception's
    // name before its message
    let message = match (id, e.is_elasticsearch) {
        (62, false) => Some(format!("{}: {}", e.error_type, e.reason)),
        _ => message,
    };
    let metadata = e.metadata.iter().map(|(k, v)| (format!("es.{k}"), v.clone())).collect();
    WireException { kind: Kind::Es(EsKind::Named { id, headers: Vec::new(), metadata, fields }), message, cause }
}

/// An exception read in full (ElasticsearchException.readException): what
/// renders it - its class, message, cause, body headers, metadata and
/// suppressed exceptions - and the fields of its class that do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FullException {
    /// the class's simple name
    pub class: String,
    /// an Elasticsearch exception (written with its id), not a JDK one
    pub is_elasticsearch: bool,
    pub message: Option<String>,
    pub cause: Option<Box<FullException>>,
    pub suppressed: Vec<FullException>,
    pub headers: Vec<(String, Vec<String>)>,
    /// with their `es.` prefixes
    pub metadata: Vec<(String, Vec<String>)>,
    /// ElasticsearchStatusException's and NotSerializableExceptionWrapper's
    /// RestStatus name
    pub status: Option<String>,
    /// NotSerializableExceptionWrapper: the name it renders as
    pub wrapped_name: Option<String>,
    /// ParsingException: line and column
    pub parse_location: Option<(i32, i32)>,
    /// SearchPhaseExecutionException: the phase and the shard failures
    pub phase: Option<String>,
    pub shard_failures: Vec<crate::search::ReadShardFailure>,
    /// SearchException: the shard it failed on
    pub shard_target: Option<crate::search::ShardTarget>,
    /// ScriptException: its script stack, script, lang and position
    pub script: Option<Box<ScriptFields>>,
}

/// ScriptException's own fields: the stack, the script, its lang and the
/// position (offset, start, end) when known
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptFields {
    pub stack: Vec<String>,
    pub script: String,
    pub lang: String,
    pub position: Option<(i32, i32, i32)>,
}

/// The generated table's row of an Elasticsearch exception class:
/// (writer, status, wrapper).
fn class_row(class: &str) -> Option<(&'static str, &'static str, bool)> {
    crate::exception_ids::ES_EXCEPTIONS.iter().find(|r| r.1 == class).map(|r| (r.2, r.3, r.4))
}

impl FullException {
    /// ElasticsearchException.getExceptionName
    pub fn type_name(&self) -> String {
        match &self.wrapped_name {
            Some(name) => name.clone(),
            None => exception_name(&self.class),
        }
    }

    /// An ElasticsearchWrapperException, which ExceptionsHelper.unwrapCause
    /// looks through
    pub fn is_wrapper(&self) -> bool {
        self.is_elasticsearch && class_row(&self.class).is_some_and(|r| r.2)
    }

    /// ExceptionsHelper.unwrapCause: the first exception of the chain that
    /// is not a wrapper with a cause
    pub fn unwrap_cause(&self) -> &FullException {
        let mut e = self;
        let mut levels = 0;
        while e.is_wrapper() && levels <= 10 {
            match e.cause.as_deref() {
                Some(c) => e = c,
                None => break,
            }
            levels += 1;
        }
        e
    }

    /// ExceptionsHelper.status: the exception's RestStatus code
    pub fn rest_status(&self) -> u16 {
        if !self.is_elasticsearch {
            return match self.class.as_str() {
                "IllegalArgumentException" => 400,
                "EsRejectedExecutionException" => 429,
                _ => 500,
            };
        }
        if let Some(status) = self.status.as_deref().and_then(es_index::errors::status_of_name) {
            return status;
        }
        if self.class == "SearchPhaseExecutionException" || self.class == "ReduceSearchPhaseException" {
            // SearchPhaseExecutionException.status
            if self.shard_failures.is_empty() {
                return self.cause.as_deref().map_or(503, FullException::rest_status);
            }
            let status_of = |f: &crate::search::ReadShardFailure| es_index::errors::status_of_name(&f.status).unwrap_or(500);
            let mut status = None;
            for f in &self.shard_failures {
                let s = status_of(f);
                if (502..=504).contains(&s) {
                    return s;
                } else if s >= 500 {
                    status = Some(s);
                }
            }
            return status.unwrap_or_else(|| status_of(&self.shard_failures[0]));
        }
        match class_row(&self.class) {
            Some((_, status, _)) if !status.is_empty() && status != "?" => es_index::errors::status_of_name(status).unwrap_or(500),
            // ElasticsearchException.status: the unwrapped cause's
            _ => {
                let actual = self.unwrap_cause();
                if std::ptr::eq(actual, self) {
                    500
                } else {
                    actual.rest_status()
                }
            }
        }
    }
}

fn unsupported_fields(class: &str) -> es_codec::stream::StreamError {
    es_codec::stream::StreamError(format!("reading the fields of a [{class}] over the transport protocol is not supported yet"))
}

fn read_map_of_lists(input: &mut StreamIn<'_>) -> es_codec::stream::Result<Vec<(String, Vec<String>)>> {
    let n = input.read_count()?;
    let mut map = Vec::with_capacity(n);
    for _ in 0..n {
        let k = input.read_string()?;
        map.push((k, input.read_string_collection()?));
    }
    Ok(map)
}

/// readStackTrace: the frames, dropped, then the suppressed exceptions.
fn read_stack_trace(input: &mut StreamIn<'_>) -> es_codec::stream::Result<Vec<FullException>> {
    let frames = input.read_count()?;
    for _ in 0..frames {
        input.read_string()?;
        input.read_optional_string()?;
        input.read_string()?;
        input.read_vint()?;
    }
    let n = input.read_count()?;
    let mut suppressed = Vec::new();
    for _ in 0..n {
        if let Some(e) = read_full_exception(input)? {
            suppressed.push(e);
        }
    }
    Ok(suppressed)
}

/// ElasticsearchException(StreamInput) of a class without fields of its
/// own, read where the stream carries the exception itself, not its id
/// (a list of exceptions of one class): the message, the cause, the stack
/// trace, the headers and the metadata.
pub fn read_exception_body(input: &mut StreamIn<'_>, class: &str) -> es_codec::stream::Result<FullException> {
    Ok(FullException {
        class: class.to_string(),
        is_elasticsearch: true,
        message: input.read_optional_string()?,
        cause: read_full_exception(input)?.map(Box::new),
        suppressed: read_stack_trace(input)?,
        headers: read_map_of_lists(input)?,
        metadata: read_map_of_lists(input)?,
        status: None,
        wrapped_name: None,
        parse_location: None,
        phase: None,
        shard_failures: Vec::new(),
        shard_target: None,
        script: None,
    })
}

/// StreamInput.readOptionalException, read in full: a JDK exception by its
/// code, an Elasticsearch one by its id, with the fields of the classes
/// whose own fields are known (a failure for the others).
pub fn read_full_exception(input: &mut StreamIn<'_>) -> es_codec::stream::Result<Option<FullException>> {
    if !input.read_bool()? {
        return Ok(None);
    }
    let code = input.read_vint()?;
    let mut e = FullException {
        class: String::new(),
        is_elasticsearch: code == 0,
        message: None,
        cause: None,
        suppressed: Vec::new(),
        headers: Vec::new(),
        metadata: Vec::new(),
        status: None,
        wrapped_name: None,
        parse_location: None,
        phase: None,
        shard_failures: Vec::new(),
        shard_target: None,
        script: None,
    };
    if code != 0 {
        let Some((class, _)) = jdk_class(code) else {
            return Err(es_codec::stream::StreamError(format!("no such exception for id: {code}")));
        };
        e.class = class.to_string();
        match code {
            6 | 7 | 9 | 14 | 15 | 17 => {
                e.message = input.read_optional_string()?;
                e.cause = read_full_exception(input)?.map(Box::new);
            }
            1 => {
                e.message = input.read_optional_string()?;
                input.read_optional_string()?;
                e.cause = read_full_exception(input)?.map(Box::new);
            }
            4 | 5 | 8 | 10 | 11 | 12 | 16 => e.message = input.read_optional_string()?,
            18 => {
                input.read_bool()?;
                e.message = input.read_optional_string()?;
            }
            _ => return Err(unsupported_fields(class)),
        }
        e.suppressed = read_stack_trace(input)?;
        return Ok(Some(e));
    }
    let id = input.read_vint()?;
    let Ok(at) = crate::exception_ids::ES_EXCEPTIONS.binary_search_by_key(&id, |r| r.0) else {
        return Err(es_codec::stream::StreamError(format!("unknown exception for id: {id}")));
    };
    let (_, class, writer, _, _) = crate::exception_ids::ES_EXCEPTIONS[at];
    e.class = class.to_string();
    // ElasticsearchException(StreamInput)
    e.message = input.read_optional_string()?;
    e.cause = read_full_exception(input)?.map(Box::new);
    e.suppressed = read_stack_trace(input)?;
    e.headers = read_map_of_lists(input)?;
    e.metadata = read_map_of_lists(input)?;
    match writer {
        "" | "ConnectTransportException" | "ActionTransportException" => {}
        "ElasticsearchStatusException" => e.status = Some(input.read_string()?),
        "ParsingException" => {
            let line = input.read_int()?;
            e.parse_location = Some((line, input.read_int()?));
        }
        "NotSerializableExceptionWrapper" => {
            e.wrapped_name = Some(input.read_string()?);
            e.status = Some(input.read_string()?);
        }
        "SearchException" => {
            if input.read_bool()? {
                e.shard_target = Some(crate::search::ShardTarget::read(input).map_err(stream_error)?);
            }
        }
        "SearchPhaseExecutionException" => {
            e.phase = input.read_optional_string()?;
            let n = input.read_count()?;
            for _ in 0..n {
                e.shard_failures.push(crate::search::ReadShardFailure::read(input).map_err(stream_error)?);
            }
        }
        "CircuitBreakingException" => {
            input.read_long()?;
            input.read_long()?;
            input.read_enum(2)?;
        }
        "IllegalIndexShardStateException" => {
            input.read_byte()?;
        }
        "ScriptException" => {
            let stack = input.read_string_collection()?;
            let script = input.read_string()?;
            let lang = input.read_string()?;
            let position = if input.read_bool()? { Some((input.read_int()?, input.read_int()?, input.read_int()?)) } else { None };
            e.script = Some(Box::new(ScriptFields { stack, script, lang, position }));
        }
        _ => return Err(unsupported_fields(class)),
    }
    Ok(Some(e))
}

fn stream_error(e: crate::search::WireError) -> es_codec::stream::StreamError {
    match e {
        crate::search::WireError::Stream(s) => s,
        other => es_codec::stream::StreamError(other.to_string()),
    }
}

/// ElasticsearchException.writeTo of an exception whose class writes no
/// fields of its own, written without its class (as a collection of one
/// class is): the message, the cause, no stack trace, no body headers, the
/// metadata in the order given
pub fn write_exception_body(out: &mut StreamOut, message: &str, cause: Option<&WireException>, metadata: &[(String, Vec<String>)]) {
    out.write_optional_string(Some(message));
    write_optional(cause, out);
    write_stack_traces(out);
    out.write_vint(0);
    write_map_of_lists(out, metadata);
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
    fn an_elasticsearch_error_response_reads_in_full() {
        // the error response of an Elasticsearch 9.6.0 node to a remote
        // search of a missing index, stack traces and all
        let bytes = include_bytes!("../testdata/index_not_found_error.bin");
        let mut input = StreamIn::new(bytes);
        let e = read_full_exception(&mut input).unwrap().unwrap();
        assert_eq!(input.remaining(), 0);
        assert_eq!(e.class, "RemoteTransportException");
        let cause = e.cause.as_deref().unwrap();
        assert_eq!((cause.class.as_str(), cause.type_name().as_str()), ("IndexNotFoundException", "index_not_found_exception"));
        assert_eq!(cause.message.as_deref(), Some("no such index [zz-nosuch]"));
        let keys: Vec<&str> = cause.metadata.iter().map(|(k, _)| k.as_str()).collect();
        assert!(keys.contains(&"es.index") && keys.contains(&"es.resource.type"), "{keys:?}");
    }

    #[test]
    fn written_exceptions_read_back_in_full() {
        let mut inner = es_index::errors::EsException::new("status_exception", "boom", 409);
        inner.metadata.push(("index".into(), vec!["x".into()]));
        let e = WireException::remote_transport("n1", "127.0.0.1:9300", "x:y", from_es_exception(&inner));
        let mut out = StreamOut::new();
        e.write(&mut out);
        let bytes = out.into_bytes();
        let mut input = StreamIn::new(&bytes);
        let r = read_full_exception(&mut input).unwrap().unwrap();
        assert_eq!(input.remaining(), 0);
        let cause = r.cause.unwrap();
        assert_eq!(cause.type_name(), "status_exception");
        assert_eq!(cause.status.as_deref(), Some("CONFLICT"));
        assert_eq!(cause.metadata, vec![("es.index".to_string(), vec!["x".to_string()])]);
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

    #[test]
    fn a_script_exception_writes_its_script_stack_script_language_and_position() {
        let mut e = es_index::errors::EsException::new("script_exception", "runtime error", 400);
        e.own_xcontent = Some(
            r#""script_stack":["state.t.add(doc[\"n\"].value)","                    ^---- HERE"],"script":"state.t.add(doc[\"n\"].value)","lang":"painless","position":{"offset":20,"start":0,"end":27}"#.into(),
        );
        let w = from_es_exception(&e);
        let Kind::Es(EsKind::Named { id: 143, fields: ClassFields::Script { stack, script, lang, position }, .. }) = &w.kind else {
            panic!("{:?}", w.kind)
        };
        assert_eq!(stack.len(), 2);
        assert_eq!((script.as_str(), lang.as_str(), *position), ("state.t.add(doc[\"n\"].value)", "painless", Some((20, 0, 27))));
        // the stream reads it back to its end
        let mut out = StreamOut::new();
        w.write(&mut out);
        let bytes = out.into_bytes();
        let mut input = StreamIn::new(&bytes);
        let read = read_full_exception(&mut input).unwrap().unwrap();
        assert_eq!(read.class, "ScriptException");
        let s = read.script.expect("the script fields");
        assert_eq!((s.stack.len(), s.script.as_str(), s.lang.as_str(), s.position), (2, "state.t.add(doc[\"n\"].value)", "painless", Some((20, 0, 27))));
        assert_eq!(input.remaining(), 0);
        // without the fields it renders, the exception is wrapped
        e.own_xcontent = None;
        assert!(matches!(from_es_exception(&e).kind, Kind::Es(EsKind::Named { id: 62, .. })));
    }

    #[test]
    fn plain_java_exceptions_keep_their_codes() {
        // a NumberFormatException goes out as code 5 without its cause, an
        // IllegalArgumentException as code 6 with it
        let mut nfe = es_index::errors::EsException::new("number_format_exception", "For input string: \"x\"", 400);
        nfe.is_elasticsearch = false;
        let mut iae = es_index::errors::EsException::new("illegal_argument_exception", "bad", 400);
        iae.is_elasticsearch = false;
        iae.caused_by = Some(Box::new(nfe.clone()));
        nfe.caused_by = Some(Box::new(iae.clone()));
        for (e, code, class, has_cause) in [(&nfe, 5, "NumberFormatException", false), (&iae, 6, "IllegalArgumentException", true)] {
            let mut out = StreamOut::new();
            from_es_exception(e).write(&mut out);
            let bytes = out.into_bytes();
            assert_eq!(&bytes[..2], &[1, code]);
            let mut input = StreamIn::new(&bytes);
            let r = read_full_exception(&mut input).unwrap().unwrap();
            assert_eq!(input.remaining(), 0);
            assert_eq!(r.class, class);
            assert_eq!(r.cause.is_some(), has_cause);
        }
    }
}
