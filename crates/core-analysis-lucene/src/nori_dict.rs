// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/nori/src/java/org/apache/lucene/analysis/ko/POS.java
//   lucene/analysis/nori/src/java/org/apache/lucene/analysis/ko/dict/{TokenInfoDictionary,TokenInfoMorphData,UnknownDictionary,UnknownMorphData,ConnectionCosts,CharacterDefinition,DictionaryConstants,KoMorphData,UserDictionary,UserMorphData}.java
//   (data: lucene/analysis/nori/src/resources/org/apache/lucene/analysis/ko/dict/*.dat, from mecab-ko-dic-2.1.1-20180720)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

//! The nori module's dictionaries: the part-of-speech tags, the system
//! dictionary (mecab-ko-dic, as Lucene's build compiled it into its
//! `.dat` resources, read here in place), the unknown-word dictionary, the
//! connection costs, the character definition and user dictionaries.
//!
//! JVM artifacts: the singletons' holder classes (a OnceLock each) and the
//! user dictionary's FST, an index of its sorted entries (a binary search
//! over them finds the same entries, with the outputs the FST gives: their
//! ordinals).

use std::sync::OnceLock;

use cr_java_regex::Pattern;

use crate::morph::{CharacterDefinition, ConnectionCosts, Lexicon, MorphData, TargetMap, TokenInfoFst};

// DictionaryConstants
const DICT_HEADER: &str = "ko_dict";
const TARGETMAP_HEADER: &str = "ko_dict_map";
const POSDICT_HEADER: &str = "ko_dict_pos";
const CONN_COSTS_HEADER: &str = "ko_cc";
const CHARDEF_HEADER: &str = "ko_cd";
const VERSION: i32 = 1;

/// POS.Tag: (name, code, description), in declaration (ordinal) order.
const TAGS: [(&str, i32, &str); 48] = [
    ("EP", 100, "Pre-final ending"),
    ("EF", 101, "Sentence-closing ending"),
    ("EC", 102, "Connective ending"),
    ("ETN", 103, "Nominal transformative ending"),
    ("ETM", 104, "Adnominal form transformative ending"),
    ("IC", 110, "Interjection"),
    ("JKS", 120, "Subject case marker"),
    ("JKC", 121, "Complement case marker"),
    ("JKG", 122, "Adnominal case marker"),
    ("JKO", 123, "Object case marker"),
    ("JKB", 124, "Adverbial case marker"),
    ("JKV", 125, "Vocative case marker"),
    ("JKQ", 126, "Quotative case marker"),
    ("JX", 127, "Auxiliary postpositional particle"),
    ("JC", 128, "Conjunctive postpositional particle"),
    ("MAG", 130, "General Adverb"),
    ("MAJ", 131, "Conjunctive adverb"),
    ("MM", 140, "Modifier"),
    ("NNG", 150, "General Noun"),
    ("NNP", 151, "Proper Noun"),
    ("NNB", 152, "Dependent noun"),
    ("NNBC", 153, "Dependent noun"),
    ("NP", 154, "Pronoun"),
    ("NR", 155, "Numeral"),
    ("SF", 160, "Terminal punctuation"),
    ("SH", 161, "Chinese Characeter"),
    ("SL", 162, "Foreign language"),
    ("SN", 163, "Number"),
    ("SP", 164, "Space"),
    ("SSC", 165, "Closing brackets"),
    ("SSO", 166, "Opening brackets"),
    ("SC", 167, "Separator"),
    ("SY", 168, "Other symbol"),
    ("SE", 169, "Ellipsis"),
    ("VA", 170, "Adjective"),
    ("VCN", 171, "Negative designator"),
    ("VCP", 172, "Positive designator"),
    ("VV", 173, "Verb"),
    ("VX", 174, "Auxiliary Verb or Adjective"),
    ("XPN", 181, "Prefix"),
    ("XR", 182, "Root"),
    ("XSA", 183, "Adjective Suffix"),
    ("XSN", 184, "Noun Suffix"),
    ("XSV", 185, "Verb Suffix"),
    ("UNKNOWN", 999, "Unknown"),
    ("UNA", -1, "Unknown"),
    ("NA", -1, "Unknown"),
    ("VSV", -1, "Unknown"),
];

/// POS.Tag, by ordinal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Tag(u8);

impl Tag {
    pub const NNG: Tag = Tag(18);

