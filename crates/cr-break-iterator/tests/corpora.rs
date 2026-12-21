// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-break-iterator/sentence.md §10, word.md §9
// No Elastic source code consulted. No JDK source code consulted.

//! The iterators against the JDK outputs the specs record under
//! specs/jdk-break-iterator/probes/: every line of every corpus.

use cr_break_iterator::{BreakIter, Rules, SentenceInstance, WordInstance, DONE};
use std::path::PathBuf;

fn probe(name: &str) -> String {
    let path: PathBuf = [env!("CARGO_MANIFEST_DIR"), "../../specs/jdk-break-iterator/probes", name].iter().collect();
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())).replace("\r\n", "\n")
}

/// The representative of a class letter (BMP, or supplementary).
fn sentence_rep(letter: char, supplementary: bool) -> u32 {
    match (letter, supplementary) {
        ('L', true) => 0x1D41A,
        ('U', true) => 0x1D400,
        ('N', true) => 0x1D7CE,
        ('E', true) => 0x1D167,
        ('O', true) => 0x1F600,
        ('S', _) => 0x20,
        ('P', _) => 0x2029,
        ('T', _) => '!' as u32,
        ('D', _) => 0x964,
        ('A', _) => '.' as u32,
        ('Q', _) => '"' as u32,
        ('C', _) => ')' as u32,
        ('E', _) => 0x301,
        ('L', _) => 'a' as u32,
        ('N', _) => '1' as u32,
        ('U', _) => 'B' as u32,
        ('O', _) => '-' as u32,
        ('F', _) => 0xFFFF,
        ('o', _) => '(' as u32,
        ('n', _) => ',' as u32,
        other => panic!("no sentence representative for {other:?}"),
    }
}

fn word_rep(letter: char, supplementary: bool) -> u32 {
    match (letter, supplementary) {
        ('L', true) => 0x1D41A,
        ('N', true) => 0x1D7CE,
        ('E', true) => 0x1D167,
        ('O', true) => 0x1F600,
        ('X', true) => 0xE0041,
        ('c', true) => 0xE0001,
        ('S', _) => 0x20,
        ('F', _) => 0xA,
        ('V', _) => 0x2029,
        ('R', _) => 0xD,
        ('O', _) => '*' as u32,
        ('Q', _) => '"' as u32,
        ('y', _) => '$' as u32,
        ('p', _) => '%' as u32,
        ('H', _) => '\'' as u32,
        ('M', _) => ',' as u32,
        ('J', _) => '-' as u32,
        ('D', _) => '.' as u32,
        ('N', _) => '1' as u32,
        ('L', _) => 'a' as u32,
        ('W', _) => '_' as u32,
        ('B', _) => 0xAD,
        ('E', _) => 0x301,
        ('G', _) => 0x2010,
        ('X', _) => 0x200B,
        ('I', _) => 0x66B,
        ('T', _) => 0x964,
        ('C', _) => 0x4E00,
        ('A', _) => 0x3042,
        ('K', _) => 0x30A2,
        ('U', _) => 0x3099,
        ('P', _) => 0x30FC,
        ('c', _) => 0x1,
        ('Z', _) => 0xFFFF,
        other => panic!("no word representative for {other:?}"),
    }
}

/// The UTF-16 text of a class string, the letters at `supplementary`
/// rendered by supplementary members.
fn render(letters: &str, supplementary: &[usize], rep: fn(char, bool) -> u32) -> Vec<u16> {
    let mut out = Vec::new();
    for (i, l) in letters.chars().enumerate() {
        let cp = rep(l, supplementary.contains(&i));
        let ch = char::from_u32(cp).expect("a scalar value");
        let mut buf = [0u16; 2];
        out.extend_from_slice(ch.encode_utf16(&mut buf));
    }
    out
}

fn nums(list: &str) -> Vec<i32> {
    list.trim_matches(|c| c == '[' || c == ']')
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().unwrap_or_else(|_| panic!("number: {s:?}")))
        .collect()
}

fn forward<R: Rules>(it: &mut BreakIter<R>) -> Vec<i32> {
    let mut out = vec![it.first()];
    loop {
        let b = it.next();
        if b == DONE {
            return out;
        }
        out.push(b);
    }
}

