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
    // egui edits right-to-left text in left-to-right order. While the text being edited has Hebrew or
    // Arabic, the TextEdit keeps the typing, clipboard and undo, and `paint_rtl_edit` draws the
    // text, the selection and the caret in screen order instead.
    // Text typed or pasted this frame counts too, so the first Hebrew letter is never drawn by egui.
    let incoming = || ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Text(t) | egui::Event::Paste(t) if super::bidi::has_rtl(t))));
    let rtl = focused && (super::bidi::has_rtl(&buf) || incoming());
    let style = ui.style().clone();
    let (sel_fill, caret) = (style.visuals.selection.bg_fill, style.visuals.text_cursor.stroke);
    if rtl {
        if super::bidi::base_rtl(&buf) {
            swap_arrow_keys(ui);
        }
        let v = &mut ui.style_mut().visuals;
        v.selection.bg_fill = Color32::TRANSPARENT;
        v.text_cursor.stroke.color = Color32::TRANSPARENT;
    }
    let te = TextEdit::singleline(&mut buf)
        .id(id)
        .font(font.clone())
        .text_color(if focused && !rtl { color } else { Color32::TRANSPARENT })
        .frame(egui::Frame::NONE)
        .margin(Margin::symmetric(pad_x as i8, 0))
        .vertical_align(Align::Center)
        .min_size(rect.size())
        .desired_width(rect.width());
    let out = ui.put(rect, te);
    if rtl {
        ui.set_style(style);
    }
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
    } else if rtl {
        paint_rtl_edit(ui, &p, &out, rect, id, pad_x, &buf, font, color, sel_fill, caret);
    }
    if out.lost_focus() {
        ui.data_mut(|d| {
            d.remove_temp::<String>(id);
            d.remove_temp::<f32>(id.with("rtl-scroll"));
            d.remove_temp::<usize>(id.with("rtl-anchor"));
        });
        let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if !esc && buf != display {
            return Some(buf);
        }
    }
    None
}

/// Left and Right follow the screen in text that reads right to left: egui moves the cursor through
/// the text, so the two keys trade places before the `TextEdit` sees them.
fn swap_arrow_keys(ui: &Ui) {
    ui.ctx().input_mut(|i| {
        for e in &mut i.events {
            if let egui::Event::Key { key, .. } = e {
                *key = match *key {
                    egui::Key::ArrowLeft => egui::Key::ArrowRight,
                    egui::Key::ArrowRight => egui::Key::ArrowLeft,
                    k => k,
                };
            }
        }
    });
}

/// A grapheme of the edited text: its char range, whether it sits in right-to-left text, and its
/// left and right edge on screen (relative to the galley).
type GraphemeBox = (std::ops::Range<usize>, bool, f32, f32);

/// The screen box of every grapheme of `text`, whose [`super::bidi::display`] form `g` is `width`
/// wide. Each grapheme is measured on its own and the widths are scaled to `width` (kerning). The
/// galley's glyphs are not used: egui 0.35 adds zero-width glyphs to a right-to-left run, so they
/// no longer match the chars one to one.
fn grapheme_boxes(p: &Painter, text: &str, font: &FontId, width: f32) -> Vec<GraphemeBox> {
    let chars: Vec<char> = text.chars().collect();
    let graphemes = super::bidi::visual_graphemes(text);
    let widths: Vec<f32> = graphemes.iter().map(|(r, _)| super::text_width(p, &chars[r.clone()].iter().collect::<String>(), font)).collect();
    let total: f32 = widths.iter().sum();
    let scale = if total > 0.0 { width / total } else { 1.0 };
    let mut x = 0.0;
    graphemes
        .into_iter()
        .zip(widths)
        .map(|((r, rtl), w)| {
            let left = x;
            x += w * scale;
            (r, rtl, left, x)
        })
        .collect()
}