    /// resolveTag(byte)
    pub fn of_ordinal(ordinal: u8) -> Tag {
        assert!((ordinal as usize) < TAGS.len(), "POS tag ordinal {ordinal} out of range");
        Tag(ordinal)
    }

    /// resolveTag(String): Tag.valueOf of the name in upper case.
    pub fn resolve(name: &str) -> Result<Tag, String> {
        let upper = name.to_uppercase();
        TAGS.iter()
            .position(|t| t.0 == upper)
            .map(|i| Tag(i as u8))
            .ok_or_else(|| format!("No enum constant org.apache.lucene.analysis.ko.POS.Tag.{upper}"))
    }

    pub fn name(self) -> &'static str {
        TAGS[self.0 as usize].0
    }

    pub fn code(self) -> i32 {
        TAGS[self.0 as usize].1
    }

    pub fn description(self) -> &'static str {
        TAGS[self.0 as usize].2
    }

    /// name(description), as PartOfSpeechAttributeImpl reflects a tag
    pub fn display(self) -> String {
        format!("{}({})", self.name(), self.description())
    }
}

/// POS.Type
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PosType {
    /// a simple morpheme
    Morpheme,
    /// a compound noun
    Compound,
    /// an inflected token
    Inflect,
    /// a pre-analysis token
    Preanalysis,
}

impl PosType {
    /// resolveType(byte)
    fn of_ordinal(ordinal: u8) -> PosType {
        match ordinal {
            0 => PosType::Morpheme,
            1 => PosType::Compound,
            2 => PosType::Inflect,
            _ => PosType::Preanalysis,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            PosType::Morpheme => "MORPHEME",
            PosType::Compound => "COMPOUND",
            PosType::Inflect => "INFLECT",
            PosType::Preanalysis => "PREANALYSIS",
        }
    }
}

/// KoMorphData.Morpheme
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Morpheme {
    pub pos_tag: Tag,
    pub surface_form: String,
}

/// KoMorphData: the part-of-speech data of a dictionary's words.
pub trait KoMorphData: MorphData {
    fn pos_type(&self, word_id: i32) -> PosType;
    fn left_pos(&self, word_id: i32) -> Tag;
    fn right_pos(&self, word_id: i32) -> Tag;
    fn reading(&self, word_id: i32) -> Option<String>;
    /// The word's morphemes, `surface` its surface form.
    fn morphemes(&self, word_id: i32, surface: &[u16]) -> Option<Vec<Morpheme>>;
}

// TokenInfoMorphData flags
const HAS_SINGLE_POS: i16 = 1;
const HAS_READING: i16 = 2;

/// TokenInfoMorphData (and UnknownMorphData, `unknown`): words in a
/// big-endian buffer, at their word id's byte offset.
#[derive(Debug)]
pub struct TokenInfoMorphData {
    buffer: &'static [u8],
    pos_dict: Vec<Tag>,
    unknown: bool,
}

impl TokenInfoMorphData {
    fn read(buffer: &'static [u8], pos_resource: &[u8], unknown: bool) -> Result<TokenInfoMorphData, String> {
        use core_codec_lucene::input::ByteSliceInput;
        let mut input = ByteSliceInput::new(pos_resource);
        core_codec_lucene::codec_util::check_header(&mut input, POSDICT_HEADER, VERSION, VERSION).map_err(|e| e.to_string())?;
        let size = input.read_vint().map_err(|e| e.to_string())? as usize;
        let mut pos_dict = Vec::with_capacity(size);
        for _ in 0..size {
            let b = input.read_u8().map_err(|e| e.to_string())?;
            if b as usize >= TAGS.len() {
                return Err(format!("POS tag ordinal {b} out of range"));
            }
            pos_dict.push(Tag(b));
        }
        Ok(TokenInfoMorphData { buffer, pos_dict, unknown })
    }

    /// ByteBuffer.getShort: big-endian
    fn short(&self, offset: usize) -> i16 {
        i16::from_be_bytes([self.buffer[offset], self.buffer[offset + 1]])
    }

    /// ByteBuffer.get: a signed byte
    fn byte(&self, offset: usize) -> i8 {
        self.buffer[offset] as i8
    }

