//! Right-to-left labels (Hebrew, Arabic) in the egui interface, which lays text out left to right.
//!
//! egui shapes every run of one font with harfrust, and harfrust reverses a run written in a
//! right-to-left script by itself. A Hebrew word therefore comes out right, but the words of a
//! label, and the spaces, digits and brackets between them, stay in left-to-right order.
//! [`display`] reorders a label with the Unicode bidi algorithm for painting, and leaves every run
//! of right-to-left script in its logical order for the shaper to reverse.
//!
//! The result is for painting only: never store it, compare it or edit it.

use std::borrow::Cow;
use std::ops::Range;

use unicode_bidi::BidiInfo;
use unicode_segmentation::UnicodeSegmentation;

/// A character of a right-to-left script block (Hebrew, Arabic, Syriac, Thaana, NKo, Samaritan,
/// Mandaic and their presentation forms). The UI font has none of these, so they come from a
/// fallback font and egui shapes each unbroken stretch of them as one run that harfrust reverses.
fn rtl_script(c: char) -> bool {
    matches!(c as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF)
}

/// True when `s` has right-to-left script, so [`display`] would change it.
pub fn has_rtl(s: &str) -> bool {
    s.chars().any(rtl_script)
}

/// True when a one-line `s` reads right to left as a whole (its first strong letter is Hebrew or
/// Arabic, say).
pub fn base_rtl(s: &str) -> bool {
    BidiInfo::new(s, None).paragraphs.first().is_some_and(|p| p.level.is_rtl())
}

/// The graphemes of a one-line `s` from left to right on screen: each as its range of char
/// indices (the units of egui's text cursor) and whether it sits in right-to-left text.
pub fn visual_graphemes(s: &str) -> Vec<(Range<usize>, bool)> {
    let mut char_of_byte = vec![0usize; s.len() + 1];
    let mut n = 0;
    for (b, c) in s.char_indices() {
        char_of_byte[b..b + c.len_utf8()].fill(n);
        n += 1;
    }
    char_of_byte[s.len()] = n;
    let info = BidiInfo::new(s, None);
    let mut out = Vec::new();
    for para in &info.paragraphs {
        let (levels, runs) = info.visual_runs(para, para.range.clone());
        for run in runs {
            let rtl = levels[run.start].is_rtl();
            let graphemes = s[run.clone()].grapheme_indices(true).map(|(at, g)| {
                let b = run.start + at;
                (char_of_byte[b]..char_of_byte[b + g.len()], rtl)
            });
            if rtl {
                out.extend(graphemes.rev());
            } else {
                out.extend(graphemes);
            }
        }
    }
    out
}

/// `s` in the order to hand to egui so that it reads right on screen. Text without any
/// right-to-left script is returned as it is.
pub fn display(s: &str) -> Cow<'_, str> {
    if !has_rtl(s) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    for (i, line) in s.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        push_line(&mut out, line);
    }
    Cow::Owned(out)
}

fn push_line(out: &mut String, line: &str) {
    if line.is_empty() {
        return;
    }
    let info = BidiInfo::new(line, None);
    for para in &info.paragraphs {
        let (levels, runs) = info.visual_runs(para, para.range.clone());
        for run in runs {
            push_run(out, &line[run.clone()], levels[run.start].is_rtl());
        }
    }
}

/// One level run, already in its place on the line. A right-to-left run lists its pieces from the
/// right; a stretch of right-to-left script inside it stays logical (the shaper reverses it), and
/// brackets are mirrored. In a left-to-right run (Arabic-Indic digits, say) such a stretch is
/// reversed ahead of time, so the shaper's reversal puts it back in reading order.
fn push_run(out: &mut String, text: &str, rtl: bool) {
    let mut pieces: Vec<(bool, &str)> = Vec::new();
    let mut start = None;
    for (at, g) in text.grapheme_indices(true) {
        let script = g.chars().next().is_some_and(rtl_script);
        match (script, start) {
            (true, None) => start = Some(at),
            (false, Some(s)) => {
                pieces.push((true, &text[s..at]));
                start = None;
                pieces.push((false, g));
            }
            (false, None) => pieces.push((false, g)),
            (true, Some(_)) => {}
        }
    }
    if let Some(s) = start {
        pieces.push((true, &text[s..]));
    }
    if rtl {
        for (script, piece) in pieces.into_iter().rev() {
            if script {
                out.push_str(piece);
            } else {
                push_mirrored(out, piece);
            }
        }
    } else {
        for (script, piece) in pieces {
            if script {
                piece.graphemes(true).rev().for_each(|g| out.push_str(g));
            } else {
                out.push_str(piece);
            }
        }
    }
}

