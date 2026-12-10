//! UI tests for right-to-left (Hebrew) text in the interface: the rename field and toasts.

use super::*;

fn texts(s: &Sim) -> Vec<String> {
    s.shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::Text(t) => Some(t.galley.text().to_string()),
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
            egui::Shape::Text(t) if t.galley.text() == text => {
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