fn reverse<R: Rules>(it: &mut BreakIter<R>) -> Vec<i32> {
    let mut out = vec![it.last()];
    loop {
        let b = it.previous();
        if b == DONE {
            out.sort_unstable();
            return out;
        }
        out.push(b);
    }
}

/// Mismatches, with the first few shown.
#[derive(Default)]
struct Tally {
    checked: usize,
    bad: Vec<String>,
}

impl Tally {
    fn check<T: PartialEq + std::fmt::Debug>(&mut self, what: impl Fn() -> String, got: T, want: T) {
        self.checked += 1;
        if got != want {
            self.bad.push(format!("{}: got {got:?}, want {want:?}", what()));
        }
    }

    fn assert_clean(&self, name: &str) {
        assert!(self.checked > 0, "{name}: nothing checked");
        assert!(
            self.bad.is_empty(),
            "{name}: {} of {} mismatched; first:\n{}",
            self.bad.len(),
            self.checked,
            self.bad.iter().take(12).cloned().collect::<Vec<_>>().join("\n")
        );
    }
}

/// `LETTERS b0,b1,…[ Rr0,…]`: the forward boundaries (code-point
/// indices, BMP representatives) and the last()/previous() list when it
/// differs.
fn segmentation<R: Rules>(name: &str, rep: fn(char, bool) -> u32) {
    let mut t = Tally::default();
    let mut it = BreakIter::<R>::new();
    for line in probe(name).lines().filter(|l| !l.is_empty()) {
        let mut parts = line.split(' ');
        let letters = parts.next().unwrap_or_default();
        let fb = nums(parts.next().unwrap_or_default());
        // ` R0,2,5`
        let rev = match parts.next().and_then(|r| r.strip_prefix('R')) {
            Some(r) => {
                let mut r = nums(r);
                r.sort_unstable();
                r
            }
            None => fb.clone(),
        };
        it.set_text(&render(letters, &[], rep));
        let got = forward(&mut it);
        t.check(|| format!("{letters} forward"), got, fb);
        let got = reverse(&mut it);
        t.check(|| format!("{letters} reverse"), got, rev);
    }
    t.assert_clean(name);
}

#[test]
fn sentence_enum5() {
    segmentation::<cr_break_iterator::SentenceRules>("sentence/enum5.txt", sentence_rep);
}

#[test]
fn sentence_ffff() {
    segmentation::<cr_break_iterator::SentenceRules>("sentence/ffff.txt", sentence_rep);
}

#[test]
fn word_forward() {
    segmentation::<cr_break_iterator::WordRules>("word/forward.txt", word_rep);
}

/// `LETTERS [OFFS=…] FB=[…] [REV=[…]] FOL=… PRE=… ISB=…`: fresh-iterator
/// results at every offset.
fn random_access(name: &str) {
    let mut t = Tally::default();
    let mut it = SentenceInstance::new();
    for line in probe(name).lines().filter(|l| !l.is_empty()) {
        let letters = line.split(' ').next().unwrap_or_default();
        let field = |key: &str| -> Option<&str> {
            let at = line.find(&format!(" {key}="))?;
            let rest = &line[at + key.len() + 2..];
            Some(if rest.starts_with('[') { &rest[..=rest.find(']')?] } else { rest.split(' ').next()? })
        };
        let supplementary: Vec<usize> = match field("OFFS") {
            Some(o) => {
                let offs = nums(o);
                (0..letters.len()).filter(|i| offs[i + 1] - offs[*i] == 2).collect()
            }
            None => Vec::new(),
        };
        let text = render(letters, &supplementary, sentence_rep);
        it.set_text(&text);
        let fb = nums(field("FB").unwrap_or_default());
        t.check(|| format!("{letters} FB"), forward(&mut it), fb.clone());
        let rev = field("REV").map_or(fb, nums);
        t.check(|| format!("{letters} REV"), reverse(&mut it), rev);
        let fol = nums(field("FOL").unwrap_or_default());
        let pre = nums(field("PRE").unwrap_or_default());
        let isb: Vec<bool> = field("ISB").unwrap_or_default().chars().map(|c| c == 'T').collect();
        for off in 0..=text.len() as i32 {
            it.set_text(&text);
            t.check(|| format!("{letters} following({off})"), it.following(off).ok(), fol.get(off as usize).copied());
            it.set_text(&text);
            t.check(|| format!("{letters} preceding({off})"), it.preceding(off).ok(), pre.get(off as usize).copied());
            it.set_text(&text);
            t.check(|| format!("{letters} isBoundary({off})"), it.is_boundary(off).ok(), isb.get(off as usize).copied());
        }
    }
    t.assert_clean(name);
}

