// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/ (the stem filters of the stemmers below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Lucene's algorithmic stemmers (other than Snowball's and Porter's), one
// module per Java package. Each module's `stem` takes a term's UTF-16
// units and gives its stem, as the Java stemmer edits its term buffer.

pub mod arabic;
pub mod bengali;
pub mod brazilian;
pub mod bulgarian;
pub mod czech;
pub mod english;
pub mod finnish;
pub mod french;
pub mod galician;
pub mod german;
pub mod greek;
pub mod hindi;
pub mod hungarian;
pub mod indonesian;
pub mod italian;
pub mod kstem;
pub mod latvian;
pub mod norwegian;
pub mod persian;
pub mod portuguese;
pub mod russian;
pub mod sorani;
pub mod spanish;
pub mod swedish;
pub mod util;

/// One of Lucene's stem filters over these stemmers: each stems the terms
/// that are not keywords (and German's also lower-cases them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stemmer {
    /// ArabicStemFilter
    Arabic,
    /// BengaliStemFilter
    Bengali,
    /// BrazilianStemFilter
    Brazilian,
    /// BulgarianStemFilter
    Bulgarian,
    /// CzechStemFilter
    Czech,
    /// EnglishMinimalStemFilter
    EnglishMinimal,
    /// FinnishLightStemFilter
    FinnishLight,
    /// FrenchLightStemFilter
    FrenchLight,
    /// FrenchMinimalStemFilter
    FrenchMinimal,
    /// GalicianStemFilter
    Galician,
    /// GalicianMinimalStemFilter
    GalicianMinimal,
    /// GermanStemFilter (GermanStemmer)
    German,
    /// GermanLightStemFilter
    GermanLight,
    /// GermanMinimalStemFilter
    GermanMinimal,
    /// GreekStemFilter
    Greek,
    /// HindiStemFilter
    Hindi,
    /// HungarianLightStemFilter
    HungarianLight,
    /// KStemFilter
    KStem,
    /// IndonesianStemFilter(input, stemDerivational)
    Indonesian { stem_derivational: bool },
    /// ItalianLightStemFilter
    ItalianLight,
    /// LatvianStemFilter
    Latvian,
    /// NorwegianLightStemFilter(input, flags)
    NorwegianLight { flags: u8 },
    /// NorwegianMinimalStemFilter(input, flags)
    NorwegianMinimal { flags: u8 },
    /// PersianStemFilter
    Persian,
    /// PortugueseLightStemFilter
    PortugueseLight,
    /// PortugueseMinimalStemFilter
    PortugueseMinimal,
    /// PortugueseStemFilter (RSLP)
    PortugueseRslp,
    /// RussianLightStemFilter
    RussianLight,
    /// SoraniStemFilter
    Sorani,
    /// SpanishLightStemFilter
    SpanishLight,
    /// SpanishMinimalStemFilter
    SpanishMinimal,
    /// SpanishPluralStemFilter
    SpanishPlural,
    /// SwedishLightStemFilter
    SwedishLight,
    /// SwedishMinimalStemFilter
    SwedishMinimal,
}

impl Stemmer {
    /// The stem of a term's UTF-16 units, left in place.
    pub fn stem(self, t: &mut Vec<u16>) {
        match self {
            Stemmer::Arabic => arabic::stem(t),
            Stemmer::Bengali => bengali::stem(t),
            Stemmer::Brazilian => brazilian::stem_filter(t, false),
            Stemmer::Bulgarian => bulgarian::stem(t),
            Stemmer::Czech => czech::stem(t),
            Stemmer::EnglishMinimal => english::minimal(t),
            Stemmer::FinnishLight => finnish::light(t),
            Stemmer::FrenchLight => french::light(t),
            Stemmer::FrenchMinimal => french::minimal(t),
            Stemmer::Galician => galician::stem(t),
            Stemmer::GalicianMinimal => galician::minimal(t),
            Stemmer::German => german::stem(t),
            Stemmer::GermanLight => german::light(t),
            Stemmer::GermanMinimal => german::minimal(t),
            Stemmer::Greek => greek::stem(t),
            Stemmer::Hindi => hindi::stem(t),
            Stemmer::HungarianLight => hungarian::light(t),
            Stemmer::KStem => kstem::stem_filter(t, false),
            Stemmer::Indonesian { stem_derivational } => indonesian::stem(t, stem_derivational),
            Stemmer::ItalianLight => italian::light(t),
            Stemmer::Latvian => latvian::stem(t),
            Stemmer::NorwegianLight { flags } => norwegian::light(t, flags),
            Stemmer::NorwegianMinimal { flags } => norwegian::minimal(t, flags),
            Stemmer::Persian => persian::stem(t),
            Stemmer::PortugueseLight => portuguese::light(t),
            Stemmer::PortugueseMinimal => portuguese::minimal(t),
            Stemmer::PortugueseRslp => portuguese::rslp(t),
            Stemmer::RussianLight => russian::light(t),
            Stemmer::Sorani => sorani::stem(t),
            Stemmer::SpanishLight => spanish::light(t),
            Stemmer::SpanishMinimal => spanish::minimal(t),
            Stemmer::SpanishPlural => spanish::plural(t),
            Stemmer::SwedishLight => swedish::light(t),
            Stemmer::SwedishMinimal => swedish::minimal(t),
        }
    }
}

/// The stem filter: every term but a keyword stemmed.
pub fn stem_filter(mut input: crate::standard::Analyzed, stemmer: Stemmer) -> crate::standard::Analyzed {
    for t in &mut input.tokens {
        if !t.keyword {
            let mut units: Vec<u16> = t.term.encode_utf16().collect();
            stemmer.stem(&mut units);
            t.term = String::from_utf16_lossy(&units);
        }
    }
    input
}
