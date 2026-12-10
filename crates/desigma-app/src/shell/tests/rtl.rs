//! UI tests for right-to-left (Hebrew) text in the interface: the rename field and toasts.

use super::*;

/// False for text painted in a transparent color, as a `TextEdit` paints its text while we draw it.
fn visible(t: &egui::epaint::TextShape) -> bool {
    let shown = |c: egui::Color32| if c == egui::Color32::PLACEHOLDER { t.fallback_color.a() > 0 } else { c.a() > 0 };
    t.opacity_factor > 0.0 && t.override_text_color.map_or_else(|| t.galley.job.sections.iter().any(|s| shown(s.format.color)), |c| c.a() > 0)
}

/// The visible texts of the last frame.
fn texts(s: &Sim) -> Vec<String> {
    s.shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::Text(t) if visible(t) => Some(t.galley.text().to_string()),
            _ => None,
        })
        .collect()
}

/// The focused text field's cursor: (primary, secondary) char indices.
fn cursor(s: &Sim) -> (usize, usize) {
    let id = s.ctx.memory(|m| m.focused()).expect("a focused field");
    let r = egui::TextEdit::load_state(&s.ctx, id).and_then(|st| st.cursor.char_range()).expect("a cursor");
    (usize::from(r.primary.index), usize::from(r.secondary.index))
}