#[test]
fn sentence_random_access() {
    random_access("sentence/random-access.txt");
}

#[test]
fn sentence_random_access_ffff() {
    random_access("sentence/random-access-ffff.txt");
}

#[test]
fn sentence_random_access_supplementary() {
    random_access("sentence/random-access-supplementary.txt");
}

/// `LETTERS<TAB>code points<TAB>UTF-16 offsets<TAB>forward boundaries<TAB>
/// following(u) u=0..len<TAB>preceding(u)`, fresh iterator per call; every
/// letter a random member of its class.
#[test]
fn sentence_random_access_members() {
    let name = "sentence/random-access-members.txt";
    let mut t = Tally::default();
    let mut it = SentenceInstance::new();
    for line in probe(name).lines().filter(|l| !l.is_empty()) {
        let cols: Vec<&str> = line.split('\t').collect();
        let letters = cols[0];
        let mut text = Vec::new();
        for cp in cols[1].split(',').filter(|s| !s.is_empty()) {
            let cp = u32::from_str_radix(cp, 16).unwrap_or_else(|e| panic!("{line}: {e}"));
            let mut buf = [0u16; 2];
            text.extend_from_slice(char::from_u32(cp).map_or(&[cp as u16][..], |c| c.encode_utf16(&mut buf)));
        }
        it.set_text(&text);
        t.check(|| format!("{letters} FB"), forward(&mut it), nums(cols[3]));
        let fol = nums(cols[4]);
        let pre = nums(cols[5]);
        for off in 0..=text.len() as i32 {
            it.set_text(&text);
            t.check(|| format!("{letters} following({off})"), it.following(off).ok(), fol.get(off as usize).copied());
            it.set_text(&text);
            t.check(|| format!("{letters} preceding({off})"), it.preceding(off).ok(), pre.get(off as usize).copied());
        }
    }
    t.assert_clean(name);
}

/// `LETTERS<TAB>op:arg=result/current …` on one iterator.
fn ops<R: Rules>(name: &str, rep: fn(char, bool) -> u32) {
    let mut t = Tally::default();
    let mut it = BreakIter::<R>::new();
    for line in probe(name).lines().filter(|l| !l.is_empty()) {
        let (letters, seq) = line.split_once('\t').unwrap_or_default();
        it.set_text(&render(letters, &[], rep));
        for (k, op) in seq.split(' ').filter(|s| !s.is_empty()).enumerate() {
            let (call, outcome) = op.split_once('=').unwrap_or_default();
            let (name, arg) = call.split_once(':').unwrap_or_default();
            let arg: i32 = arg.parse().unwrap_or_default();
            let (result, current) = outcome.split_once('/').unwrap_or_default();
            let got = match name {
                "first" => it.first().to_string(),
                "last" => it.last().to_string(),
                "next" => it.next().to_string(),
                "prev" => it.previous().to_string(),
                "cur" => it.current().to_string(),
                "fol" => it.following(arg).map_or("EX".into(), |r| r.to_string()),
                "pre" => it.preceding(arg).map_or("EX".into(), |r| r.to_string()),
                "isb" => it.is_boundary(arg).map_or("EX".into(), |b| if b { "T".into() } else { "F".into() }),
                other => panic!("unknown op {other}"),
            };
            t.check(|| format!("{letters} op {k} {op}"), (got, it.current().to_string()), (result.to_string(), current.to_string()));
        }
    }
    t.assert_clean(name);
}

#[test]
fn sentence_ops() {
    ops::<cr_break_iterator::SentenceRules>("sentence/ops.txt", sentence_rep);
}