    fn read_string(&self, offset: usize) -> String {
        let len = self.byte(offset).max(0) as usize;
        let text: Vec<u16> = (0..len).map(|i| self.short(offset + 1 + (i << 1)) as u16).collect();
        String::from_utf16_lossy(&text)
    }

    fn has_single_pos(&self, word_id: i32) -> bool {
        self.short(word_id as usize + 2) & HAS_SINGLE_POS != 0
    }

    fn has_reading_data(&self, word_id: i32) -> bool {
        self.short(word_id as usize + 2) & HAS_READING != 0
    }
}

impl MorphData for TokenInfoMorphData {
    fn left_id(&self, word_id: i32) -> i32 {
        // getShort(morphId) >>> 2, the short widened to an int first
        ((self.short(word_id as usize) as i32 as u32) >> 2) as i32
    }

    fn right_id(&self, word_id: i32) -> i32 {
        ((self.short(word_id as usize + 2) as i32 as u32) >> 2) as i32
    }

    fn word_cost(&self, word_id: i32) -> i32 {
        self.short(word_id as usize + 4) as i32
    }
}

impl KoMorphData for TokenInfoMorphData {
    fn pos_type(&self, word_id: i32) -> PosType {
        PosType::of_ordinal((self.short(word_id as usize) & 3) as u8)
    }

    fn left_pos(&self, word_id: i32) -> Tag {
        self.pos_dict[self.left_id(word_id) as usize]
    }

    fn right_pos(&self, word_id: i32) -> Tag {
        let t = self.pos_type(word_id);
        if t == PosType::Morpheme || t == PosType::Compound || self.has_single_pos(word_id) {
            self.left_pos(word_id)
        } else {
            Tag::of_ordinal(self.byte(word_id as usize + 6) as u8)
        }
    }

    fn reading(&self, word_id: i32) -> Option<String> {
        if self.unknown || !self.has_reading_data(word_id) {
            return None;
        }
        Some(self.read_string(word_id as usize + 6))
    }

    fn morphemes(&self, word_id: i32, surface: &[u16]) -> Option<Vec<Morpheme>> {
        if self.unknown {
            return None;
        }
        let pos_type = self.pos_type(word_id);
        if pos_type == PosType::Morpheme {
            return None;
        }
        let mut offset = word_id as usize + 6;
        let single_pos = self.has_single_pos(word_id);
        if !single_pos {
            // skip the right POS
            offset += 1;
        }
        let length = self.byte(offset);
        offset += 1;
        if length <= 0 {
            return None;
        }
        let left_pos = self.left_pos(word_id);
        let mut surface_offset = 0usize;
        let mut morphemes = Vec::with_capacity(length as usize);
        for _ in 0..length {
            let tag = if single_pos {
                left_pos
            } else {
                let t = Tag::of_ordinal(self.byte(offset) as u8);
                offset += 1;
                t
            };
            let form = if pos_type == PosType::Inflect {
                let form = self.read_string(offset);
                offset += self.byte(offset).max(0) as usize * 2 + 1;
                form
            } else {
                let form_len = self.byte(offset).max(0) as usize;
                offset += 1;
                let end = (surface_offset + form_len).min(surface.len());
                let form = String::from_utf16_lossy(&surface[surface_offset.min(end)..end]);
                surface_offset += form_len;
                form
            };
            morphemes.push(Morpheme { pos_tag: tag, surface_form: form });
        }
        Some(morphemes)
    }
}

/// TokenInfoDictionary: the system dictionary.
#[derive(Debug)]
pub struct TokenInfoDictionary {
    pub fst: TokenInfoFst,
    pub target_map: TargetMap,
    pub morph: TokenInfoMorphData,
}

/// UnknownDictionary: the unknown words' data, by character class.
#[derive(Debug)]
pub struct UnknownDictionary {
    pub target_map: TargetMap,
    pub morph: TokenInfoMorphData,
}

