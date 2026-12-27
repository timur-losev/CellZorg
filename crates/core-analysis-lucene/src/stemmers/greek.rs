// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/analysis/common/src/java/org/apache/lucene/analysis/el/GreekStemmer.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// GreekStemmer: the stemmer of Ntais, "Development of a Stemmer for the
// Greek Language". Its input is expected case-folded (final sigma folded
// to sigma) without diacritics, as GreekLowerCaseFilter leaves it; the
// GreekStemFilter itself stems every term that is not a keyword, nothing
// more.
//
// The rules shorten the term's length and some "add back" part of what
// they removed: the chars past the length stay in the buffer until the end
// (the Vec is truncated once), so adding back sees them as Java does.

use std::collections::HashSet;
use std::sync::OnceLock;

use super::util::ends_with;

/// GreekStemmer.stem: the term's stem left in `term`.
pub fn stem(term: &mut Vec<u16>) {
    let len = term.len();
    let len = stem_len(term, len);
    term.truncate(len);
}

fn stem_len(s: &mut [u16], mut len: usize) -> usize {
    if len < 4 {
        // too short
        return len;
    }

    let orig_len = len;
    // "short rules": if one hits, the "long list" is skipped
    len = rule0(s, len);
    len = rule1(s, len);
    len = rule2(s, len);
    len = rule3(s, len);
    len = rule4(s, len);
    len = rule5(s, len);
    len = rule6(s, len);
    len = rule7(s, len);
    len = rule8(s, len);
    len = rule9(s, len);
    len = rule10(s, len);
    len = rule11(s, len);
    len = rule12(s, len);
    len = rule13(s, len);
    len = rule14(s, len);
    len = rule15(s, len);
    len = rule16(s, len);
    len = rule17(s, len);
    len = rule18(s, len);
    len = rule19(s, len);
    len = rule20(s, len);
    // "long list"
    if len == orig_len {
        len = rule21(s, len);
    }
    rule22(s, len)
}

/// Whether `s[..len]` ends with any of `suffixes`.
fn any(s: &[u16], len: usize, suffixes: &[&str]) -> bool {
    suffixes.iter().any(|suffix| ends_with(s, len, suffix))
}

/// `text` written over `s` from `at` (the chars of an added-back suffix).
fn put(s: &mut [u16], at: usize, text: &str) {
    for (i, c) in text.chars().enumerate() {
        s[at + i] = c as u16;
    }
}

/// An exception list: a CharArraySet without ignoreCase, so exact UTF-16
/// matching of the whole stem `s[..len]`.
type Exceptions = HashSet<Vec<u16>>;

macro_rules! exceptions {
    ($name:ident, [$($word:literal),* $(,)?]) => {
        fn $name() -> &'static Exceptions {
            static SET: OnceLock<Exceptions> = OnceLock::new();
            SET.get_or_init(|| [$($word),*].iter().map(|w| w.encode_utf16().collect()).collect())
        }
    };
}

fn rule0(s: &[u16], len: usize) -> usize {
    if len > 9 && any(s, len, &["καθεστωτοσ", "καθεστωτων"]) {
        return len - 4;
    }
    if len > 8 && any(s, len, &["γεγονοτοσ", "γεγονοτων"]) {
        return len - 4;
    }
    if len > 8 && ends_with(s, len, "καθεστωτα") {
        return len - 3;
    }
    if len > 7 && any(s, len, &["τατογιου", "τατογιων"]) {
        return len - 4;
    }
    if len > 7 && ends_with(s, len, "γεγονοτα") {
        return len - 3;
    }
    if len > 7 && ends_with(s, len, "καθεστωσ") {
        return len - 2;
    }
    // Java's precedence: only the first suffix is under the length check
    // (all are 7 chars, so the subtraction cannot underflow)
    if (len > 6 && ends_with(s, len, "σκαγιου"))
        || any(
            s,
            len,
            &[
                "σκαγιων", "ολογιου", "ολογιων", "κρεατοσ", "κρεατων", "περατοσ", "περατων", "τερατοσ", "τερατων",
            ],
        )
    {
        return len - 4;
    }
    if len > 6 && ends_with(s, len, "τατογια") {
        return len - 3;
    }
    if len > 6 && ends_with(s, len, "γεγονοσ") {
        return len - 2;
    }
    if len > 5 && any(s, len, &["φαγιου", "φαγιων", "σογιου", "σογιων"]) {
        return len - 4;
    }
    if len > 5 && any(s, len, &["σκαγια", "ολογια", "κρεατα", "περατα", "τερατα"]) {
        return len - 3;
    }
    if len > 4 && any(s, len, &["φαγια", "σογια", "φωτοσ", "φωτων"]) {
        return len - 3;
    }
    if len > 4 && any(s, len, &["κρεασ", "περασ", "τερασ"]) {
        return len - 2;
    }
    if len > 3 && ends_with(s, len, "φωτα") {
        return len - 2;
    }
    if len > 2 && ends_with(s, len, "φωσ") {
        return len - 1;
    }
    len
}

fn rule1(s: &[u16], mut len: usize) -> usize {
    if len > 4 && any(s, len, &["αδεσ", "αδων"]) {
        len -= 4;
        if !any(s, len, &["οκ", "μαμ", "μαν", "μπαμπ", "πατερ", "γιαγι", "νταντ", "κυρ", "θει", "πεθερ"]) {
            len += 2; // add back -αδ
        }
    }
    len
}

