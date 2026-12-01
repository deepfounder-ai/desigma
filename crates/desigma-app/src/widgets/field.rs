//! Text and numeric input fields.

use super::*;
use egui::text::{CCursor, CCursorRange};
use egui::{Align, Margin, TextEdit};

#[derive(Clone, Copy)]
pub enum Prefix {
    None,
    Text(&'static str),
    Icon(Icon),
}

/// Single-line editable text rendered in `rect` (no chrome; see `field_bg`).
/// Returns the committed text when editing ends (Enter / focus loss).
pub fn edit_text(ui: &mut Ui, rect: Rect, id: Id, display: &str, font: FontId, color: Color32, pad_x: f32) -> Option<String> {
    edit_text_hint(ui, rect, id, display, font, color, pad_x, None)
}

/// Like [`edit_text`], with a hint (placeholder or "Mixed") shown while the text is empty.
///
/// Idle text is painted by us, on the exact baseline and elided with an ellipsis so it
/// never overflows; the egui `TextEdit` only draws it while it has focus.
#[allow(clippy::too_many_arguments)]
pub fn edit_text_hint(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    display: &str,
    font: FontId,
    color: Color32,
    pad_x: f32,
    hint: Option<(&str, Color32)>,
) -> Option<String> {
    let focused = ui.memory(|m| m.has_focus(id));
    let mut buf = if focused { ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| display.to_string()) } else { display.to_string() };
    let te = TextEdit::singleline(&mut buf)
        .id(id)
        .font(font.clone())
        .text_color(if focused { color } else { Color32::TRANSPARENT })
        .frame(egui::Frame::NONE)
        .margin(Margin::symmetric(pad_x as i8, 0))
        .vertical_align(Align::Center)
        .min_size(rect.size())
        .desired_width(rect.width());
    let out = ui.put(rect, te);
    if out.gained_focus() {
        let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(buf.chars().count()))));
        state.store(ui.ctx(), id);
    }
    if out.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, buf.clone()));
    }
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    if buf.is_empty() {
        if let Some((h, hc)) = hint {
            super::text_on_baseline(&p, rect.left() + pad_x, super::centered_baseline(rect, &font), h, font.clone(), hc);
        }
    } else if !focused {
        super::field_text(&p, rect, pad_x, pad_x, &buf, font, color);
    }
    if out.lost_focus() {
        ui.data_mut(|d| d.remove_temp::<String>(id));
        let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if !esc && buf != display {
            return Some(buf);
        }
    }
    None
}

pub(crate) fn parse_number(s: &str) -> Option<f32> {
    let t = s.trim().trim_end_matches(['%', '°']).trim_end_matches("px").trim();
    t.parse::<f32>().ok().or_else(|| eval_simple(t))
}

/// Tiny `a+b`, `a-b`, `a*b`, `a/b` evaluator so users can type "100/2".
fn eval_simple(s: &str) -> Option<f32> {
    for (i, ch) in s.char_indices().skip(1) {
        if matches!(ch, '+' | '-' | '*' | '/') {
            let a: f32 = s[..i].trim().parse().ok()?;
            let b: f32 = s[i + 1..].trim().parse().ok()?;
            return Some(match ch {
                '+' => a + b,
                '-' => a - b,
                '*' => a * b,
                _ => {
                    if b == 0.0 {
                        return None;
                    }
                    a / b
                }
            });
        }
    }
    None
}

/// Context-data key holding the `Id` of the currently focused numeric field (if any),
/// so scrollable panels (`panels::wheel_scroll`) yield the scroll wheel while it is active.
pub const NUM_FOCUSED_ID: &str = "desigma-num-focused-id";

/// Context-data key that is true while a scrub drag has locked/hidden the viewport cursor.
const SCRUB_GRABBED: &str = "desigma-scrub-grabbed";

/// Key used to store accumulated fractional wheel lines for a focused numeric field.
const WHEEL_ACC_KEY: &str = "wheel-acc";

/// Context-data key storing the deadline (`f64` seconds) until which a wheel-edited
/// numeric field keeps the scrub/autosave-pause window active.
const WHEEL_SCRUB_UNTIL: &str = "desigma-wheel-scrub-until";

/// True when `ctx` currently has a focused numeric field.
pub fn any_num_focused(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<Id>(Id::new(NUM_FOCUSED_ID))).is_some_and(|fid| ctx.memory(|m| m.focused() == Some(fid)))
}

/// True while a focused numeric field is within its 2000ms post-wheel scrub window.
pub(crate) fn wheel_scrub_active(ctx: &egui::Context, now: f64) -> bool {
    any_num_focused(ctx) && ctx.data(|d| d.get_temp::<f64>(Id::new(WHEEL_SCRUB_UNTIL))).is_some_and(|until| now < until)
}

