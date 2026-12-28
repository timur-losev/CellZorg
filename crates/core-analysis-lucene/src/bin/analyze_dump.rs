// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (via core-analysis-lucene)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Prints analyzer token streams in the format of the Java oracle
// test-oracles/AnalyzeDump.java, for differential testing.
//
// Usage: analyze-dump <file of NUL-separated values> [maxTokenLength]
//        analyze-dump --analyzer <keyword|whitespace|simple|stop> <file>
//        analyze-dump --analyzer <smartcn|smartcn_tokenizer> <file>
//        analyze-dump --analyzer <nori|nori_tokenizer|nori_mixed|nori_none|nori_punct|
//          nori_unigrams|nori_user|nori_number|nori_mixed_number|nori_graph> <file>
//          (each token's line adds its position length and its
//          posType|leftPOS|rightPOS|morphemes|reading attributes)
//        analyze-dump --lower

use std::io::{BufWriter, Write};

use core_analysis_lucene::standard::{java_to_lower, standard_analyze, DEFAULT_MAX_TOKEN_LENGTH};
use core_analysis_lucene::chain::{Chain, CharArraySet, TokenFilter, Tokenizer};
use core_analysis_lucene::Analyzer;

fn esc(s: &str) -> String {
    let mut b = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => b.push_str("\\\\"),
            '\t' => b.push_str("\\t"),
            '\n' => b.push_str("\\n"),
            '\r' => b.push_str("\\r"),
            c if (c as u32) < 0x20 => b.push_str(&format!("\\u{:04x}", c as u32)),
            c => b.push(c),
        }
    }
    b
}

/// The user dictionary of the nori_user analyzer (as the Java oracle's).
const NORI_USER_DICT: &str = "c++\nC샤프\n세종\n세종시 세종 시\n대한민국날씨\n대한민국날씨 대한 민국 날씨\n";

/// The nori analyzers the Java oracle builds by the same names.
fn nori(mode: &str) -> Analyzer {
    use core_analysis_lucene::nori::{default_stop_tags, DecompoundMode, KoreanTokenizerConfig};
    use std::sync::Arc;
    let tokenizer = |mode_: DecompoundMode, user: bool, unigrams: bool, discard: bool| {
        Tokenizer::Korean(Arc::new(KoreanTokenizerConfig {
            user_dictionary: user.then(|| {
                Arc::new(core_analysis_lucene::nori_dict::UserDictionary::open(NORI_USER_DICT).unwrap().unwrap())
            }),
            mode: mode_,
            output_unknown_unigrams: unigrams,
            discard_punctuation: discard,
        }))
    };
    let (tok, filters) = match mode {
        // KoreanAnalyzer(): the default stop tags, the reading form, lower case
        "nori" => (
            tokenizer(DecompoundMode::Discard, false, false, true),
            vec![
                TokenFilter::KoreanPartOfSpeechStop { stop_tags: Arc::new(default_stop_tags()) },
                TokenFilter::KoreanReadingForm,
                TokenFilter::LowerCase,
            ],
        ),
        "nori_tokenizer" => (tokenizer(DecompoundMode::Discard, false, false, true), vec![]),
        "nori_mixed" => (tokenizer(DecompoundMode::Mixed, false, false, true), vec![]),
        "nori_none" => (tokenizer(DecompoundMode::None, false, false, true), vec![]),
        "nori_punct" => (tokenizer(DecompoundMode::Discard, false, false, false), vec![]),
        "nori_unigrams" => (tokenizer(DecompoundMode::Discard, false, true, true), vec![]),
        "nori_user" => (tokenizer(DecompoundMode::Discard, true, false, true), vec![]),
        "nori_number" | "nori_mixed_number" => (
            tokenizer(if mode == "nori_number" { DecompoundMode::Discard } else { DecompoundMode::Mixed }, false, false, false),
            vec![
                TokenFilter::KoreanPartOfSpeechStop {
                    stop_tags: Arc::new([core_analysis_lucene::nori_dict::Tag::resolve("SP").unwrap()].into_iter().collect()),
                },
                TokenFilter::KoreanNumber,
            ],
        ),
        "nori_graph" => (
            tokenizer(DecompoundMode::Mixed, false, false, true),
            vec![TokenFilter::KoreanPartOfSpeechStop { stop_tags: Arc::new(default_stop_tags()) }, TokenFilter::KoreanReadingForm],
        ),
        other => panic!("unknown analyzer {other:?}"),
    };
    Analyzer::Chain(Arc::new(Chain::new(tok, filters)))
}