#[test]
fn sentence_ops_ffff() {
    ops::<cr_break_iterator::SentenceRules>("sentence/ops-ffff.txt", sentence_rep);
}

#[test]
fn sentence_ops_openers_comma() {
    ops::<cr_break_iterator::SentenceRules>("sentence/ops-openers-comma.txt", sentence_rep);
}

#[test]
fn word_ops() {
    ops::<cr_break_iterator::WordRules>("word/ops.txt", word_rep);
}

/// `LETTERS<TAB>supplementary indices<TAB>offsets<TAB>following(u)
/// u=0..len<TAB>preceding(u)`; with `after_preceding`, following(u) right
/// after preceding(u) on the same iterator.
fn mid_surrogate<R: Rules>(name: &str, rep: fn(char, bool) -> u32, after_preceding: bool) {
    let mut t = Tally::default();
    let mut it = BreakIter::<R>::new();
    for line in probe(name).lines().filter(|l| !l.is_empty()) {
        let cols: Vec<&str> = line.split('\t').collect();
        let letters = cols[0];
        let supplementary: Vec<usize> = nums(cols[1]).into_iter().map(|i| i as usize).collect();
        let text = render(letters, &supplementary, rep);
        let fol = nums(cols[3]);
        let pre = nums(cols[4]);
        for off in 0..=text.len() as i32 {
            it.set_text(&text);
            if after_preceding {
                let _ = it.preceding(off);
            }
            t.check(|| format!("{letters} {:?} following({off})", cols[1]), it.following(off).ok(), fol.get(off as usize).copied());
            it.set_text(&text);
            t.check(|| format!("{letters} {:?} preceding({off})", cols[1]), it.preceding(off).ok(), pre.get(off as usize).copied());
        }
    }
    t.assert_clean(name);
}

#[test]
fn sentence_mid_surrogate() {
    mid_surrogate::<cr_break_iterator::SentenceRules>("sentence/mid-surrogate.txt", sentence_rep, false);
}

#[test]
fn sentence_mid_surrogate_after_preceding() {
    mid_surrogate::<cr_break_iterator::SentenceRules>("sentence/mid-surrogate-after-preceding.txt", sentence_rep, true);
}

#[test]
fn word_mid_surrogate() {
    mid_surrogate::<cr_break_iterator::WordRules>("word/mid-surrogate.txt", word_rep, false);
}

#[test]
fn word_mid_surrogate_after_preceding() {
    mid_surrogate::<cr_break_iterator::WordRules>("word/mid-surrogate-after-preceding.txt", word_rep, true);
}

#[test]
fn word_instance_examples() {
    // word.md §4, a few rows
    let mut it = WordInstance::new();
    for (text, want) in [
        ("can't stop", vec![0, 5, 6, 10]),
        ("U.S.A. is", vec![0, 5, 6, 7, 9]),
        ("$100 100% #1 \u{a3}5 5\u{a2} \u{20ac}5", vec![0, 4, 5, 9, 10, 12, 13, 15, 16, 18, 19, 21]),
        ("\u{4e2d}\u{6587}\u{5b57}\u{7b26} \u{4e2d}\u{6587}abc", vec![0, 4, 5, 7, 10]),
        ("\u{200b}\u{200b} a", vec![0, 3, 4]),
    ] {
        let utf16: Vec<u16> = text.encode_utf16().collect();
        it.set_text(&utf16);
        assert_eq!(forward(&mut it), want, "{text:?}");
    }
}

