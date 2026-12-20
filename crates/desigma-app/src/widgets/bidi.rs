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
/// The Arabic letter mark sits in the Arabic block but is a [`bidi_control`].
fn rtl_script(c: char) -> bool {
    matches!(c as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF) && !bidi_control(c)
}

/// An invisible bidi formatting character: the left-to-right, right-to-left and Arabic letter
/// marks, the embeddings and overrides, and the isolates. They steer [`display`]'s reordering, but
/// no UI font draws them (they would show as boxes), so [`display`] leaves them out.
pub fn bidi_control(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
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

/// `s` in the order to hand to egui so that it reads right on screen, without its
/// [`bidi_control`] characters. Text without right-to-left script or bidi controls is returned as
/// it is.
pub fn display(s: &str) -> Cow<'_, str> {
    if !s.chars().any(|c| rtl_script(c) || bidi_control(c)) {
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
/// reversed ahead of time, so the shaper's reversal puts it back in reading order. Bidi controls
/// are dropped; one between two letters leaves them in one stretch, so Arabic stays joined.
fn push_run(out: &mut String, text: &str, rtl: bool) {
    let mut pieces: Vec<(bool, &str)> = Vec::new();
    let mut start = None;
    for (at, g) in text.grapheme_indices(true) {
        if g.chars().all(bidi_control) {
            continue;
        }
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
    // A stretch may hold bidi controls that sat between its letters.
    let shown = |g: &&str| !g.chars().all(bidi_control);
    if rtl {
        for (script, piece) in pieces.into_iter().rev() {
            if script {
                separate(out);
                piece.graphemes(true).filter(shown).for_each(|g| out.push_str(g));
            } else {
                push_mirrored(out, piece);
            }
        }
    } else {
        for (script, piece) in pieces {
            if script {
                separate(out);
                piece.graphemes(true).rev().filter(shown).for_each(|g| out.push_str(g));
            } else {
                out.push_str(piece);
            }
        }
    }
}

/// Zero-width space: Inter has it, so egui shapes it on its own and it splits the run around it.
const ZWSP: char = '\u{200B}';

/// Called before a stretch of right-to-left script is appended. Where it would touch the stretch
/// before it (an Arabic word and the Arabic-Indic digits written against it sit at different
/// levels, so they come out as two stretches), both would come from the same fallback font with
/// nothing between them, and harfrust would shape and reverse them as one run. A zero-width space
/// keeps them in two runs.
fn separate(out: &mut String) {
    if out.chars().next_back().is_some_and(rtl_script) {
        out.push(ZWSP);
    }
}

/// A grapheme shown inside right-to-left text: a character with a mirrored twin in Unicode
/// (brackets, quotation marks, `≤`) faces the other way.
fn push_mirrored(out: &mut String, g: &str) {
    let mut chars = g.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => out.push(unicode_bidi_mirroring::get_mirrored(c).unwrap_or(c)),
        _ => out.push_str(g),
    }
}

/// Noto Sans Hebrew and Noto Sans Arabic, cut down (see `fixtures/README.md`): tests load no system
/// fonts, so these stand in for the right-to-left fallback.
#[cfg(test)]
pub(crate) const TEST_FONTS: [(&str, &[u8]); 2] =
    [("test-hebrew", include_bytes!("fixtures/NotoSansHebrew-subset.ttf")), ("test-arabic", include_bytes!("fixtures/NotoSansArabic-subset.ttf"))];

/// Adds [`TEST_FONTS`] the way the app adds its system fallbacks. Takes effect at the next frame.
#[cfg(test)]
pub(crate) fn add_test_rtl_fonts(ctx: &egui::Context) {
    for (name, bytes) in TEST_FONTS {
        crate::theme::add_ui_fallback(ctx, name, bytes.to_vec());
    }
}

/// A context with Inter and [`TEST_FONTS`] loaded, ready to lay text out as the UI does.
#[cfg(test)]
pub(crate) fn test_fonts_ctx() -> egui::Context {
    let ctx = egui::Context::default();
    crate::theme::install_fonts(&ctx);
    add_test_rtl_fonts(&ctx);
    let _ = ctx.run_ui(egui::RawInput::default(), |_| {});
    ctx
}

/// Lays `s` out through egui with Inter and the test fonts, as the UI paints it.
#[cfg(test)]
mod shaping_tests {
    use super::{display, test_fonts_ctx as ctx};

    /// The chars of `painted` as egui shapes and places them, from left to right on screen. Zero-width
    /// glyphs (the separator, and the extra glyphs egui 0.35 adds to a right-to-left run) are left out.
    fn on_screen(ctx: &egui::Context, painted: &str) -> String {
        let g = ctx.fonts_mut(|f| f.layout_no_wrap(painted.to_string(), crate::theme::font_body(), egui::Color32::WHITE));
        let mut glyphs: Vec<(f32, char)> =
            g.rows.iter().flat_map(|r| r.row.glyphs.iter().filter(|gl| gl.advance_width > 0.0).map(move |gl| (r.pos.x + gl.pos.x, gl.chr))).collect();
        glyphs.sort_by(|a, b| a.0.total_cmp(&b.0));
        glyphs.into_iter().map(|(_, c)| c).collect()
    }

    #[test]
    fn the_test_fonts_provide_the_glyphs() {
        let has = |ctx: &egui::Context| ctx.fonts_mut(|f| f.has_glyphs(&crate::theme::font_body(), "שלוםرقم١٢٣"));
        assert!(has(&ctx()), "shaped with real Hebrew and Arabic glyphs");
        let bare = egui::Context::default();
        crate::theme::install_fonts(&bare);
        let _ = bare.run_ui(egui::RawInput::default(), |_| {});
        assert!(!has(&bare), "without them Inter has none");
    }

    #[test]
    fn harfrust_reverses_each_single_font_run_and_nothing_else() {
        // The assumption `display` builds on: unreordered, each Hebrew word comes out reversed (right
        // to left) while the words stay in left-to-right order.
        let ctx = ctx();
        assert_eq!(on_screen(&ctx, "שלום עולם"), "םולש םלוע");
        // Two right-to-left stretches with nothing between them are one run, reversed as a whole.
        assert_eq!(on_screen(&ctx, "٣٢١رقم"), "مقر١٢٣");
    }

    #[test]
    fn labels_read_right_to_left_on_screen() {
        let ctx = ctx();
        for (text, screen) in [
            ("שלום עולם", "םלוע םולש"),
            ("כפתור (ראשי)", "(ישאר) רותפכ"),
            ("Header כותרת", "Header תרתוכ"),
            ("כותרת 12", "12 תרתוכ"),
            ("رقم ١٢٣", "١٢٣ مقر"),
            ("رقم١٢٣", "١٢٣مقر"),
        ] {
            assert_eq!(on_screen(&ctx, &display(text)), screen, "{text}");
        }
    }

    #[test]
    fn bidi_controls_paint_nothing() {
        let ctx = ctx();
        let width = |s: &str| ctx.fonts_mut(|f| f.layout_no_wrap(s.to_string(), crate::theme::font_body(), egui::Color32::WHITE)).size().x;
        for (text, plain) in [("\u{200F}שלום 12\u{200F}", "שלום 12"), ("Name\u{2067}שלום\u{2069}", "Nameשלום"), ("abc\u{200E}", "abc")] {
            let shown = display(text);
            assert_eq!(on_screen(&ctx, &shown), on_screen(&ctx, &display(plain)), "{text:?}");
            assert!((width(&shown) - width(&display(plain))).abs() < 0.5, "{text:?} takes no extra room");
        }
    }

    #[test]
    fn the_separator_takes_no_space() {
        let ctx = ctx();
        let width = |s: &str| ctx.fonts_mut(|f| f.layout_no_wrap(s.to_string(), crate::theme::font_body(), egui::Color32::WHITE)).size().x;
        let joined = width(&display("رقم١٢٣"));
        let apart = width("رقم") + width("١٢٣");
        assert!((joined - apart).abs() < 0.5, "{joined} vs {apart}");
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
    fn every_mirrored_character_of_unicode_faces_the_other_way() {
        // Beyond brackets: comparison signs and the like, from Unicode's mirroring table.
        assert_eq!(display("כפתור ≤ 5"), "5 ≥ כפתור");
        assert_eq!(display("שלום ⟨עולם⟩"), "⟨עולם⟩ שלום");
        // Left-to-right text keeps its characters.
        assert_eq!(display("a ≤ b שלום"), "a ≤ b שלום");
    }

    #[test]
    fn bidi_controls_are_left_out() {
        assert_eq!(display("abc\u{200E}"), "abc");
        assert_eq!(display("\u{200F}abc"), "abc");
        assert_eq!(display("שלום\u{200F} עולם"), "עולם שלום");
        // A control between letters keeps them in one stretch for the shaper (Arabic stays joined).
        assert_eq!(display("שלו\u{200F}ם עולם"), "עולם שלום");
        assert_eq!(display("رقم\u{061C}١٢"), "٢١\u{200B}رقم");
        // An isolate still steers the order: the Hebrew inside reads as its own run.
        assert_eq!(display("Name: \u{2067}שלום עולם\u{2069}!"), "Name: עולם שלום!");
        assert!(!has_rtl("\u{061C}"), "the Arabic letter mark is a control, not a letter");
        assert!(matches!(display("plain"), Cow::Borrowed("plain")));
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

    #[test]
    fn digits_written_against_a_word_are_kept_in_their_own_shaper_run() {
        // Without the zero-width space the shaper would reverse "٣٢١رقم" as one run.
        assert_eq!(display("رقم١٢٣"), "٣٢١\u{200B}رقم");
        assert_eq!(display("שלום١٢"), "٢١\u{200B}שלום");
        // Stretches with anything between them need no separator.
        for s in ["שלום עולם", "כפתור (ראשי)", "כותרת 12", "Header כותרת", "رقم ١٢٣"] {
            assert!(!display(s).contains('\u{200B}'), "{s}");
        }
    }
}