/// Where the caret before char `k` stands: the leading edge of that grapheme (its right edge in
/// right-to-left text), or the trailing edge of the last one at the end of the text.
fn caret_x(boxes: &[GraphemeBox], k: usize) -> f32 {
    let lead = |&(_, rtl, l, r): &GraphemeBox| if rtl { r } else { l };
    let trail = |&(_, rtl, l, r): &GraphemeBox| if rtl { l } else { r };
    if let Some(b) = boxes.iter().find(|b| b.0.start == k) {
        return lead(b);
    }
    if let Some(b) = boxes.iter().find(|b| b.0.end == k) {
        return trail(b);
    }
    boxes.iter().find(|b| b.0.contains(&k)).map(lead).unwrap_or(0.0)
}

/// The caret position (char index) nearest to `x`.
fn caret_at(boxes: &[GraphemeBox], x: f32) -> usize {
    let mut best = (0, f32::MAX);
    for b in boxes {
        for k in [b.0.start, b.0.end] {
            let d = (caret_x(boxes, k) - x).abs();
            if d < best.1 {
                best = (k, d);
            }
        }
    }
    best.0
}

/// Paints focused text that has right-to-left script in screen order, with the selection and caret
/// of the `TextEdit` (whose own drawing is hidden), and moves that cursor to where the pointer
/// presses or drags, since the `TextEdit` maps the pointer onto its left-to-right layout.
#[allow(clippy::too_many_arguments)]
fn paint_rtl_edit(
    ui: &Ui,
    p: &Painter,
    out: &Response,
    rect: Rect,
    id: Id,
    pad_x: f32,
    text: &str,
    font: FontId,
    color: Color32,
    sel_fill: Color32,
    caret: Stroke,
) {
    let g = p.layout_no_wrap(super::bidi::display(text).into_owned(), font.clone(), color);
    let top = super::snap_y(p, super::centered_baseline(rect, &font) - super::galley_baseline(&g));
    let boxes = grapheme_boxes(p, text, &font, g.size().x);
    let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    let n = text.chars().count();
    let (mut primary, mut secondary) =
        state.cursor.char_range().map_or((n, n), |r| (usize::from(r.primary.index).min(n), usize::from(r.secondary.index).min(n)));

    // Keep the caret in view when the text is wider than the field; text that reads right to left
    // starts scrolled to its right end.
    let avail = (rect.width() - 2.0 * pad_x).max(1.0);
    let scroll_id = id.with("rtl-scroll");
    let max_scroll = (g.size().x - avail).max(0.0);
    let mut scroll = ui.data(|d| d.get_temp::<f32>(scroll_id)).unwrap_or(if super::bidi::base_rtl(text) { max_scroll } else { 0.0 });
    let origin = |scroll: f32| rect.left() + pad_x - scroll;

    if out.double_clicked() {
        (primary, secondary) = (n, 0);
    } else if !out.gained_focus() {
        if let Some(pos) = out.interact_pointer_pos() {
            let k = caret_at(&boxes, pos.x - origin(scroll));
            let anchor_id = id.with("rtl-anchor");
            if ui.input(|i| i.pointer.any_pressed()) {
                ui.data_mut(|d| d.insert_temp(anchor_id, k));
                (primary, secondary) = (k, k);
            } else if out.dragged() {
                secondary = ui.data(|d| d.get_temp::<usize>(anchor_id)).unwrap_or(secondary);
                primary = k;
            }
        }
    }
    state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(secondary), CCursor::new(primary))));
    state.store(ui.ctx(), id);

    let cx = caret_x(&boxes, primary);
    scroll = scroll.min(cx).max(cx - avail).clamp(0.0, max_scroll);
    ui.data_mut(|d| d.insert_temp(scroll_id, scroll));
    let x0 = origin(scroll);
    let (lo, hi) = (primary.min(secondary), primary.max(secondary));
    let (y0, y1) = (top, top + g.size().y);
    for (r, _, l, rr) in &boxes {
        if r.start < hi && r.end > lo {
            p.rect_filled(Rect::from_min_max(Pos2::new(x0 + l, y0), Pos2::new(x0 + rr, y1)), 0.0, sel_fill);
        }
    }
    p.galley(Pos2::new(x0, top), g, color);
    if lo == hi {
        let x = super::snap_y(p, x0 + cx);
        p.line_segment([Pos2::new(x, y0), Pos2::new(x, y1)], caret);
    }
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