/// Clears any active scrub cursor grab/visibility lock on the viewport.
pub(crate) fn release_scrub_cursor(ctx: &egui::Context) {
    let grabbed_id = Id::new(SCRUB_GRABBED);
    if ctx.data(|d| d.get_temp::<bool>(grabbed_id)).unwrap_or(false) {
        ctx.data_mut(|d| d.insert_temp(grabbed_id, false));
        ctx.send_viewport_cmd(egui::ViewportCommand::CursorGrab(egui::CursorGrab::None));
        ctx.send_viewport_cmd(egui::ViewportCommand::CursorVisible(true));
    }
}

/// Numeric field with a prefix label/icon. `value == None` shows "Mixed".
///
/// Figma UI3 (`ui-spec.json` `input_fields`): prefix letter or 16px icon at x+8 in
/// `text_secondary`, value at x+24 (x+8 without a prefix), suffix right after the value
/// in `text_secondary`. Integers print without decimals, other values with at most two.
pub fn num_field(ui: &mut Ui, rect: Rect, key: impl crate::widgets::Key, prefix: Prefix, value: Option<f32>, suffix: &str) -> Option<f32> {
    #[cfg(test)]
    ui.ctx().data_mut(|d| d.insert_temp(Id::new(("field-rect", format!("{key:?}"))), rect));
    let id = ui.id().with(("num", key));
    let display = value.map(fmt_num).unwrap_or_default();
    let has_prefix = !matches!(prefix, Prefix::None);
    let pw = if has_prefix { theme::FIELD_PREFIX_W } else { 0.0 };
    field_bg(ui, rect, id);
    let p = ui.painter().clone();
    match prefix {
        Prefix::None => {}
        Prefix::Text(s) => {
            // 8px in; the value starts 24px in.
            super::field_text(
                &p,
                rect,
                theme::FIELD_PREFIX_X,
                rect.width() - theme::FIELD_PREFIX_X - theme::FIELD_PREFIX_ICON,
                s,
                theme::font_body(),
                theme::TEXT_SECONDARY,
            );
        }
        Prefix::Icon(i) => {
            let slot = Rect::from_min_size(
                Pos2::new(rect.left() + theme::FIELD_PREFIX_X, rect.center().y - theme::FIELD_PREFIX_GLYPH / 2.0),
                Vec2::splat(theme::FIELD_PREFIX_GLYPH),
            );
            super::paint_icon_in(&p, slot, i, theme::FIELD_PREFIX_GLYPH, theme::TEXT_SECONDARY);
        }
    }
    let scrubbed_prefix =
        if has_prefix { scrub_drag(ui, Rect::from_min_size(rect.min, egui::vec2(pw, rect.height())), id.with("scrub"), value, false).0 } else { None };
    // The suffix is drawn after the value, so the edit area stops short of it.
    let font = theme::font_body();
    let suffix_w = if suffix.is_empty() {
        0.0
    } else {
        super::text_width(&p, suffix.trim_start(), &font) + if suffix.starts_with(' ') { theme::FIELD_SUFFIX_GAP } else { 0.0 }
    };
    let text_rect = Rect::from_min_max(Pos2::new(rect.left() + pw, rect.top()), Pos2::new((rect.right() - suffix_w).max(rect.left() + pw), rect.bottom()));
    let hint = Some(("Mixed", theme::TEXT_SECONDARY));
    let pad = if has_prefix { 0.0 } else { theme::FIELD_PLAIN_X };
    let edited = numeric_edit(ui, text_rect, text_rect, id, value, pad, hint);
    if !suffix.is_empty() && (value.is_some() || ui.memory(|m| m.has_focus(id))) {
        let shown = if ui.memory(|m| m.has_focus(id)) { ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| display.clone()) } else { display.clone() };
        let x = text_rect.left() + pad + super::text_width(&p, &shown, &font) + if suffix.starts_with(' ') { theme::FIELD_SUFFIX_GAP } else { 0.0 };
        let b = super::centered_baseline(rect, &font);
        if x + suffix_w <= rect.right() + 0.5 {
            super::text_on_baseline(&p.with_clip_rect(rect), x, b, suffix.trim_start(), font, theme::TEXT_SECONDARY);
        }
    }
    edited.or(scrubbed_prefix)
}

