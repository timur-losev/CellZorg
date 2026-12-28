// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-io/data-streams.md
// No Elastic source code consulted.
//
// DataOutputStream and DataInputStream over bytes in memory: big-endian
// ints, raw bytes, and strings in modified UTF-8 behind a 2-byte length
// (spec §3, §4), with the exceptions the JDK throws (spec §6).
//
// A Java string may hold unpaired surrogates, a Rust string may not: the
// writer takes a &str (whose UTF-16 units are always paired), and
// `DataInput::read_utf` decodes unpaired surrogates as U+FFFD
// (`read_utf_units` returns the units as the JDK reads them).

use crate::JavaException;

const UTF_DATA_FORMAT: &str = "UTFDataFormatException";
const EOF: &str = "EOFException";

/// The modified UTF-8 length of one UTF-16 unit (spec §3.2): U+0001 to
/// U+007F one byte, U+0000 and U+0080 to U+07FF two, the rest three.
fn unit_len(u: u16) -> usize {
    match u {
        0x0001..=0x007F => 1,
        0x0000 | 0x0080..=0x07FF => 2,
        _ => 3,
    }
}

/// DataOutputStream over a growing byte buffer.
#[derive(Debug, Default, Clone)]
pub struct DataOutput {
    buf: Vec<u8>,
}

impl DataOutput {
    pub fn new() -> Self {
        Self::default()
    }