fn rule2(s: &[u16], mut len: usize) -> usize {
    if len > 4 && any(s, len, &["εδεσ", "εδων"]) {
        len -= 4;
        if any(s, len, &["οπ", "ιπ", "εμπ", "υπ", "γηπ", "δαπ", "κρασπ", "μιλ"]) {
            len += 2; // add back -εδ
        }
    }
    len
}

fn rule3(s: &[u16], mut len: usize) -> usize {
    if len > 5 && any(s, len, &["ουδεσ", "ουδων"]) {
        len -= 5;
        if any(
            s,
            len,
            &[
                "αρκ", "καλιακ", "πεταλ", "λιχ", "πλεξ", "σκ", "σ", "φλ", "φρ", "βελ", "λουλ", "χν", "σπ", "τραγ", "φε",
            ],
        ) {
            len += 3; // add back -ουδ
        }
    }
    len
}

exceptions!(exc4, ["θ", "δ", "ελ", "γαλ", "ν", "π", "ιδ", "παρ"]);

fn rule4(s: &[u16], mut len: usize) -> usize {
    if len > 3 && any(s, len, &["εωσ", "εων"]) {
        len -= 3;
        if exc4().contains(&s[..len]) {
            len += 1; // add back -ε
        }
    }
    len
}

fn rule5(s: &[u16], mut len: usize) -> usize {
    if len > 2 && ends_with(s, len, "ια") {
        len -= 2;
        if ends_with_vowel(s, len) {
            len += 1; // add back -ι
        }
    } else if len > 3 && any(s, len, &["ιου", "ιων"]) {
        len -= 3;
        if ends_with_vowel(s, len) {
            len += 1; // add back -ι
        }
    }
    len
}

exceptions!(
    exc6,
    [
        "αλ", "αδ", "ενδ", "αμαν", "αμμοχαλ", "ηθ", "ανηθ", "αντιδ", "φυσ", "βρωμ", "γερ", "εξωδ", "καλπ", "καλλιν",
        "καταδ", "μουλ", "μπαν", "μπαγιατ", "μπολ", "μποσ", "νιτ", "ξικ", "συνομηλ", "πετσ", "πιτσ", "πικαντ",
        "πλιατσ", "ποστελν", "πρωτοδ", "σερτ", "συναδ", "τσαμ", "υποδ", "φιλον", "φυλοδ", "χασ",
    ]
);

fn rule6(s: &[u16], mut len: usize) -> usize {
    let mut removed = false;
    if len > 3 && any(s, len, &["ικα", "ικο"]) {
        len -= 3;
        removed = true;
    } else if len > 4 && any(s, len, &["ικου", "ικων"]) {
        len -= 4;
        removed = true;
    }

    if removed && (ends_with_vowel(s, len) || exc6().contains(&s[..len])) {
        len += 2; // add back -ικ
    }
    len
}

exceptions!(exc7, ["αναπ", "αποθ", "αποκ", "αποστ", "βουβ", "ξεθ", "ουλ", "πεθ", "πικρ", "ποτ", "σιχ", "χ"]);

fn rule7(s: &[u16], mut len: usize) -> usize {
    if len == 5 && ends_with(s, len, "αγαμε") {
        return len - 1;
    }

    if len > 7 && ends_with(s, len, "ηθηκαμε") {
        len -= 7;
    } else if len > 6 && ends_with(s, len, "ουσαμε") {
        len -= 6;
    } else if len > 5 && any(s, len, &["αγαμε", "ησαμε", "ηκαμε"]) {
        len -= 5;
    }

    if len > 3 && ends_with(s, len, "αμε") {
        len -= 3;
        if exc7().contains(&s[..len]) {
            len += 2; // add back -αμ
        }
    }
    len
}

exceptions!(exc8a, ["τρ", "τσ"]);

exceptions!(
    exc8b,
    [
        "βετερ", "βουλκ", "βραχμ", "γ", "δραδουμ", "θ", "καλπουζ", "καστελ", "κορμορ", "λαοπλ", "μωαμεθ", "μ",
        "μουσουλμ", "ν", "ουλ", "π", "πελεκ", "πλ", "πολισ", "πορτολ", "σαρακατσ", "σουλτ", "τσαρλατ", "ορφ",
        "τσιγγ", "τσοπ", "φωτοστεφ", "χ", "ψυχοπλ", "αγ", "ορφ", "γαλ", "γερ", "δεκ", "διπλ", "αμερικαν", "ουρ",
        "πιθ", "πουριτ", "σ", "ζωντ", "ικ", "καστ", "κοπ", "λιχ", "λουθηρ", "μαιντ", "μελ", "σιγ", "σπ", "στεγ",
        "τραγ", "τσαγ", "φ", "ερ", "αδαπ", "αθιγγ", "αμηχ", "ανικ", "ανοργ", "απηγ", "απιθ", "ατσιγγ", "βασ",
        "βασκ", "βαθυγαλ", "βιομηχ", "βραχυκ", "διατ", "διαφ", "ενοργ", "θυσ", "καπνοβιομηχ", "καταγαλ", "κλιβ",
        "κοιλαρφ", "λιβ", "μεγλοβιομηχ", "μικροβιομηχ", "νταβ", "ξηροκλιβ", "ολιγοδαμ", "ολογαλ", "πενταρφ",
        "περηφ", "περιτρ", "πλατ", "πολυδαπ", "πολυμηχ", "στεφ", "ταβ", "τετ", "υπερηφ", "υποκοπ", "χαμηλοδαπ",
        "ψηλοταβ",
    ]
);