/// A grapheme shown inside right-to-left text: paired punctuation faces the other way.
fn push_mirrored(out: &mut String, g: &str) {
    let mut chars = g.chars();
    let mirrored = match (chars.next(), chars.next()) {
        (Some(c), None) => match c {
            '(' => Some(')'),
            ')' => Some('('),
            '[' => Some(']'),
            ']' => Some('['),
            '{' => Some('}'),
            '}' => Some('{'),
            '<' => Some('>'),
            '>' => Some('<'),
            '«' => Some('»'),
            '»' => Some('«'),
            '‹' => Some('›'),
            '›' => Some('‹'),
            _ => None,
        },
        _ => None,
    };
    match mirrored {
        Some(c) => out.push(c),
        None => out.push_str(g),
    }
}

#[cfg(test)]
mod tests {
    use super::{base_rtl, display, has_rtl, visual_graphemes};
    use std::borrow::Cow;

    #[test]
    fn visual_graphemes_run_left_to_right_on_screen() {
        // "אב 12": the digits keep their order, at the left of the Hebrew.
        let v = visual_graphemes("אב 12");
        let order: Vec<_> = v.iter().map(|(r, rtl)| (r.start, *rtl)).collect();
        assert_eq!(order, [(3, false), (4, false), (2, true), (1, true), (0, true)]);
        // A point stays in its letter's grapheme.
        assert_eq!(visual_graphemes("שָׁ")[0].0, 0..3);
        assert!(visual_graphemes("").is_empty());
        assert_eq!(visual_graphemes("ab").iter().map(|(r, _)| r.clone()).collect::<Vec<_>>(), [0..1, 1..2]);
    }

    #[test]
    fn direction_checks() {
        assert!(has_rtl("Header כותרת") && !has_rtl("Header"));
        assert!(base_rtl("כותרת Header") && !base_rtl("Header כותרת") && !base_rtl(""));
    }

    #[test]
    fn text_without_right_to_left_script_is_untouched() {
        assert!(matches!(display("Style Guide (v2)"), Cow::Borrowed("Style Guide (v2)")));
        assert!(matches!(display(""), Cow::Borrowed("")));
    }

    #[test]
    fn hebrew_words_swap_places_but_each_word_stays_logical() {
        // The shaper reverses each word; only the word order is ours to fix.
        assert_eq!(display("שלום עולם"), "עולם שלום");
        assert_eq!(display("כפתור ראשי גדול"), "גדול ראשי כפתור");
    }

    #[test]
    fn digits_and_latin_keep_reading_left_to_right() {
        assert_eq!(display("כותרת 12"), "12 כותרת");
        assert_eq!(display("כפתור Primary"), "Primary כפתור");
        assert_eq!(display("כפתור Primary Large"), "Primary Large כפתור");
    }

    #[test]
    fn a_left_to_right_label_keeps_its_order() {
        assert_eq!(display("Header כותרת ראשית"), "Header ראשית כותרת");
        assert_eq!(display("Frame 1 שלום"), "Frame 1 שלום");
    }

    #[test]
    fn brackets_are_mirrored_in_right_to_left_text() {
        assert_eq!(display("(שלום)"), "(שלום)");
        assert_eq!(display("כפתור (ראשי)"), "(ראשי) כפתור");
    }

    #[test]
    fn an_ellipsis_from_eliding_lands_on_the_left() {
        assert_eq!(display("שלום עולם…"), "…עולם שלום");
    }

    #[test]
    fn points_and_marks_stay_with_their_letter() {
        assert_eq!(display("שָׁלוֹם עוֹלָם"), "עוֹלָם שָׁלוֹם");
    }

    #[test]
    fn lines_are_reordered_one_by_one() {
        assert_eq!(display("שלום עולם\nא ב"), "עולם שלום\nב א");
    }

    #[test]
    fn arabic_indic_digits_are_pre_reversed_for_the_shaper() {
        // The digits sit at an even level (left to right), but harfrust reverses any Arabic run.
        assert_eq!(display("رقم ١٢٣"), "٣٢١ رقم");
    }
}