    /// writeInt: four bytes, big-endian (spec §1).
    pub fn write_int(&mut self, v: i32) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    /// write(byte[]): the bytes as they are.
    pub fn write(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// writeUTF: the encoded length as two big-endian bytes, then each
    /// UTF-16 unit on its own in modified UTF-8 (spec §3.1, §3.2). A string
    /// that encodes to more than 65535 bytes writes nothing and fails with
    /// UTFDataFormatException naming its first and last 8 units and its
    /// whole encoded length (spec §3.3).
    pub fn write_utf(&mut self, s: &str) -> Result<(), JavaException> {
        let units: Vec<u16> = s.encode_utf16().collect();
        let len: usize = units.iter().map(|&u| unit_len(u)).sum();
        if len > 65535 {
            let head = String::from_utf16_lossy(&units[..8]);
            let tail = String::from_utf16_lossy(&units[units.len() - 8..]);
            return Err(JavaException::new(
                UTF_DATA_FORMAT,
                format!("encoded string ({head}...{tail}) too long: {len} bytes"),
            ));
        }
        self.buf.extend_from_slice(&(len as u16).to_be_bytes());
        for u in units {
            match unit_len(u) {
                1 => self.buf.push(u as u8),
                2 => self.buf.extend_from_slice(&[0xC0 | (u >> 6) as u8, 0x80 | (u & 0x3F) as u8]),
                _ => self.buf.extend_from_slice(&[
                    0xE0 | (u >> 12) as u8,
                    0x80 | ((u >> 6) & 0x3F) as u8,
                    0x80 | (u & 0x3F) as u8,
                ]),
            }
        }
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.buf
    }
}

/// DataInputStream over bytes in memory.
#[derive(Debug, Clone)]
pub struct DataInput<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> DataInput<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        DataInput { bytes, pos: 0 }
    }

    /// The next `n` bytes; at the end of the stream EOFException with a
    /// null message, the bytes present consumed (spec §2, §4.4).
    fn take(&mut self, n: usize) -> Result<&'a [u8], JavaException> {
        if self.bytes.len() - self.pos < n {
            self.pos = self.bytes.len();
            return Err(JavaException::bare(EOF));
        }
        let out = &self.bytes[self.pos..self.pos + n];
        self.pos += n;
        Ok(out)
    }

    /// readInt: four bytes, big-endian.
    pub fn read_int(&mut self) -> Result<i32, JavaException> {
        Ok(i32::from_be_bytes(self.take(4)?.try_into().expect("four bytes")))
    }

    /// readFully(new byte[n]).
    pub fn read_fully(&mut self, n: usize) -> Result<&'a [u8], JavaException> {
        self.take(n)
    }

    /// read(): the next byte, None (-1) at the end of the stream, and on
    /// every call after it.
    pub fn read(&mut self) -> Option<u8> {
        let b = self.bytes.get(self.pos).copied();
        if b.is_some() {
            self.pos += 1;
        }
        b
    }

    /// readUTF as the UTF-16 units it decodes: the 2-byte length and all
    /// the bytes it declares are read first (an end of stream inside them
    /// is EOFException), then decoded group by group (spec §4.1 to §4.3).
    pub fn read_utf_units(&mut self) -> Result<Vec<u16>, JavaException> {
        let len = u16::from_be_bytes(self.take(2)?.try_into().expect("two bytes")) as usize;
        let b = self.take(len)?;
        let malformed = |p: usize| JavaException::new(UTF_DATA_FORMAT, format!("malformed input around byte {p}"));
        let partial = || JavaException::new(UTF_DATA_FORMAT, "malformed input: partial character at end");
        let cont = |x: u8| x & 0xC0 == 0x80;
        let mut units = Vec::with_capacity(len);
        let mut p = 0;
        while p < len {
            let c = b[p];
            match c >> 4 {
                0..=7 => {
                    units.push(c as u16);
                    p += 1;
                }
                12 | 13 => {
                    if p + 2 > len {
                        return Err(partial());
                    }
                    if !cont(b[p + 1]) {
                        return Err(malformed(p + 2));
                    }
                    units.push((((c & 0x1F) as u16) << 6) | (b[p + 1] & 0x3F) as u16);
                    p += 2;
                }
                14 => {
                    if p + 3 > len {
                        return Err(partial());
                    }
                    if !cont(b[p + 1]) || !cont(b[p + 2]) {
                        return Err(malformed(p + 2));
                    }
                    units.push((((c & 0x0F) as u16) << 12) | (((b[p + 1] & 0x3F) as u16) << 6) | (b[p + 2] & 0x3F) as u16);
                    p += 3;
                }
                // 10xxxxxx and 1111xxxx cannot start a group
                _ => return Err(malformed(p)),
            }
        }
        Ok(units)
    }

    /// readUTF as a string, unpaired surrogates as U+FFFD.
    pub fn read_utf(&mut self) -> Result<String, JavaException> {
        Ok(String::from_utf16_lossy(&self.read_utf_units()?))
    }

    /// Whether every byte has been read.
    pub fn at_end(&self) -> bool {
        self.pos == self.bytes.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    fn utf_error(input: &str) -> Option<String> {
        let bytes = hex(input);
        let e = DataInput::new(&bytes).read_utf_units().unwrap_err();
        assert!(e.cause.is_none());
        e.message
    }

    #[test]
    fn writes_modified_utf8() {
        let mut out = DataOutput::new();
        out.write_utf("\u{0}a\u{e9}\u{20ac}\u{1f600}").unwrap();
        assert_eq!(out.into_bytes(), hex("000e c080 61 c3a9 e282ac eda0bd edb880"));
        let mut out = DataOutput::new();
        out.write_int(7);
        assert!(out.write_utf(&"a".repeat(65536)).is_err());
        out.write_utf("z").unwrap();
        assert_eq!(out.into_bytes(), hex("00000007 0001 7a"));
    }

    #[test]
    fn the_length_limit_is_on_encoded_bytes() {
        let mut out = DataOutput::new();
        out.write_utf(&"a".repeat(65535)).unwrap();
        assert_eq!(&out.into_bytes()[..2], &[0xff, 0xff]);
        let e = DataOutput::new().write_utf(&"a".repeat(65536)).unwrap_err();
        assert_eq!(e.class, "UTFDataFormatException");
        assert_eq!(e.message.unwrap(), "encoded string (aaaaaaaa...aaaaaaaa) too long: 65536 bytes");
        let e = DataOutput::new().write_utf(&format!("0123456789{}", "\u{20ac}".repeat(30000))).unwrap_err();
        assert_eq!(e.message.unwrap(), format!("encoded string (01234567...{}) too long: 90010 bytes", "\u{20ac}".repeat(8)));
    }

    #[test]
    fn reads_what_it_writes() {
        let bytes = hex("0000000300046bc3a97900010203040506070809fffffffe");
        let mut input = DataInput::new(&bytes);
        assert_eq!(input.read_int().unwrap(), 3);
        assert_eq!(input.read_utf().unwrap(), "k\u{e9}y");
        assert_eq!(input.read_fully(10).unwrap(), &hex("00010203040506070809")[..]);
        assert_eq!(input.read_int().unwrap(), -2);
        assert_eq!(input.read(), None);
        assert_eq!(input.read(), None);
        // a raw 00, an overlong form and unpaired surrogates are accepted
        let bytes = hex("0006 00 c081 eda080");
        assert_eq!(DataInput::new(&bytes).read_utf_units().unwrap(), vec![0, 1, 0xd800]);
    }

    #[test]
    fn malformed_input_is_reported_as_the_jdk_reports_it() {
        assert_eq!(utf_error("0004 f09f9880").unwrap(), "malformed input around byte 0");
        assert_eq!(utf_error("0003 618062").unwrap(), "malformed input around byte 1");
        assert_eq!(utf_error("0004 c280 80 61").unwrap(), "malformed input around byte 2");
        assert_eq!(utf_error("0002 c241").unwrap(), "malformed input around byte 2");
        assert_eq!(utf_error("0003 e08041").unwrap(), "malformed input around byte 2");
        assert_eq!(utf_error("0003 61c241").unwrap(), "malformed input around byte 3");
        assert_eq!(utf_error("0008 e282ac 61 e282 41 62").unwrap(), "malformed input around byte 6");
        assert_eq!(utf_error("0003 c241c2").unwrap(), "malformed input around byte 2");
        for p in ["0001 c2", "0004 6162e0a0", "0003 61 e2 41", "0002 e241", "0001 c280"] {
            assert_eq!(utf_error(p).unwrap(), "malformed input: partial character at end", "{p}");
        }
        for p in ["", "00", "0001", "0005 616263", "ffff 61", "0005 f09f9880"] {
            let bytes = hex(p);
            let e = DataInput::new(&bytes).read_utf_units().unwrap_err();
            assert_eq!((e.class, e.message), ("EOFException", None), "{p}");
        }
    }

    #[test]
    fn reads_at_the_end_consume_what_is_there() {
        let bytes = hex("0102");
        let mut input = DataInput::new(&bytes);
        assert_eq!(input.read_int().unwrap_err(), JavaException::bare("EOFException"));
        assert!(input.at_end());
    }
}