fn rule8(s: &mut [u16], mut len: usize) -> usize {
    let mut removed = false;

    // Java's precedence: only the first suffix of each group is under the
    // length check (a group's suffixes are all as long as it removes)
    if len > 8 && ends_with(s, len, "ιουντανε") {
        len -= 8;
        removed = true;
    } else if (len > 7 && ends_with(s, len, "ιοντανε")) || any(s, len, &["ουντανε", "ηθηκανε"]) {
        len -= 7;
        removed = true;
    } else if (len > 6 && ends_with(s, len, "ιοτανε")) || any(s, len, &["οντανε", "ουσανε"]) {
        len -= 6;
        removed = true;
    } else if (len > 5 && ends_with(s, len, "αγανε")) || any(s, len, &["ησανε", "οτανε", "ηκανε"]) {
        len -= 5;
        removed = true;
    }

    if removed && exc8a().contains(&s[..len]) {
        // add -αγαν (more than 4 chars went, so there is room)
        len += 4;
        put(s, len - 4, "αγαν");
    }

    if len > 3 && ends_with(s, len, "ανε") {
        len -= 3;
        if ends_with_vowel_no_y(s, len) || exc8b().contains(&s[..len]) {
            len += 2; // add back -αν
        }
    }
    len
}

exceptions!(
    exc9,
    [
        "αβαρ", "βεν", "εναρ", "αβρ", "αδ", "αθ", "αν", "απλ", "βαρον", "ντρ", "σκ", "κοπ", "μπορ", "νιφ", "παγ",
        "παρακαλ", "σερπ", "σκελ", "συρφ", "τοκ", "υ", "δ", "εμ", "θαρρ", "θ",
    ]
);

fn rule9(s: &[u16], mut len: usize) -> usize {
    if len > 5 && ends_with(s, len, "ησετε") {
        len -= 5;
    }

    if len > 3 && ends_with(s, len, "ετε") {
        len -= 3;
        if exc9().contains(&s[..len])
            || ends_with_vowel_no_y(s, len)
            || any(
                s,
                len,
                &[
                    "οδ", "αιρ", "φορ", "ταθ", "διαθ", "σχ", "ενδ", "ευρ", "τιθ", "υπερθ", "ραθ", "ενθ", "ροθ", "σθ",
                    "πυρ", "αιν", "συνδ", "συν", "συνθ", "χωρ", "πον", "βρ", "καθ", "ευθ", "εκθ", "νετ", "ρον", "αρκ",
                    "βαρ", "βολ", "ωφελ",
                ],
            )
        {
            len += 2; // add back -ετ
        }
    }
    len
}

fn rule10(s: &mut [u16], mut len: usize) -> usize {
    if len > 5 && any(s, len, &["οντασ", "ωντασ"]) {
        len -= 5;
        if len == 3 && ends_with(s, len, "αρχ") {
            len += 3; // add back *ντ
            put(s, len - 3, "ο");
        }
        if ends_with(s, len, "κρε") {
            len += 3; // add back *ντ
            put(s, len - 3, "ω");
        }
    }
    len
}

fn rule11(s: &mut [u16], mut len: usize) -> usize {
    if len > 6 && ends_with(s, len, "ομαστε") {
        len -= 6;
        if len == 2 && ends_with(s, len, "ον") {
            len += 5; // add back -ομαστ
        }
    } else if len > 7 && ends_with(s, len, "ιομαστε") {
        len -= 7;
        if len == 2 && ends_with(s, len, "ον") {
            len += 5;
            put(s, len - 5, "ομαστ");
        }
    }
    len
}

exceptions!(exc12a, ["π", "απ", "συμπ", "ασυμπ", "ακαταπ", "αμεταμφ"]);

exceptions!(exc12b, ["αλ", "αρ", "εκτελ", "ζ", "μ", "ξ", "παρακαλ", "αρ", "προ", "νισ"]);

fn rule12(s: &[u16], mut len: usize) -> usize {
    if len > 5 && ends_with(s, len, "ιεστε") {
        len -= 5;
        if exc12a().contains(&s[..len]) {
            len += 4; // add back -ιεστ
        }
    }

    if len > 4 && ends_with(s, len, "εστε") {
        len -= 4;
        if exc12b().contains(&s[..len]) {
            len += 3; // add back -εστ
        }
    }
    len
}

exceptions!(exc13, ["διαθ", "θ", "παρακαταθ", "προσθ", "συνθ"]);

fn rule13(s: &[u16], mut len: usize) -> usize {
    if len > 6 && ends_with(s, len, "ηθηκεσ") {
        len -= 6;
    } else if len > 5 && any(s, len, &["ηθηκα", "ηθηκε"]) {
        len -= 5;
    }

    let mut removed = false;

    if len > 4 && ends_with(s, len, "ηκεσ") {
        len -= 4;
        removed = true;
    } else if len > 3 && any(s, len, &["ηκα", "ηκε"]) {
        len -= 3;
        removed = true;
    }

    if removed
        && (exc13().contains(&s[..len]) || any(s, len, &["σκωλ", "σκουλ", "ναρθ", "σφ", "οθ", "πιθ"]))
    {
        len += 2; // add back the -ηκ
    }
    len
}

exceptions!(
    exc14,
    [
        "φαρμακ", "χαδ", "αγκ", "αναρρ", "βρομ", "εκλιπ", "λαμπιδ", "λεχ", "μ", "πατ", "ρ", "λ", "μεδ", "μεσαζ",
        "υποτειν", "αμ", "αιθ", "ανηκ", "δεσποζ", "ενδιαφερ", "δε", "δευτερευ", "καθαρευ", "πλε", "τσα",
    ]
);