static TOKEN_INFO_FST: &[u8] = include_bytes!("../data/nori/TokenInfoDictionary_fst.dat");
static TOKEN_INFO_BUFFER: &[u8] = include_bytes!("../data/nori/TokenInfoDictionary_buffer.dat");
static TOKEN_INFO_TARGET_MAP: &[u8] = include_bytes!("../data/nori/TokenInfoDictionary_targetMap.dat");
static TOKEN_INFO_POS_DICT: &[u8] = include_bytes!("../data/nori/TokenInfoDictionary_posDict.dat");
static UNKNOWN_BUFFER: &[u8] = include_bytes!("../data/nori/UnknownDictionary_buffer.dat");
static UNKNOWN_TARGET_MAP: &[u8] = include_bytes!("../data/nori/UnknownDictionary_targetMap.dat");
static UNKNOWN_POS_DICT: &[u8] = include_bytes!("../data/nori/UnknownDictionary_posDict.dat");
static CONNECTION_COSTS: &[u8] = include_bytes!("../data/nori/ConnectionCosts.dat");
static CHARACTER_DEFINITION: &[u8] = include_bytes!("../data/nori/CharacterDefinition.dat");

/// TokenInfoDictionary.getInstance
pub fn token_info_dictionary() -> &'static TokenInfoDictionary {
    static D: OnceLock<TokenInfoDictionary> = OnceLock::new();
    D.get_or_init(|| {
        let load = || -> Result<TokenInfoDictionary, String> {
            let target_map = TargetMap::read(TOKEN_INFO_TARGET_MAP, TARGETMAP_HEADER, VERSION)?;
            let buffer = crate::morph::read_dict_buffer(TOKEN_INFO_BUFFER, DICT_HEADER, VERSION)?;
            let morph = TokenInfoMorphData::read(buffer, TOKEN_INFO_POS_DICT, false)?;
            let fst = TokenInfoFst::read(TOKEN_INFO_FST)?;
            Ok(TokenInfoDictionary { fst, target_map, morph })
        };
        load().unwrap_or_else(|e| panic!("Cannot load TokenInfoDictionary: {e}"))
    })
}

/// UnknownDictionary.getInstance
pub fn unknown_dictionary() -> &'static UnknownDictionary {
    static D: OnceLock<UnknownDictionary> = OnceLock::new();
    D.get_or_init(|| {
        let load = || -> Result<UnknownDictionary, String> {
            let target_map = TargetMap::read(UNKNOWN_TARGET_MAP, TARGETMAP_HEADER, VERSION)?;
            let buffer = crate::morph::read_dict_buffer(UNKNOWN_BUFFER, DICT_HEADER, VERSION)?;
            let morph = TokenInfoMorphData::read(buffer, UNKNOWN_POS_DICT, true)?;
            Ok(UnknownDictionary { target_map, morph })
        };
        load().unwrap_or_else(|e| panic!("Cannot load UnknownDictionary: {e}"))
    })
}

/// ConnectionCosts.getInstance
pub fn connection_costs() -> &'static ConnectionCosts {
    static C: OnceLock<ConnectionCosts> = OnceLock::new();
    C.get_or_init(|| {
        ConnectionCosts::read(CONNECTION_COSTS, CONN_COSTS_HEADER, VERSION)
            .unwrap_or_else(|e| panic!("Cannot load ConnectionCosts: {e}"))
    })
}

// CharacterDefinition.CharacterClass ordinals
pub const NGRAM: u8 = 0;
pub const HANGUL: u8 = 11;
const CLASS_COUNT: usize = 14;

/// CharacterDefinition.getInstance
pub fn character_definition() -> &'static CharacterDefinition {
    static C: OnceLock<CharacterDefinition> = OnceLock::new();
    C.get_or_init(|| {
        CharacterDefinition::read(CHARACTER_DEFINITION, CHARDEF_HEADER, VERSION, CLASS_COUNT)
            .unwrap_or_else(|e| panic!("Cannot load CharacterDefinition: {e}"))
    })
}

/// CharacterDefinition.hasCoda: a Hangul syllable with a final consonant.
fn has_coda(ch: u16) -> bool {
    (ch as i32 - 0xAC00) % 0x001C != 0
}

// UserDictionary
/// NNG right
const RIGHT_ID: i16 = 3533;
/// NNG right, Hangul with a coda on the last char
const RIGHT_ID_T: i16 = 3535;
/// NNG right, Hangul without a coda on the last char
const RIGHT_ID_F: i16 = 3534;
// UserMorphData
const WORD_COST: i32 = -100000;
/// NNG left
const LEFT_ID: i32 = 1781;

/// UserDictionary: user words, simple nouns or compounds with their
/// segmentation.
#[derive(Debug, PartialEq, Eq)]
pub struct UserDictionary {
    /// the distinct surface forms, sorted, in UTF-16; a word's id (its FST
    /// output) is its index
    tokens: Vec<Vec<u16>>,
    /// by word id: the lengths of a compound's parts
    segmentations: Vec<Option<Vec<usize>>>,
    right_ids: Vec<i16>,
}