/// Where the reordered Hebrew text was painted: (left, right, centre y).
fn painted(s: &Sim, text: &str) -> (f32, f32, f32) {
    s.shapes
        .iter()
        .find_map(|c| match &c.shape {
            egui::Shape::Text(t) if t.galley.text() == text && visible(t) => {
                let r = t.galley.rect.translate(t.pos.to_vec2());
                Some((r.left(), r.right(), r.center().y))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("{text:?} was not painted: {:?}", texts(s)))
}

/// A window with the Hebrew and Arabic test fonts, so text is shaped as in the app.
fn sim() -> Sim {
    let mut s = Sim::new();
    crate::widgets::bidi::add_test_rtl_fonts(&s.ctx);
    s.frame(vec![]);
    s
}

/// `logical` is painted only in its reordered form `shown`, and at least `count` times.
fn painted_only_reordered(s: &Sim, logical: &str, shown: &str, count: usize) {
    let t = texts(s);
    assert!(!t.iter().any(|x| x == logical), "{logical:?} painted in logical order: {t:?}");
    assert!(t.iter().filter(|x| *x == shown).count() >= count, "{shown:?} painted fewer than {count} times: {t:?}");
}

fn start_renaming(s: &mut Sim, name: &str) -> NodeId {
    let id = s.by_name(name);
    s.shell.app.layers.renaming = Some(id);
    s.shell.app.layers.rename_started = false;
    s.frame(vec![]);
    s.frame(vec![]);
    id
}

#[test]
fn renaming_a_layer_in_hebrew_paints_it_right_to_left_and_saves_it_in_reading_order() {
    let mut s = sim();
    let card = start_renaming(&mut s, "Card");
    s.type_text("שלום עולם");
    // painted in screen order; the TextEdit's own left-to-right layout is not shown
    painted(&s, "עולם שלום");
    assert_eq!(cursor(&s), (9, 9));
    s.key(Key::Enter);
    assert_eq!(s.app().doc.get(card).unwrap().name, "שלום עולם");
}

#[test]
fn arrow_keys_follow_the_screen_in_hebrew_text() {
    let mut s = sim();
    start_renaming(&mut s, "Card");
    s.type_text("שלום עולם");
    s.key(Key::Home);
    assert_eq!(cursor(&s).0, 0);
    // the start of the text is at its right edge: Left walks forward through it
    s.key(Key::ArrowLeft);
    assert_eq!(cursor(&s).0, 1);
    s.key(Key::ArrowRight);
    assert_eq!(cursor(&s).0, 0);
}

#[test]
fn clicking_hebrew_text_puts_the_caret_where_it_was_clicked() {
    let mut s = sim();
    start_renaming(&mut s, "Card");
    s.type_text("שלום עולם");
    let (left, right, y) = painted(&s, "עולם שלום");
    s.click(Pos2::new(right - 1.0, y));
    assert_eq!(cursor(&s), (0, 0), "the right edge is the start of the text");
    s.click(Pos2::new(left + 1.0, y));
    assert_eq!(cursor(&s), (9, 9), "the left edge is its end");
    s.drag(Pos2::new(right - 1.0, y), Pos2::new(left + 1.0, y));
    assert_eq!(cursor(&s), (9, 0), "dragging across selects it all");
}

#[test]
fn arrow_keys_follow_the_screen_in_mixed_text_that_reads_left_to_right() {
    let mut s = sim();
    start_renaming(&mut s, "Card");
    // On screen: "Header " then the Hebrew word with its last letter (char 11) on the left.
    s.type_text("Header כותרת");
    s.key(Key::Home);
    let mut seen = Vec::new();
    for _ in 0..13 {
        s.key(Key::ArrowRight);
        seen.push(cursor(&s).0);
    }
    assert_eq!(seen, [1, 2, 3, 4, 5, 6, 7, 11, 10, 9, 8, 7, 7], "Right walks the Hebrew word from its left end");
    s.key(Key::ArrowLeft);
    assert_eq!(cursor(&s).0, 8, "and Left walks back");
    // Shift extends the selection on screen; a plain arrow collapses it to that side.
    s.key(Key::Home);
    s.mods = egui::Modifiers::SHIFT;
    for _ in 0..8 {
        s.key(Key::ArrowRight);
    }
    s.mods = egui::Modifiers::NONE;
    assert_eq!(cursor(&s), (11, 0));
    s.key(Key::ArrowLeft);
    assert_eq!(cursor(&s), (0, 0));
}

#[test]
fn ime_text_in_hebrew_is_painted_right_to_left_from_its_first_frame() {
    let mut s = sim();
    let card = start_renaming(&mut s, "Card");
    s.frame(vec![Event::Ime(egui::ImeEvent::Commit("שלום עולם".into()))]);
    assert!(!texts(&s).iter().any(|t| t == "שלום עולם"), "egui's left-to-right layout is never shown");
    painted(&s, "עולם שלום");
    s.key(Key::Enter);
    assert_eq!(s.app().doc.get(card).unwrap().name, "שלום עולם");
}

#[test]
fn the_ime_window_follows_the_painted_caret() {
    let mut s = sim();
    start_renaming(&mut s, "Card");
    s.type_text("שלום עולם");
    s.frame(vec![]);
    let (left, right, _) = painted(&s, "עולם שלום");
    let ime = s.ime.expect("the focused field places the IME");
    // The end of the text is at its left edge on screen, where egui's own layout has it on the right.
    assert!((ime.cursor_rect.left() - left).abs() < 1.5, "IME at {:?}, text {left}..{right}", ime.cursor_rect);
    s.key(Key::Home);
    let ime = s.ime.expect("the focused field places the IME");
    assert!((ime.cursor_rect.left() - right).abs() < 1.5, "IME at {:?}, text {left}..{right}", ime.cursor_rect);
}

#[test]
fn a_flow_flag_in_hebrew_reads_right_to_left() {
    let mut s = Sim::with(Options { tab: Some("prototype".into()), ..Default::default() });
    s.frame(vec![]);
    assert!(!s.app().doc.flows.is_empty(), "the sample has a flow");
    crate::widgets::bidi::add_test_rtl_fonts(&s.ctx);
    s.shell.app.doc.flows[0].name = "זרימה ראשית".into();
    s.frame(vec![]);
    s.frame(vec![]);
    painted_only_reordered(&s, "זרימה ראשית", "ראשית זרימה", 1);
}

#[test]
fn a_variant_property_name_in_hebrew_reads_right_to_left() {
    let mut s = sim();
    let main = s.by_name("Primary button");
    s.shell.app.selection = vec![main];
    s.shell.app.ui.variant_edit = Some(crate::app::VariantEdit {
        kind: crate::app::VariantEditKind::Rename { variant: main },
        values: vec![("גודל כפתור".into(), "Large".into())],
        error: None,
    });
    s.frame(vec![]);
    s.frame(vec![]);
    painted_only_reordered(&s, "גודל כפתור", "כפתור גודל", 1);
}

#[test]
fn dragging_an_asset_with_a_hebrew_name_shows_it_right_to_left() {
    let mut s = sim();
    let main = s.by_name("Primary button");
    s.shell.app.doc.get_mut(main).unwrap().name = "כפתור ראשי".into();
    s.shell.app.ui.rail = Some(crate::app::RailItem::Assets);
    for _ in 0..4 {
        s.frame(vec![]);
    }
    let row = s.rect_of("asset:כפתור ראשי");
    s.mv(row.center());
    s.button(true);
    s.mv(row.center() + Vec2::new(30.0, 6.0));
    s.mv(row.center() + Vec2::new(40.0, 8.0));
    assert_eq!(s.app().assets.drag, Some(main), "the row is being dragged");
    // the row and the ghost under the pointer
    painted_only_reordered(&s, "כפתור ראשי", "ראשי כפתור", 2);
    s.button(false);
}

#[test]
fn latin_text_is_edited_by_egui_as_before() {
    let mut s = sim();
    let card = start_renaming(&mut s, "Card");
    s.type_text("Hero");
    assert!(!texts(&s).iter().any(|t| t == "oreH"));
    s.key(Key::Home);
    s.key(Key::ArrowRight);
    assert_eq!(cursor(&s).0, 1);
    s.key(Key::Enter);
    assert_eq!(s.app().doc.get(card).unwrap().name, "Hero");
}

#[test]
fn a_toast_with_hebrew_reads_right_to_left() {
    let mut s = sim();
    s.shell.app.show_toast("Opened מדריך סגנון", false);
    s.frame(vec![]);
    painted(&s, "Opened סגנון מדריך");
}