fn rule14(s: &[u16], mut len: usize) -> usize {
    let mut removed = false;

    if len > 5 && ends_with(s, len, "ουσεσ") {
        len -= 5;
        removed = true;
    } else if len > 4 && any(s, len, &["ουσα", "ουσε"]) {
        len -= 4;
        removed = true;
    }

    if removed
        && (exc14().contains(&s[..len])
            || ends_with_vowel(s, len)
            || any(
                s,
                len,
                &[
                    "ποδαρ", "βλεπ", "πανταχ", "φρυδ", "μαντιλ", "μαλλ", "κυματ", "λαχ", "ληγ", "φαγ", "ομ", "πρωτ",
                ],
            ))
    {
        len += 3; // add back -ουσ
    }
    len
}

exceptions!(
    exc15a,
    [
        "αβαστ", "πολυφ", "αδηφ", "παμφ", "ρ", "ασπ", "αφ", "αμαλ", "αμαλλι", "ανυστ", "απερ", "ασπαρ", "αχαρ",
        "δερβεν", "δροσοπ", "ξεφ", "νεοπ", "νομοτ", "ολοπ", "ομοτ", "προστ", "προσωποπ", "συμπ", "συντ", "τ", "υποτ",
        "χαρ", "αειπ", "αιμοστ", "ανυπ", "αποτ", "αρτιπ", "διατ", "εν", "επιτ", "κροκαλοπ", "σιδηροπ", "λ", "ναυ",
        "ουλαμ", "ουρ", "π", "τρ", "μ",
    ]
);

exceptions!(exc15b, ["ψοφ", "ναυλοχ"]);

fn rule15(s: &[u16], mut len: usize) -> usize {
    let mut removed = false;
    if len > 4 && ends_with(s, len, "αγεσ") {
        len -= 4;
        removed = true;
    } else if len > 3 && any(s, len, &["αγα", "αγε"]) {
        len -= 3;
        removed = true;
    }

    if removed {
        let cond1 = exc15a().contains(&s[..len])
            || any(s, len, &["οφ", "πελ", "χορτ", "λλ", "σφ", "ρπ", "φρ", "πρ", "λοχ", "σμην"]);
        let cond2 = exc15b().contains(&s[..len]) || ends_with(s, len, "κολλ");
        if cond1 && !cond2 {
            len += 2; // add back -αγ
        }
    }
    len
}

exceptions!(exc16, ["ν", "χερσον", "δωδεκαν", "ερημον", "μεγαλον", "επταν"]);

fn rule16(s: &[u16], mut len: usize) -> usize {
    let mut removed = false;
    if len > 4 && ends_with(s, len, "ησου") {
        len -= 4;
        removed = true;
    } else if len > 3 && any(s, len, &["ησε", "ησα"]) {
        len -= 3;
        removed = true;
    }

    if removed && exc16().contains(&s[..len]) {
        len += 2; // add back -ησ
    }
    len
}

exceptions!(exc17, ["ασβ", "σβ", "αχρ", "χρ", "απλ", "αειμν", "δυσχρ", "ευχρ", "κοινοχρ", "παλιμψ"]);

fn rule17(s: &[u16], mut len: usize) -> usize {
    if len > 4 && ends_with(s, len, "ηστε") {
        len -= 4;
        if exc17().contains(&s[..len]) {
            len += 3; // add back the -ηστ
        }
    }
    len
}

exceptions!(exc18, ["ν", "ρ", "σπι", "στραβομουτσ", "κακομουτσ", "εξων"]);

fn rule18(s: &mut [u16], mut len: usize) -> usize {
    let mut removed = false;

    if len > 6 && any(s, len, &["ησουνε", "ηθουνε"]) {
        len -= 6;
        removed = true;
    } else if len > 4 && ends_with(s, len, "ουνε") {
        len -= 4;
        removed = true;
    }

    if removed && exc18().contains(&s[..len]) {
        len += 3;
        put(s, len - 3, "ουν");
    }
    len
}

exceptions!(exc19, ["παρασουσ", "φ", "χ", "ωριοπλ", "αζ", "αλλοσουσ", "ασουσ"]);

fn rule19(s: &mut [u16], mut len: usize) -> usize {
    let mut removed = false;

    if len > 6 && any(s, len, &["ησουμε", "ηθουμε"]) {
        len -= 6;
        removed = true;
    } else if len > 4 && ends_with(s, len, "ουμε") {
        len -= 4;
        removed = true;
    }

    if removed && exc19().contains(&s[..len]) {
        len += 3;
        put(s, len - 3, "ουμ");
    }
    len
}

fn rule20(s: &[u16], mut len: usize) -> usize {
    if len > 5 && any(s, len, &["ματων", "ματοσ"]) {
        len -= 3;
    } else if len > 4 && ends_with(s, len, "ματα") {
        len -= 2;
    }
    len
}