/// BufferedReader.readLine: lines ended by \n, \r or \r\n.
fn read_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let bytes = text.as_bytes();
    let (mut start, mut i) = (0, 0);
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                lines.push(&text[start..i]);
                i += 1;
                start = i;
            }
            b'\r' => {
                lines.push(&text[start..i]);
                i += if bytes.get(i + 1) == Some(&b'\n') { 2 } else { 1 };
                start = i;
            }
            _ => i += 1,
        }
    }
    if start < bytes.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// String.trim: the chars up to U+0020 off both ends.
fn java_trim_is_empty(s: &[u16]) -> bool {
    s.iter().all(|&c| c <= 0x20)
}

impl UserDictionary {
    /// UserDictionary.open: none when the text has no entries.
    pub fn open(text: &str) -> Result<Option<UserDictionary>, String> {
        let comment = Pattern::compile("#.*$", 0).expect("a valid pattern");
        let mut entries: Vec<Vec<u16>> = Vec::new();
        for line in read_lines(text) {
            // remove comments
            let line: Vec<u16> = comment
                .matcher(line.encode_utf16().collect(), None)
                .replace_all("")
                .map_err(|e| format!("{e:?}"))?;
            // skip empty lines and comment lines
            if java_trim_is_empty(&line) {
                continue;
            }
            entries.push(line);
        }
        if entries.is_empty() {
            return Ok(None);
        }
        UserDictionary::new(entries).map(Some)
    }

    fn new(entries: Vec<Vec<u16>>) -> Result<UserDictionary, String> {
        let chardef = character_definition();
        let ws = Pattern::compile("\\s+", 0).expect("a valid pattern");
        let split = |e: &[u16]| -> Result<Vec<Vec<u16>>, String> { ws.split(e, 0, None).map_err(|e| format!("{e:?}")) };
        let mut keyed = Vec::with_capacity(entries.len());
        for e in entries {
            let splits = split(&e)?;
            keyed.push((splits, e));
        }
        // a stable sort on the first split
        keyed.sort_by(|a, b| a.0.first().map(Vec::as_slice).unwrap_or(&[]).cmp(b.0.first().map(Vec::as_slice).unwrap_or(&[])));
        let mut tokens: Vec<Vec<u16>> = Vec::new();
        let mut segmentations = Vec::new();
        let mut right_ids = Vec::new();
        for (splits, entry) in keyed {
            let Some(token) = splits.first() else {
                return Err("Index 0 out of bounds for length 0".into());
            };
            if tokens.last() == Some(token) {
                continue;
            }
            let last_char = *entry.last().expect("a non-empty entry");
            right_ids.push(if chardef.class(last_char) == HANGUL {
                if has_coda(last_char) {
                    RIGHT_ID_T
                } else {
                    RIGHT_ID_F
                }
            } else {
                RIGHT_ID
            });
            if splits.len() == 1 {
                segmentations.push(None);
            } else {
                let lengths: Vec<usize> = splits[1..].iter().map(Vec::len).collect();
                let offset: usize = lengths.iter().sum();
                if offset > token.len() {
                    return Err(format!(
                        "Illegal user dictionary entry {} - the segmentation is bigger than the surface form ({})",
                        String::from_utf16_lossy(&entry),
                        String::from_utf16_lossy(token)
                    ));
                }
                segmentations.push(Some(lengths));
            }
            tokens.push(token.clone());
        }
        Ok(UserDictionary { tokens, segmentations, right_ids })
    }

    /// lookup(chars, off, len): the word ids of the entries found from
    /// each position of the text.
    pub fn lookup(&self, text: &[u16]) -> Vec<i32> {
        let mut result = Vec::new();
        let mut matches = Vec::new();
        for start in 0..text.len() {
            matches.clear();
            self.prefix_matches(text, start, &mut matches);
            result.extend(matches.iter().map(|&(_, id)| id));
        }
        result
    }
}