/// A nori token's position length and attributes, as the Java oracle
/// prints them.
fn nori_attributes(t: &core_analysis_lucene::standard::Token) -> String {
    let null = || "null".to_string();
    match t.morph.as_deref() {
        Some(core_analysis_lucene::morph::MorphAttributes::Korean(a)) => format!(
            "\t{}\t{}|{}|{}|{}|{}",
            t.position_length,
            a.pos_type.name(),
            a.left_pos.display(),
            a.right_pos.display(),
            a.display_morphemes().unwrap_or_else(null),
            a.reading.clone().unwrap_or_else(null)
        ),
        None => format!("\t{}\tnull|null|null|null|null", t.position_length),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let Some(arg) = args.get(1) else {
        eprintln!("usage: analyze-dump <file> [maxTokenLength] | --lower");
        std::process::exit(2);
    };
    let stdout = std::io::stdout();
    let mut out = BufWriter::with_capacity(1 << 16, stdout.lock());
    if arg == "--lower" {
        for c in (0u32..=0x10FFFF).filter_map(char::from_u32) {
            let l = java_to_lower(c);
            if l != c {
                writeln!(out, "{:x} {:x}", c as u32, l as u32).unwrap();
            }
        }
        return;
    }
    let (file, analyzer) = if arg == "--analyzer" {
        let analyzer = match args.get(2).map(String::as_str) {
            Some("keyword") => Analyzer::Keyword,
            Some("whitespace") => Analyzer::Whitespace,
            Some("simple") => Analyzer::Simple,
            Some("stop") => Analyzer::Stop,
            // SmartChineseAnalyzer(): HMMChineseTokenizer, PorterStemFilter,
            // StopFilter of the default set
            Some("smartcn") => Analyzer::Chain(std::sync::Arc::new(Chain::new(
                Tokenizer::SmartChinese,
                vec![
                    TokenFilter::PorterStem,
                    TokenFilter::Stop {
                        stop_words: std::sync::Arc::new(CharArraySet::new(
                            core_analysis_lucene::smartcn::default_stop_words().iter().copied(),
                            false,
                        )),
                    },
                ],
            ))),
            Some("smartcn_tokenizer") => Analyzer::Chain(std::sync::Arc::new(Chain::new(Tokenizer::SmartChinese, Vec::new()))),
            Some(mode) if mode.starts_with("nori") => nori(mode),
            other => panic!("unknown analyzer {other:?}"),
        };
        (args.get(3).expect("file"), Some(analyzer))
    } else {
        (arg, None)
    };
    let max_len = match analyzer {
        None => args.get(2).map(|s| s.parse().expect("maxTokenLength")).unwrap_or(DEFAULT_MAX_TOKEN_LENGTH),
        Some(_) => DEFAULT_MAX_TOKEN_LENGTH,
    };
    let all = std::fs::read_to_string(file).expect("read input (UTF-8)");
    for (i, doc) in all.split('\u{0}').enumerate() {
        writeln!(out, "#{i}").unwrap();
        let a = match &analyzer {
            Some(an) => an.analyze(doc),
            None => standard_analyze(doc, max_len, &|_| false).expect("analyze"),
        };
        let nori_mode = arg == "--analyzer" && args[2].starts_with("nori");
        for t in &a.tokens {
            let extra = if nori_mode { esc(&nori_attributes(t)) } else { String::new() };
            writeln!(
                out,
                "{}\t{}\t{}\t{}\t{}{extra}",
                esc(&t.term),
                t.start_offset,
                t.end_offset,
                t.position_increment,
                t.token_type.as_str()
            )
            .unwrap();
        }
        writeln!(out, "end\t{}\t{}", a.final_offset, a.final_position_increment).unwrap();
    }
}