/// Core numeric field behavior shared by `num_field` and custom-chromed scalar inputs:
/// - Unfocused: horizontal drag-scrubbing (`ResizeHorizontal`, infinite `CursorGrab::Locked`), click-to-focus.
/// - Focused: `TextEdit` typing/selection + focus-gated scroll-wheel adjustment (`x1`, `Shift` `x10`, `Alt` `x0.1`).
pub fn numeric_edit(ui: &mut Ui, interact_rect: Rect, text_rect: Rect, id: Id, value: Option<f32>, pad: f32, hint: Option<(&str, Color32)>) -> Option<f32> {
    let display = value.map(fmt_num).unwrap_or_default();
    let focused = ui.memory(|m| m.has_focus(id));
    if focused {
        // Reconcile if the caller clamped our last wheel-emitted value.
        if let Some(sent) = ui.data(|d| d.get_temp::<f32>(id.with("wheel-sent"))) {
            ui.data_mut(|d| d.remove_temp::<f32>(id.with("wheel-sent")));
            if let Some(cur) = value {
                if (cur - sent).abs() > 1e-2 {
                    ui.data_mut(|d| d.insert_temp(id, fmt_num(cur)));
                }
            }
        }
        ui.ctx().data_mut(|d| d.insert_temp(Id::new(NUM_FOCUSED_ID), id));
        let wheeled = wheel_adjust(ui, id, value);
        let committed = edit_text_hint(ui, text_rect, id, &display, theme::font_body(), theme::TEXT, pad, hint);
        return committed.and_then(|s| parse_number(&s)).or(wheeled);
    }

    // Unfocused: paint idle text / hint and handle click-to-focus + horizontal drag-scrub.
    let p = ui.painter().with_clip_rect(text_rect.intersect(ui.clip_rect()));
    let font = theme::font_body();
    if display.is_empty() {
        if let Some((h, hc)) = hint {
            super::text_on_baseline(&p, text_rect.left() + pad, super::centered_baseline(text_rect, &font), h, font, hc);
        }
    } else {
        super::field_text(&p, text_rect, pad, pad, &display, font, theme::TEXT);
    }
    let (scrubbed, clicked) = scrub_drag(ui, interact_rect, id.with("body-scrub"), value, true);
    if clicked {
        ui.memory_mut(|m| m.request_focus(id));
        let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(display.chars().count()))));
        state.store(ui.ctx(), id);
        ui.ctx().request_repaint();
    }
    scrubbed
}

/// Adjusts a focused numeric field from mouse-wheel events (`x1`, `Shift` `x10`, `Alt` `x0.1`).
fn wheel_adjust(ui: &mut Ui, id: Id, value: Option<f32>) -> Option<f32> {
    let (lines, shift, alt) = ui.input(|i| {
        let mut lines = 0.0f32;
        for ev in &i.events {
            if let egui::Event::MouseWheel { unit, delta, .. } = ev {
                lines += match unit {
                    egui::MouseWheelUnit::Line => delta.y,
                    egui::MouseWheelUnit::Page => delta.y * 10.0,
                    egui::MouseWheelUnit::Point => delta.y / 20.0,
                };
            }
        }
        (lines, i.modifiers.shift, i.modifiers.alt)
    });
    if lines == 0.0 {
        return None;
    }
    let acc_id = id.with(WHEEL_ACC_KEY);
    let mut acc = ui.data(|d| d.get_temp::<f32>(acc_id)).unwrap_or(0.0) + lines;
    let steps = acc.trunc();
    acc -= steps;
    ui.data_mut(|d| d.insert_temp(acc_id, acc));
    if steps == 0.0 {
        return None;
    }
    let cur = ui.data(|d| d.get_temp::<String>(id)).and_then(|s| parse_number(&s)).or(value).unwrap_or(0.0);
    let step = if shift && !alt {
        10.0
    } else if alt && !shift {
        0.1
    } else {
        1.0
    };
    let raw = cur + steps * step;
    let next = if alt && !shift { (raw * 10.0).round() / 10.0 } else { raw };
    let text = fmt_num(next);
    let now = ui.input(|i| i.time);
    ui.data_mut(|d| {
        d.insert_temp(id, text.clone());
        d.insert_temp(id.with("wheel-sent"), next);
        d.insert_temp(Id::new(SCRUB_FLAG), true);
        d.insert_temp(Id::new(WHEEL_SCRUB_UNTIL), now + 2.0);
    });
    let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(text.chars().count()))));
    state.store(ui.ctx(), id);
    ui.ctx().request_repaint();
    Some(next)
}

/// Context-data key that is true while any numeric label is being scrubbed;
/// the app snapshots the document on its rising edge and folds all edits
/// made during the drag into one undo step on its falling edge.
pub const SCRUB_FLAG: &str = "desigma-scrub-active";