fn rule21(s: &[u16], len: usize) -> usize {
    if len > 9 && ends_with(s, len, "ιοντουσαν") {
        return len - 9;
    }
    if len > 8 && any(s, len, &["ιομασταν", "ιοσασταν", "ιουμαστε", "οντουσαν"]) {
        return len - 8;
    }
    if len > 7
        && any(
            s,
            len,
            &[
                "ιεμαστε", "ιεσαστε", "ιομουνα", "ιοσαστε", "ιοσουνα", "ιουνται", "ιουνταν", "ηθηκατε", "ομασταν",
                "οσασταν", "ουμαστε",
            ],
        )
    {
        return len - 7;
    }
    if len > 6
        && any(
            s,
            len,
            &[
                "ιομουν", "ιονταν", "ιοσουν", "ηθειτε", "ηθηκαν", "ομουνα", "οσαστε", "οσουνα", "ουνται", "ουνταν",
                "ουσατε",
            ],
        )
    {
        return len - 6;
    }
    if len > 5
        && any(
            s,
            len,
            &[
                "αγατε", "ιεμαι", "ιεται", "ιεσαι", "ιοταν", "ιουμα", "ηθεισ", "ηθουν", "ηκατε", "ησατε", "ησουν",
                "ομουν", "ονται", "ονταν", "οσουν", "ουμαι", "ουσαν",
            ],
        )
    {
        return len - 5;
    }
    if len > 4
        && any(
            s,
            len,
            &[
                "αγαν", "αμαι", "ασαι", "αται", "ειτε", "εσαι", "εται", "ηδεσ", "ηδων", "ηθει", "ηκαν", "ησαν", "ησει",
                "ησεσ", "ομαι", "οταν",
            ],
        )
    {
        return len - 4;
    }
    if len > 3 && any(s, len, &["αει", "εισ", "ηθω", "ησω", "ουν", "ουσ"]) {
        return len - 3;
    }
    if len > 2 && any(s, len, &["αν", "ασ", "αω", "ει", "εσ", "ησ", "οι", "οσ", "ου", "υσ", "ων"]) {
        return len - 2;
    }
    if len > 1 && ends_with_vowel(s, len) {
        return len - 1;
    }
    len
}

fn rule22(s: &[u16], len: usize) -> usize {
    if any(s, len, &["εστερ", "εστατ"]) {
        return len - 5;
    }
    if any(s, len, &["οτερ", "οτατ", "υτερ", "υτατ", "ωτερ", "ωτατ"]) {
        return len - 4;
    }
    len
}

/// GreekStemmer.endsWithVowel
fn ends_with_vowel(s: &[u16], len: usize) -> bool {
    len > 0 && "αεηιουω".encode_utf16().any(|v| v == s[len - 1])
}