impl Lexicon for UserDictionary {
    fn prefix_matches(&self, text: &[u16], start: usize, out: &mut Vec<(usize, i32)>) {
        // the entries sharing the prefix walked so far: a range of the
        // sorted tokens
        let (mut lo, mut hi) = (0usize, self.tokens.len());
        for (k, &ch) in text.iter().enumerate().skip(start).map(|(i, c)| (i - start, c)) {
            let key = |t: &Vec<u16>| t.get(k).copied();
            let range = &self.tokens[lo..hi];
            let new_lo = lo + range.partition_point(|t| key(t) < Some(ch));
            let new_hi = lo + range.partition_point(|t| key(t) <= Some(ch));
            if new_lo == new_hi {
                break;
            }
            lo = new_lo;
            hi = new_hi;
            if self.tokens[lo].len() == k + 1 {
                out.push((start + k + 1, lo as i32));
            }
        }
    }
}

impl MorphData for UserDictionary {
    fn left_id(&self, _word_id: i32) -> i32 {
        LEFT_ID
    }

    fn right_id(&self, word_id: i32) -> i32 {
        self.right_ids[word_id as usize] as i32
    }

    fn word_cost(&self, _word_id: i32) -> i32 {
        WORD_COST
    }
}

impl KoMorphData for UserDictionary {
    fn pos_type(&self, word_id: i32) -> PosType {
        if self.segmentations[word_id as usize].is_none() {
            PosType::Morpheme
        } else {
            PosType::Compound
        }
    }

    fn left_pos(&self, _word_id: i32) -> Tag {
        Tag::NNG
    }

    fn right_pos(&self, _word_id: i32) -> Tag {
        Tag::NNG
    }

    fn reading(&self, _word_id: i32) -> Option<String> {
        None
    }

    fn morphemes(&self, word_id: i32, surface: &[u16]) -> Option<Vec<Morpheme>> {
        let segs = self.segmentations[word_id as usize].as_ref()?;
        let mut offset = 0usize;
        Some(
            segs.iter()
                .map(|&len| {
                    let end = (offset + len).min(surface.len());
                    let m = Morpheme { pos_tag: Tag::NNG, surface_form: String::from_utf16_lossy(&surface[offset.min(end)..end]) };
                    offset += len;
                    m
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_resolve() {
        assert_eq!(Tag::resolve("nng").unwrap(), Tag::NNG);
        assert_eq!(Tag::NNG.display(), "NNG(General Noun)");
        assert_eq!(Tag::resolve("xx").unwrap_err(), "No enum constant org.apache.lucene.analysis.ko.POS.Tag.XX");
        assert_eq!(Tag::of_ordinal(47).name(), "VSV");
    }

    #[test]
    fn user_dictionary_entries() {
        let d = UserDictionary::open("# comment\nc++\n세종시 세종 시\n세종\n세종 # again\n").unwrap().unwrap();
        // sorted, deduplicated: c++, 세종, 세종시
        assert_eq!(d.tokens.len(), 3);
        let text: Vec<u16> = "세종시".encode_utf16().collect();
        let mut out = Vec::new();
        d.prefix_matches(&text, 0, &mut out);
        assert_eq!(out, vec![(2, 1), (3, 2)]);
        assert_eq!(d.pos_type(2), PosType::Compound);
        let m = d.morphemes(2, &text).unwrap();
        assert_eq!(m.iter().map(|m| m.surface_form.as_str()).collect::<Vec<_>>(), ["세종", "시"]);
        let err = UserDictionary::open("세종 세종시").unwrap_err();
        assert_eq!(err, "Illegal user dictionary entry 세종 세종시 - the segmentation is bigger than the surface form (세종)");
        assert!(UserDictionary::open("# only\n\n").unwrap().is_none());
    }

    #[test]
    fn dictionaries_load() {
        let d = token_info_dictionary();
        let text: Vec<u16> = "나무".encode_utf16().collect();
        let mut out = Vec::new();
        d.fst.prefix_matches(&text, 0, &mut out);
        assert!(out.iter().any(|&(end, _)| end == 2), "{out:?}");
        let (_, output) = *out.iter().find(|&&(end, _)| end == 2).unwrap();
        let ids = d.target_map.word_ids(output);
        assert!(ids.iter().any(|&id| d.morph.left_pos(id) == Tag::NNG));
        assert_eq!(character_definition().class('가' as u16), HANGUL);
        let costs = connection_costs();
        let _ = costs.get(0, 0);
        assert!(!unknown_dictionary().target_map.word_ids(HANGUL as i32).is_empty());
    }
}