/// Horizontal scrubbing (`1` unit/px, `Shift` `x10`, `Alt` `x0.1`) with infinite `CursorGrab::Locked`.
/// When `allow_click` is true, returns `(_, true)` on a plain click without dragging.
fn scrub_drag(ui: &mut Ui, rect: Rect, sid: Id, value: Option<f32>, allow_click: bool) -> (Option<f32>, bool) {
    let sense = if allow_click { Sense::click_and_drag() } else { Sense::drag() };
    let resp = ui.interact(rect, sid, sense);
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    let flag = Id::new(SCRUB_FLAG);
    let grabbed_id = Id::new(SCRUB_GRABBED);
    if resp.drag_started() {
        ui.ctx().data_mut(|d| {
            d.insert_temp(flag, true);
            d.insert_temp(grabbed_id, true);
            d.insert_temp(sid, (value.unwrap_or(0.0), 0.0f32, f32::NAN));
        });
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::CursorGrab(egui::CursorGrab::Locked));
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::CursorVisible(false));
        ui.ctx().request_repaint();
    }
    let mut out = None;
    if resp.dragged() {
        let (dx, shift, alt) = ui.input(|i| {
            let delta_x = i.pointer.delta().x;
            let dx = i.pointer.motion().map(|m| m.x).filter(|x| *x != 0.0 || delta_x == 0.0).unwrap_or(delta_x);
            (dx, i.modifiers.shift, i.modifiers.alt)
        });
        let (start, acc, last) = ui.ctx().data(|d| d.get_temp::<(f32, f32, f32)>(sid)).unwrap_or((value.unwrap_or(0.0), 0.0, f32::NAN));
        let mult = if shift && !alt {
            10.0
        } else if alt && !shift {
            0.1
        } else {
            1.0
        };
        let acc = acc + dx * mult;
        let v = if alt && !shift { ((start + acc) * 10.0).round() / 10.0 } else { start + acc.round() };
        let zero_step = if alt && !shift { acc.abs() < 0.05 } else { acc.round() == 0.0 };
        // Defer the first emission by one frame so `App::scrub_sync` snapshots `doc` before any edit.
        if !resp.drag_started() && v != last && !(last.is_nan() && zero_step) {
            out = Some(v);
        }
        ui.ctx().data_mut(|d| d.insert_temp(sid, (start, acc, if out.is_some() { v } else { last })));
    }
    if resp.drag_stopped() {
        ui.ctx().data_mut(|d| d.insert_temp(flag, false));
        release_scrub_cursor(ui.ctx());
    }
    (out, allow_click && resp.clicked())
}

/// Paints the standard field background with hover/focus border.
pub fn field_bg(ui: &Ui, rect: Rect, id: Id) {
    let focused = ui.memory(|m| m.has_focus(id));
    let hovered = ui.rect_contains_pointer(rect);
    ui.painter().rect_filled(rect, theme::cr(theme::RADIUS_MEDIUM), theme::BG_SECONDARY);
    if focused {
        ui.painter().rect_stroke(rect, theme::cr(theme::RADIUS_MEDIUM), Stroke::new(1.0, theme::BORDER_SELECTED), StrokeKind::Inside);
    } else if hovered {
        ui.painter().rect_stroke(rect, theme::cr(theme::RADIUS_MEDIUM), Stroke::new(1.0, theme::BORDER), StrokeKind::Inside);
    }
}

/// Plain text field with standard background; returns committed text.
pub fn text_input(ui: &mut Ui, rect: Rect, key: impl crate::widgets::Key, display: &str) -> Option<String> {
    text_input_ph(ui, rect, key, display, "")
}

/// [`text_input`] with a placeholder (in `text_tertiary`) shown while empty.
pub fn text_input_ph(ui: &mut Ui, rect: Rect, key: impl crate::widgets::Key, display: &str, placeholder: &str) -> Option<String> {
    let id = ui.id().with(("txt", key));
    field_bg(ui, rect, id);
    let hint = (!placeholder.is_empty()).then_some((placeholder, theme::TEXT_TERTIARY));
    edit_text_hint(ui, rect, id, display, theme::font_body(), theme::TEXT, theme::FIELD_PLAIN_X, hint)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_numbers_and_expressions() {
        assert_eq!(parse_number("12"), Some(12.0));
        assert_eq!(parse_number(" 12.5% "), Some(12.5));
        assert_eq!(parse_number("90°"), Some(90.0));
        assert_eq!(parse_number("100/2"), Some(50.0));
        assert_eq!(parse_number("10+5"), Some(15.0));
        assert_eq!(parse_number("-4"), Some(-4.0));
        assert_eq!(parse_number("abc"), None);
        assert_eq!(parse_number("1/0"), None);
    }
}