/// GreekStemmer.endsWithVowelNoY: as ends_with_vowel without upsilon.
fn ends_with_vowel_no_y(s: &[u16], len: usize) -> bool {
    len > 0 && "αεηιοω".encode_utf16().any(|v| v == s[len - 1])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chain::{Chain, TokenFilter, Tokenizer};

    /// TestGreekStemmer, through GreekAnalyzer's chain up to the stem filter
    /// (StandardTokenizer, GreekLowerCaseFilter; its stop filter removes
    /// none of these words).
    #[test]
    fn lucene_stemmer_tests() {
        let chain = Chain::new(Tokenizer::Standard { max_token_length: 255 }, vec![TokenFilter::GreekLowerCase]);
        let cases: &[(&str, &str)] = &[
            // testMasculineNouns
            // -ος
            ("άνθρωπος", "ανθρωπ"),
            ("ανθρώπου", "ανθρωπ"),
            ("άνθρωπο", "ανθρωπ"),
            ("άνθρωπε", "ανθρωπ"),
            ("άνθρωποι", "ανθρωπ"),
            ("ανθρώπων", "ανθρωπ"),
            ("ανθρώπους", "ανθρωπ"),
            ("άνθρωποι", "ανθρωπ"),
            // -ης
            ("πελάτης", "πελατ"),
            ("πελάτη", "πελατ"),
            ("πελάτες", "πελατ"),
            ("πελατών", "πελατ"),
            // -ας/-ες
            ("ελέφαντας", "ελεφαντ"),
            ("ελέφαντα", "ελεφαντ"),
            ("ελέφαντες", "ελεφαντ"),
            ("ελεφάντων", "ελεφαντ"),
            // -ας/-αδες
            ("μπαμπάς", "μπαμπ"),
            ("μπαμπά", "μπαμπ"),
            ("μπαμπάδες", "μπαμπ"),
            ("μπαμπάδων", "μπαμπ"),
            // -ης/-ηδες
            ("μπακάλης", "μπακαλ"),
            ("μπακάλη", "μπακαλ"),
            ("μπακάληδες", "μπακαλ"),
            ("μπακάληδων", "μπακαλ"),
            // -ες
            ("καφές", "καφ"),
            ("καφέ", "καφ"),
            ("καφέδες", "καφ"),
            ("καφέδων", "καφ"),
            // -έας/είς
            ("γραμματέας", "γραμματε"),
            ("γραμματέα", "γραμματε"),
            // plural forms conflate w/ each other, not w/ the sing forms
            ("γραμματείς", "γραμματ"),
            ("γραμματέων", "γραμματ"),
            // -ους/οι
            ("απόπλους", "αποπλ"),
            ("απόπλου", "αποπλ"),
            ("απόπλοι", "αποπλ"),
            ("απόπλων", "αποπλ"),
            // -ους/-ουδες
            ("παππούς", "παππ"),
            ("παππού", "παππ"),
            ("παππούδες", "παππ"),
            ("παππούδων", "παππ"),
            // -ης/-εις
            ("λάτρης", "λατρ"),
            ("λάτρη", "λατρ"),
            ("λάτρεις", "λατρ"),
            ("λάτρεων", "λατρ"),
            // -υς
            ("πέλεκυς", "πελεκ"),
            ("πέλεκυ", "πελεκ"),
            ("πελέκεις", "πελεκ"),
            ("πελέκεων", "πελεκ"),
            // -ωρ
            // note: nom./voc. doesn't conflate w/ the rest
            ("μέντωρ", "μεντωρ"),
            ("μέντορος", "μεντορ"),
            ("μέντορα", "μεντορ"),
            ("μέντορες", "μεντορ"),
            ("μεντόρων", "μεντορ"),
            // -ων
            ("αγώνας", "αγων"),
            ("αγώνος", "αγων"),
            ("αγώνα", "αγων"),
            ("αγώνα", "αγων"),
            ("αγώνες", "αγων"),
            ("αγώνων", "αγων"),
            // -ας/-ηδες
            ("αέρας", "αερ"),
            ("αέρα", "αερ"),
            ("αέρηδες", "αερ"),
            ("αέρηδων", "αερ"),
            // -ης/-ητες
            ("γόης", "γο"),
            ("γόη", "γοη"), // too short
            // the two plural forms conflate
            ("γόητες", "γοητ"),
            ("γοήτων", "γοητ"),
            // testFeminineNouns
            // -α/-ες,-ών
            ("φορά", "φορ"),
            ("φοράς", "φορ"),
            ("φορές", "φορ"),
            ("φορών", "φορ"),
            // -α/-ες,-ων
            ("αγελάδα", "αγελαδ"),
            ("αγελάδας", "αγελαδ"),
            ("αγελάδες", "αγελαδ"),
            ("αγελάδων", "αγελαδ"),
            // -η/-ες
            ("ζάχαρη", "ζαχαρ"),
            ("ζάχαρης", "ζαχαρ"),
            ("ζάχαρες", "ζαχαρ"),
            ("ζαχάρεων", "ζαχαρ"),
            // -η/-εις
            ("τηλεόραση", "τηλεορασ"),
            ("τηλεόρασης", "τηλεορασ"),
            ("τηλεοράσεις", "τηλεορασ"),
            ("τηλεοράσεων", "τηλεορασ"),
            // -α/-αδες
            ("μαμά", "μαμ"),
            ("μαμάς", "μαμ"),
            ("μαμάδες", "μαμ"),
            ("μαμάδων", "μαμ"),
            // -ος
            ("λεωφόρος", "λεωφορ"),
            ("λεωφόρου", "λεωφορ"),
            ("λεωφόρο", "λεωφορ"),
            ("λεωφόρε", "λεωφορ"),
            ("λεωφόροι", "λεωφορ"),
            ("λεωφόρων", "λεωφορ"),
            ("λεωφόρους", "λεωφορ"),
            // -ου
            ("αλεπού", "αλεπ"),
            ("αλεπούς", "αλεπ"),
            ("αλεπούδες", "αλεπ"),
            ("αλεπούδων", "αλεπ"),
            // -έας/είς
            // note: not all forms conflate
            ("γραμματέας", "γραμματε"),
            ("γραμματέως", "γραμματ"),
            ("γραμματέα", "γραμματε"),
            ("γραμματείς", "γραμματ"),
            ("γραμματέων", "γραμματ"),
            // testNeuterNouns
            // ending with -ο
            // note: nom doesnt conflate
            ("βιβλίο", "βιβλι"),
            ("βιβλίου", "βιβλ"),
            ("βιβλία", "βιβλ"),
            ("βιβλίων", "βιβλ"),
            // ending with -ι
            ("πουλί", "πουλ"),
            ("πουλιού", "πουλ"),
            ("πουλιά", "πουλ"),
            ("πουλιών", "πουλ"),
            // ending with -α
            // note: nom. doesnt conflate
            ("πρόβλημα", "προβλημ"),
            ("προβλήματος", "προβλημα"),
            ("προβλήματα", "προβλημα"),
            ("προβλημάτων", "προβλημα"),
            // ending with -ος/-ους
            ("πέλαγος", "πελαγ"),
            ("πελάγους", "πελαγ"),
            ("πελάγη", "πελαγ"),
            ("πελάγων", "πελαγ"),
            // ending with -ός/-ότος
            ("γεγονός", "γεγον"),
            ("γεγονότος", "γεγον"),
            ("γεγονότα", "γεγον"),
            ("γεγονότων", "γεγον"),
            // ending with -υ/-ιου
            ("βράδυ", "βραδ"),
            ("βράδι", "βραδ"),
            ("βραδιού", "βραδ"),
            ("βράδια", "βραδ"),
            ("βραδιών", "βραδ"),
            // ending with -υ/-ατος
            // note: nom. doesnt conflate
            ("δόρυ", "δορ"),
            ("δόρατος", "δορατ"),
            ("δόρατα", "δορατ"),
            ("δοράτων", "δορατ"),
            // ending with -ας
            ("κρέας", "κρε"),
            ("κρέατος", "κρε"),
            ("κρέατα", "κρε"),
            ("κρεάτων", "κρε"),
            // ending with -ως
            ("λυκόφως", "λυκοφω"),
            ("λυκόφωτος", "λυκοφω"),
            ("λυκόφωτα", "λυκοφω"),
            ("λυκοφώτων", "λυκοφω"),
            // ending with -ον/-ου
            // note: nom. doesnt conflate
            ("μέσον", "μεσον"),
            ("μέσου", "μεσ"),
            ("μέσα", "μεσ"),
            ("μέσων", "μεσ"),
            // ending in -ον/-οντος
            // note: nom. doesnt conflate
            ("ενδιαφέρον", "ενδιαφερον"),
            ("ενδιαφέροντος", "ενδιαφεροντ"),
            ("ενδιαφέροντα", "ενδιαφεροντ"),
            ("ενδιαφερόντων", "ενδιαφεροντ"),
            // ending with -εν/-εντος
            ("ανακοινωθέν", "ανακοινωθεν"),
            ("ανακοινωθέντος", "ανακοινωθεντ"),
            ("ανακοινωθέντα", "ανακοινωθεντ"),
            ("ανακοινωθέντων", "ανακοινωθεντ"),
            // ending with -αν/-αντος
            ("σύμπαν", "συμπ"),
            ("σύμπαντος", "συμπαντ"),
            ("σύμπαντα", "συμπαντ"),
            ("συμπάντων", "συμπαντ"),
            // ending with  -α/-ακτος
            ("γάλα", "γαλ"),
            ("γάλακτος", "γαλακτ"),
            ("γάλατα", "γαλατ"),
            ("γαλάκτων", "γαλακτ"),
            // testAdjectives
            // ending with -ής, -ές/-είς, -ή
            ("συνεχής", "συνεχ"),
            ("συνεχούς", "συνεχ"),
            ("συνεχή", "συνεχ"),
            ("συνεχών", "συνεχ"),
            ("συνεχείς", "συνεχ"),
            ("συνεχές", "συνεχ"),
            // ending with -ης, -ες/-εις, -η
            ("συνήθης", "συνηθ"),
            ("συνήθους", "συνηθ"),
            ("συνήθη", "συνηθ"),
            // note: doesn't conflate
            ("συνήθεις", "συν"),
            ("συνήθων", "συνηθ"),
            ("σύνηθες", "συνηθ"),
            // ending with -υς, -υ/-εις, -ια
            ("βαθύς", "βαθ"),
            ("βαθέος", "βαθε"),
            ("βαθύ", "βαθ"),
            ("βαθείς", "βαθ"),
            ("βαθέων", "βαθ"),
            ("βαθιά", "βαθ"),
            ("βαθιάς", "βαθι"),
            ("βαθιές", "βαθι"),
            ("βαθιών", "βαθ"),
            ("βαθέα", "βαθε"),
            // comparative/superlative
            ("ψηλός", "ψηλ"),
            ("ψηλότερος", "ψηλ"),
            ("ψηλότατος", "ψηλ"),
            ("ωραίος", "ωραι"),
            ("ωραιότερος", "ωραι"),
            ("ωραιότατος", "ωραι"),
            ("επιεικής", "επιεικ"),
            ("επιεικέστερος", "επιεικ"),
            ("επιεικέστατος", "επιεικ"),
            // testVerbs
            // note, past/present verb stems will not conflate (from the paper)
            // -ω,-α/-.ω,-.α
            ("ορίζω", "οριζ"),
            ("όριζα", "οριζ"),
            ("όριζε", "οριζ"),
            ("ορίζοντας", "οριζ"),
            ("ορίζομαι", "οριζ"),
            ("οριζόμουν", "οριζ"),
            ("ορίζεσαι", "οριζ"),
            ("όρισα", "ορισ"),
            ("ορίσω", "ορισ"),
            ("όρισε", "ορισ"),
            ("ορίσει", "ορισ"),
            ("ορίστηκα", "οριστ"),
            ("οριστώ", "οριστ"),
            ("οριστείς", "οριστ"),
            ("οριστεί", "οριστ"),
            ("ορισμένο", "ορισμεν"),
            ("ορισμένη", "ορισμεν"),
            ("ορισμένος", "ορισμεν"),
            // -ω,-α/-ξω,-ξα
            ("ανοίγω", "ανοιγ"),
            ("άνοιγα", "ανοιγ"),
            ("άνοιγε", "ανοιγ"),
            ("ανοίγοντας", "ανοιγ"),
            ("ανοίγομαι", "ανοιγ"),
            ("ανοιγόμουν", "ανοιγ"),
            ("άνοιξα", "ανοιξ"),
            ("ανοίξω", "ανοιξ"),
            ("άνοιξε", "ανοιξ"),
            ("ανοίξει", "ανοιξ"),
            ("ανοίχτηκα", "ανοιχτ"),
            ("ανοιχτώ", "ανοιχτ"),
            ("ανοίχτηκα", "ανοιχτ"),
            ("ανοιχτείς", "ανοιχτ"),
            ("ανοιχτεί", "ανοιχτ"),
            ("ανοίξου", "ανοιξ"),
            // -ώ/-άω,-ούσα/-άσω,-ασα
            ("περνώ", "περν"),
            ("περνάω", "περν"),
            ("περνούσα", "περν"),
            ("πέρναγα", "περν"),
            ("πέρνα", "περν"),
            ("περνώντας", "περν"),
            ("πέρασα", "περασ"),
            ("περάσω", "περασ"),
            ("πέρασε", "περασ"),
            ("περάσει", "περασ"),
            ("περνιέμαι", "περν"),
            ("περνιόμουν", "περν"),
            ("περάστηκα", "περαστ"),
            ("περαστώ", "περαστ"),
            ("περαστείς", "περαστ"),
            ("περαστεί", "περαστ"),
            ("περασμένο", "περασμεν"),
            ("περασμένη", "περασμεν"),
            ("περασμένος", "περασμεν"),
            // -ώ/-άω,-ούσα/-άξω,-αξα
            ("πετώ", "πετ"),
            ("πετάω", "πετ"),
            ("πετούσα", "πετ"),
            ("πέταγα", "πετ"),
            ("πέτα", "πετ"),
            ("πετώντας", "πετ"),
            ("πετιέμαι", "πετ"),
            ("πετιόμουν", "πετ"),
            ("πέταξα", "πεταξ"),
            ("πετάξω", "πεταξ"),
            ("πέταξε", "πεταξ"),
            ("πετάξει", "πεταξ"),
            ("πετάχτηκα", "πεταχτ"),
            ("πεταχτώ", "πεταχτ"),
            ("πεταχτείς", "πεταχτ"),
            ("πεταχτεί", "πεταχτ"),
            ("πεταμένο", "πεταμεν"),
            ("πεταμένη", "πεταμεν"),
            ("πεταμένος", "πεταμεν"),
            // -ώ/-άω,-ούσα / -έσω,-εσα
            ("καλώ", "καλ"),
            ("καλούσα", "καλ"),
            ("καλείς", "καλ"),
            ("καλώντας", "καλ"),
            ("καλούμαι", "καλ"),
            // pass. imperfect /imp. progressive doesnt conflate
            ("καλούμουν", "καλουμ"),
            ("καλείσαι", "καλεισα"),
            ("καλέστηκα", "καλεστ"),
            ("καλεστώ", "καλεστ"),
            ("καλεστείς", "καλεστ"),
            ("καλεστεί", "καλεστ"),
            ("καλεσμένο", "καλεσμεν"),
            ("καλεσμένη", "καλεσμεν"),
            ("καλεσμένος", "καλεσμεν"),
            ("φορώ", "φορ"),
            ("φοράω", "φορ"),
            ("φορούσα", "φορ"),
            ("φόραγα", "φορ"),
            ("φόρα", "φορ"),
            ("φορώντας", "φορ"),
            ("φοριέμαι", "φορ"),
            ("φοριόμουν", "φορ"),
            ("φοριέσαι", "φορ"),
            ("φόρεσα", "φορεσ"),
            ("φορέσω", "φορεσ"),
            ("φόρεσε", "φορεσ"),
            ("φορέσει", "φορεσ"),
            ("φορέθηκα", "φορεθ"),
            ("φορεθώ", "φορεθ"),
            ("φορεθείς", "φορεθ"),
            ("φορεθεί", "φορεθ"),
            ("φορεμένο", "φορεμεν"),
            ("φορεμένη", "φορεμεν"),
            ("φορεμένος", "φορεμεν"),
            // -ώ/-άω,-ούσα / -ήσω,-ησα
            ("κρατώ", "κρατ"),
            ("κρατάω", "κρατ"),
            ("κρατούσα", "κρατ"),
            ("κράταγα", "κρατ"),
            ("κράτα", "κρατ"),
            ("κρατώντας", "κρατ"),
            ("κράτησα", "κρατ"),
            ("κρατήσω", "κρατ"),
            ("κράτησε", "κρατ"),
            ("κρατήσει", "κρατ"),
            ("κρατούμαι", "κρατ"),
            ("κρατιέμαι", "κρατ"),
            // this imperfect form doesnt conflate
            ("κρατούμουν", "κρατουμ"),
            ("κρατιόμουν", "κρατ"),
            // this imp. prog form doesnt conflate
            ("κρατείσαι", "κρατεισα"),
            ("κρατήθηκα", "κρατ"),
            ("κρατηθώ", "κρατ"),
            ("κρατηθείς", "κρατ"),
            ("κρατηθεί", "κρατ"),
            ("κρατήσου", "κρατ"),
            ("κρατημένο", "κρατημεν"),
            ("κρατημένη", "κρατημεν"),
            ("κρατημένος", "κρατημεν"),
            // -.μαι,-.μουν / -.ώ,-.ηκα
            ("κοιμάμαι", "κοιμ"),
            ("κοιμόμουν", "κοιμ"),
            ("κοιμάσαι", "κοιμ"),
            ("κοιμήθηκα", "κοιμ"),
            ("κοιμηθώ", "κοιμ"),
            ("κοιμήσου", "κοιμ"),
            ("κοιμηθεί", "κοιμ"),
            ("κοιμισμένο", "κοιμισμεν"),
            ("κοιμισμένη", "κοιμισμεν"),
            ("κοιμισμένος", "κοιμισμεν"),
            // testExceptions
            ("καθεστώτα", "καθεστ"),
            ("καθεστώτος", "καθεστ"),
            ("καθεστώς", "καθεστ"),
            ("καθεστώτων", "καθεστ"),
            ("χουμε", "χουμ"),
            ("χουμ", "χουμ"),
            ("υποταγεσ", "υποταγ"),
            ("υποταγ", "υποταγ"),
            ("εμετε", "εμετ"),
            ("εμετ", "εμετ"),
            ("αρχοντασ", "αρχοντ"),
            ("αρχοντων", "αρχοντ"),
        ];
        for (input, expected) in cases {
            let tokens = chain.analyze(input).tokens;
            assert_eq!(tokens.len(), 1, "one term for {input:?}");
            let mut term: Vec<u16> = tokens[0].term.encode_utf16().collect();
            stem(&mut term);
            assert_eq!(String::from_utf16(&term).unwrap(), *expected, "stem of {input}");
        }
        // testEmptyTerm (a keyword tokenizer, no lower-casing)
        let mut empty = Vec::new();
        stem(&mut empty);
        assert!(empty.is_empty());
    }
}