/// A hand probe's input: Java escapes \uXXXX, \U{X}, \n, \r, \t.
fn unescape(s: &str) -> Vec<u16> {
    let mut out = Vec::new();
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            let mut buf = [0u16; 2];
            out.extend_from_slice(ch.encode_utf16(&mut buf));
            continue;
        }
        match chars.next() {
            Some('n') => out.push(0xA),
            Some('r') => out.push(0xD),
            Some('t') => out.push(0x9),
            // a code unit: a lone surrogate stays one
            Some('u') => {
                let hex: String = (0..4).filter_map(|_| chars.next()).collect();
                out.push(u16::from_str_radix(&hex, 16).unwrap_or_else(|_| panic!("escape \\u{hex}")));
            }
            Some('U') => {
                assert_eq!(chars.next(), Some('{'));
                let hex: String = chars.by_ref().take_while(|c| *c != '}').collect();
                let cp = u32::from_str_radix(&hex, 16).unwrap_or_else(|_| panic!("escape \\U{{{hex}}}"));
                let mut buf = [0u16; 2];
                out.extend_from_slice(char::from_u32(cp).expect("a scalar value").encode_utf16(&mut buf));
            }
            other => panic!("escape \\{other:?}"),
        }
    }
    out
}

/// Hand probes the specs do not model yet: in the sentence instance's
/// reverse scan, Ps and Pi characters do not act as class O (`No. (1)`:
/// preceding(7) = 0, the model gives 2). The spec is being extended
/// (sentence.md §6.2); until then the iterator is wrong there.
/// `input  len=n  B=[…]  [REV=[…]]  [segments]`, then for some inputs
/// `following:`, `preceding:` and `isBoundary:` lines of fresh-iterator
/// results (`off->result`, `off->T@current`).
fn hand_probes<R: Rules>(names: &[&str]) {
    let mut t = Tally::default();
    let mut it = BreakIter::<R>::new();
    for name in names {
        let mut text: Vec<u16> = Vec::new();
        for line in probe(name).lines().filter(|l| !l.is_empty() && !l.starts_with("##")) {
            let trimmed = line.trim_start();
            if let Some((call, results)) = ["following:", "preceding:", "isBoundary:"]
                .iter()
                .find_map(|k| trimmed.strip_prefix(k).map(|r| (*k, r)))
            {
                for item in results.split(' ').filter(|s| !s.is_empty()) {
                    let (off, want) = item.split_once("->").unwrap_or_default();
                    let off: i32 = off.parse().unwrap_or_default();
                    it.set_text(&text);
                    let got = match call {
                        "following:" => it.following(off).map(|r| r.to_string()),
                        "preceding:" => it.preceding(off).map(|r| r.to_string()),
                        _ => it.is_boundary(off).map(|b| format!("{}@{}", if b { 'T' } else { 'F' }, it.current())),
                    };
                    let got = got.unwrap_or_else(|_| "IllegalArgumentException".into());
                    let want = want.to_string();
                    t.check(|| format!("{name} {:?} {call} {off}", String::from_utf16_lossy(&text)), got, want);
                }
                continue;
            }
            let (input, rest) = line.split_at(line.find("  len=").unwrap_or_else(|| panic!("{name}: {line}")));
            text = unescape(input);
            let field = |key: &str| -> Option<Vec<i32>> {
                let at = rest.find(&format!("  {key}=["))?;
                let list = &rest[at + key.len() + 3..];
                Some(nums(&list[..list.find(']')?]))
            };
            it.set_text(&text);
            let fb = field("B").unwrap_or_else(|| panic!("{name}: {line}"));
            t.check(|| format!("{name} {input} forward"), forward(&mut it), fb.clone());
            let rev = field("REV").unwrap_or(fb);
            t.check(|| format!("{name} {input} reverse"), reverse(&mut it), rev);
        }
    }
    t.assert_clean("hand probes");
}

#[test]
fn sentence_hand_probes() {
    hand_probes::<cr_break_iterator::SentenceRules>(&[
        "sentence/s1_terminators.out.txt",
        "sentence/s2_abbrev.out.txt",
        "sentence/s3_separators.out.txt",
        "sentence/s4_random_access.out.txt",
        "sentence/s5_misc.out.txt",
        "sentence/s6_openers.out.txt",
        "sentence/s1_terminators.random-access.out.txt",
        "sentence/s2_abbrev.random-access.out.txt",
        "sentence/s3_separators.random-access.out.txt",
        "sentence/s5_misc.random-access.out.txt",
    ]);
}

#[test]
fn word_hand_probes() {
    hand_probes::<cr_break_iterator::WordRules>(&["word/w1.out.txt", "word/w2_edges.out.txt", "word/w3_claims.out.txt"]);
}
