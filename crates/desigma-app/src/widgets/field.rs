//! Text and numeric input fields.

use super::*;
use egui::text::{CCursor, CCursorRange};
use egui::{Align, Galley, Margin, TextEdit};
use std::ops::Range;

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
    // Text typed, pasted or composed in an IME this frame counts too, so the first Hebrew letter is
    // never drawn by egui.
    let incoming = || {
        ui.input(|i| {
            i.events.iter().any(|e| match e {
                egui::Event::Text(t) | egui::Event::Paste(t) => super::bidi::has_rtl(t),
                egui::Event::Ime(egui::ImeEvent::Commit(t) | egui::ImeEvent::Preedit { text: t, .. }) => super::bidi::has_rtl(t),
                _ => false,
            })
        })
    };
    let rtl = focused && (super::bidi::has_rtl(&buf) || incoming());
    let style = ui.style().clone();
    let (sel_fill, caret) = (style.visuals.selection.bg_fill, style.visuals.text_cursor.stroke);
    if rtl {
        let g = ui.painter().layout_no_wrap(super::bidi::display(&buf).into_owned(), font.clone(), color);
        visual_arrow_keys(ui, id, &buf, &grapheme_boxes(&buf, &g));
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
            d.remove_temp::<CaretStop>(id.with("rtl-stop"));
        });
        let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if !esc && buf != display {
            return Some(buf);
        }
    }
    None
}

/// Left and Right with Ctrl, Alt or Cmd (word and line jumps) are left to egui, which moves through
/// the text: in text that reads right to left the two keys trade places first.
fn swap_arrow_keys(i: &mut egui::InputState) {
    for e in &mut i.events {
        if let egui::Event::Key { key, .. } = e {
            *key = match *key {
                egui::Key::ArrowLeft => egui::Key::ArrowRight,
                egui::Key::ArrowRight => egui::Key::ArrowLeft,
                k => k,
            };
        }
    }
}

/// A grapheme of the edited text, in screen order: its char range, whether it sits in right-to-left
/// text, and its left and right edge on screen (relative to the galley).
type GraphemeBox = (Range<usize>, bool, f32, f32);

/// The screen box of every grapheme of `text`, read off `g`, the galley of its
/// [`super::bidi::display`] form, so Arabic letters are measured in the joined forms they are
/// painted in. The galley's glyphs come in screen order, as [`super::bidi::visual_graphemes`] does,
/// so each glyph that advances is matched to the next grapheme that starts with its char. Glyphs
/// that take no room are skipped: marks, the zero-width space of `display`, and the extra glyphs
/// egui 0.35 adds at the end of a right-to-left run (which is why chars and glyphs do not line up
/// one to one). The graphemes of a ligature (lam-alef) share its glyph evenly, and bidi controls,
/// which `display` leaves out, take no room.
fn grapheme_boxes(text: &str, g: &Galley) -> Vec<GraphemeBox> {
    let glyphs: Vec<(f32, f32, char)> = g
        .rows
        .iter()
        .flat_map(|r| r.row.glyphs.iter().filter(|gl| gl.advance_width > 0.0).map(move |gl| (r.pos.x + gl.pos.x, gl.advance_width, gl.chr)))
        .collect();
    boxes_from_glyphs(text, &glyphs)
}

/// [`grapheme_boxes`] from the glyphs that advance, as (left edge, advance, char), in screen order.
fn boxes_from_glyphs(text: &str, glyphs: &[(f32, f32, char)]) -> Vec<GraphemeBox> {
    let chars: Vec<char> = text.chars().collect();
    let vis = super::bidi::visual_graphemes(text);
    let hidden: Vec<bool> = vis.iter().map(|(r, _)| chars[r.clone()].iter().all(|&c| super::bidi::bidi_control(c))).collect();
    let same = |c: char, glyph: char| c == glyph || unicode_bidi_mirroring::get_mirrored(c) == Some(glyph);
    let mut span: Vec<Option<(f32, f32)>> = vec![None; vis.len()];
    let mut next = 0;
    for (k, &(x, w, c)) in glyphs.iter().enumerate() {
        let right = glyphs.get(k + 1).map_or(x + w, |n| n.0.max(x));
        // A ligature's glyph carries its first char: in right-to-left text that grapheme comes after
        // the others on screen, so look a few graphemes ahead.
        match (next..vis.len().min(next + 4)).find(|&j| !hidden[j] && same(chars[vis[j].0.start], c)) {
            Some(j) => {
                span[j] = Some((x, right));
                next = j + 1;
            }
            // A second glyph of the same grapheme.
            None => match (0..next).rev().find(|&j| span[j].is_some()) {
                Some(j) => span[j] = span[j].map(|(l, _)| (l, right)),
                None if next < vis.len() => {
                    span[next] = Some((x, right));
                    next += 1;
                }
                None => {}
            },
        }
    }
    // A grapheme without a glyph of its own (inside a ligature) shares the glyph of the grapheme
    // before it in the text: on its left in left-to-right text, on its right in right-to-left text.
    let mut owner: Vec<Option<usize>> = (0..vis.len()).map(|j| span[j].map(|_| j)).collect();
    // The nearest grapheme with a glyph on the right of each; the one on the left is tracked below.
    let mut on_right = vec![None; vis.len()];
    let mut near = None;
    for j in (0..vis.len()).rev() {
        on_right[j] = near;
        near = span[j].map(|_| j).or(near);
    }
    let mut left = None;
    for j in 0..vis.len() {
        if span[j].is_some() {
            left = Some(j);
        } else if !hidden[j] {
            owner[j] = if vis[j].1 { on_right[j].or(left) } else { left.or(on_right[j]) };
        }
    }
    // How many graphemes share each glyph. This runs every frame while a field has focus, so it
    // has to stay linear in the length of the text.
    let mut sharing = vec![0usize; vis.len()];
    for o in owner.iter().flatten() {
        sharing[*o] += 1;
    }
    let mut placed = vec![0usize; vis.len()];
    let mut out: Vec<GraphemeBox> = Vec::with_capacity(vis.len());
    let mut x = glyphs.first().map_or(0.0, |g| g.0);
    for (j, (r, rtl)) in vis.iter().enumerate() {
        let (l, rr) = match owner[j] {
            Some(o) => {
                let (l, rr) = span[o].unwrap_or((x, x));
                let at = placed[o] as f32;
                placed[o] += 1;
                let part = (rr - l) / sharing[o] as f32;
                (l + part * at, l + part * (at + 1.0))
            }
            None => (x, x),
        };
        out.push((r.clone(), *rtl, l, rr));
        x = rr;
    }
    out
}

/// The x of caret stop `s`: stop `s` is the left edge of box `s`; the last stop is the right end.
fn stop_x(boxes: &[GraphemeBox], s: usize) -> f32 {
    boxes.get(s).map_or_else(|| boxes.last().map_or(0.0, |b| b.3), |b| b.2)
}

/// The char index at the left or right edge of a box: the end of a right-to-left grapheme is its
/// left edge.
fn edge(b: &GraphemeBox, right: bool) -> usize {
    if b.1 == right {
        b.0.start
    } else {
        b.0.end
    }
}

/// The char index a caret at stop `s` stands for, as the right edge of the box on its left
/// (`from_left`) or the left edge of the box on its right. Where text changes direction, the two
/// differ.
fn index_at_stop(boxes: &[GraphemeBox], s: usize, from_left: bool) -> usize {
    let left = s.checked_sub(1).and_then(|i| boxes.get(i));
    match (left, boxes.get(s)) {
        (Some(b), _) if from_left => edge(b, true),
        (_, Some(b)) => edge(b, false),
        (Some(b), None) => edge(b, true),
        (None, None) => 0,
    }
}

/// Where the caret before char `k` stands by default: the leading edge of that grapheme (its right
/// edge in right-to-left text), or the trailing edge of the last one at the end of the text.
fn stop_of(boxes: &[GraphemeBox], k: usize) -> usize {
    let lead = |i: usize| if boxes[i].1 { i + 1 } else { i };
    let trail = |i: usize| if boxes[i].1 { i } else { i + 1 };
    if let Some(i) = boxes.iter().position(|b| b.0.start == k) {
        return lead(i);
    }
    if let Some(i) = boxes.iter().position(|b| b.0.end == k) {
        return trail(i);
    }
    boxes.iter().position(|b| b.0.contains(&k)).map_or(0, lead)
}

/// The caret stop the field remembers for its cursor: the same char index can stand at two places
/// where the text changes direction, so the stop the arrow keys or the pointer chose is kept, as
/// long as the cursor and the text are those it was chosen for.
#[derive(Clone, Default)]
struct CaretStop {
    index: usize,
    stop: usize,
    text: String,
}

fn caret_stop(ui: &Ui, id: Id, boxes: &[GraphemeBox], text: &str, index: usize) -> usize {
    ui.data(|d| d.get_temp::<CaretStop>(id.with("rtl-stop")))
        .filter(|c| c.index == index && c.text == text && c.stop <= boxes.len())
        .map_or_else(|| stop_of(boxes, index), |c| c.stop)
}

fn keep_caret_stop(ui: &Ui, id: Id, text: &str, index: usize, stop: usize) {
    ui.data_mut(|d| d.insert_temp(id.with("rtl-stop"), CaretStop { index, stop, text: text.to_string() }));
}

/// The caret stop nearest to `x`, and the char index it stands for (that of the grapheme `x` falls in).
fn caret_at(boxes: &[GraphemeBox], x: f32) -> (usize, usize) {
    let s = (0..=boxes.len()).min_by(|&a, &b| (stop_x(boxes, a) - x).abs().total_cmp(&(stop_x(boxes, b) - x).abs())).unwrap_or(0);
    (index_at_stop(boxes, s, x < stop_x(boxes, s)), s)
}

/// Left and Right move the caret one grapheme on screen, also across a change of direction, with
/// Shift extending the selection. They are taken out of the input before the `TextEdit` sees them,
/// which would move through the text instead.
fn visual_arrow_keys(ui: &Ui, id: Id, text: &str, boxes: &[GraphemeBox]) {
    let base_rtl = super::bidi::base_rtl(text);
    let moves = ui.ctx().input_mut(|i| {
        let mut moves = Vec::new();
        i.events.retain(|e| match e {
            egui::Event::Key { key: key @ (egui::Key::ArrowLeft | egui::Key::ArrowRight), pressed, modifiers, .. }
                if !(modifiers.ctrl || modifiers.alt || modifiers.command || modifiers.mac_cmd) =>
            {
                if *pressed {
                    moves.push((*key == egui::Key::ArrowRight, modifiers.shift));
                }
                false
            }
            _ => true,
        });
        if base_rtl {
            swap_arrow_keys(i);
        }
        moves
    });
    if moves.is_empty() {
        return;
    }
    let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    let n = text.chars().count();
    let (mut primary, mut secondary) =
        state.cursor.char_range().map_or((n, n), |r| (usize::from(r.primary.index).min(n), usize::from(r.secondary.index).min(n)));
    let mut stop = caret_stop(ui, id, boxes, text, primary);
    for (right, shift) in moves {
        if !shift && primary != secondary {
            // A selection collapses to its edge on that side.
            let other = stop_of(boxes, secondary);
            if (other > stop) == right {
                (primary, stop) = (secondary, other);
            }
            secondary = primary;
            continue;
        }
        // Step to the next stop that is somewhere else on screen (past bidi controls, which take no room).
        let x = stop_x(boxes, stop);
        let moved = |s: usize| (stop_x(boxes, s) - x).abs() > 0.01;
        let found = if right { (stop + 1..=boxes.len()).find(|&s| moved(s)) } else { (0..stop).rev().find(|&s| moved(s)) };
        let Some(s) = found else { continue };
        stop = s;
        primary = index_at_stop(boxes, s, right);
        if !shift {
            secondary = primary;
        }
    }
    state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(secondary), CCursor::new(primary))));
    state.store(ui.ctx(), id);
    keep_caret_stop(ui, id, text, primary, stop);
}

/// Paints focused text that has right-to-left script in screen order, with the selection and caret
/// of the `TextEdit` (whose own drawing is hidden), and moves that cursor to where the pointer
/// presses or drags, since the `TextEdit` maps the pointer onto its left-to-right layout. The IME
/// candidate window is placed at the painted caret.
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
    let boxes = grapheme_boxes(text, &g);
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
            let (k, stop) = caret_at(&boxes, pos.x - origin(scroll));
            let anchor_id = id.with("rtl-anchor");
            if ui.input(|i| i.pointer.any_pressed()) {
                ui.data_mut(|d| d.insert_temp(anchor_id, k));
                (primary, secondary) = (k, k);
                keep_caret_stop(ui, id, text, k, stop);
            } else if out.dragged() {
                secondary = ui.data(|d| d.get_temp::<usize>(anchor_id)).unwrap_or(secondary);
                primary = k;
                keep_caret_stop(ui, id, text, k, stop);
            }
        }
    }
    state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(secondary), CCursor::new(primary))));
    state.store(ui.ctx(), id);

    let cx = stop_x(&boxes, caret_stop(ui, id, &boxes, text, primary));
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
    let x = super::snap_y(p, x0 + cx);
    if lo == hi {
        p.line_segment([Pos2::new(x, y0), Pos2::new(x, y1)], caret);
    }
    // The `TextEdit` told the platform where its own (hidden) caret is; the IME's candidate window
    // belongs at the painted one.
    let to_global = ui.ctx().layer_transform_to_global(ui.layer_id()).unwrap_or_default();
    let cursor = Rect::from_min_max(Pos2::new(x, y0), Pos2::new(x + caret.width.max(1.0), y1));
    ui.output_mut(|o| {
        if let Some(ime) = &mut o.ime {
            ime.cursor_rect = to_global * cursor;
        }
    });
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

    fn layout(ctx: &egui::Context, text: &str) -> std::sync::Arc<Galley> {
        ctx.fonts_mut(|f| f.layout_no_wrap(super::super::bidi::display(text).into_owned(), theme::font_body(), Color32::WHITE))
    }

    /// The glyphs that advance, as (left, right), from left to right.
    fn glyph_edges(g: &Galley) -> Vec<(f32, f32)> {
        g.rows
            .iter()
            .flat_map(|r| r.row.glyphs.iter().filter(|gl| gl.advance_width > 0.0).map(move |gl| (r.pos.x + gl.pos.x, r.pos.x + gl.pos.x + gl.advance_width)))
            .collect()
    }

    /// Glyphs sit on whole pixels, so their edges and advances differ by a fraction of one.
    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.5
    }

    #[test]
    fn joined_arabic_letters_get_the_boxes_of_their_joined_forms() {
        let ctx = super::super::bidi::test_fonts_ctx();
        // Three dual-joining letters: initial, medial and final forms, painted right to left.
        let text = "بيت";
        let g = layout(&ctx, text);
        let boxes = grapheme_boxes(text, &g);
        let glyphs = glyph_edges(&g);
        assert_eq!(boxes.len(), 3);
        assert_eq!(glyphs.len(), 3);
        // Screen order: the last letter on the left.
        assert_eq!(boxes.iter().map(|b| b.0.start).collect::<Vec<_>>(), [2, 1, 0]);
        for (b, (l, r)) in boxes.iter().zip(&glyphs) {
            assert!(close(b.2, *l) && close(b.3, *r), "box {b:?} vs glyph {l}..{r}");
        }
        // Each letter alone takes another width, which is how the caret used to drift.
        let alone = |c: &str| layout(&ctx, c).size().x;
        assert!(boxes.iter().zip(["ت", "ي", "ب"]).any(|(b, c)| (b.3 - b.2 - alone(c)).abs() > 0.5));
        // The caret at the start of the text stands at its right end, before each letter at its right edge.
        assert!(close(stop_x(&boxes, stop_of(&boxes, 0)), g.size().x));
        assert!(close(stop_x(&boxes, stop_of(&boxes, 1)), glyphs[1].1));
        assert!(close(stop_x(&boxes, stop_of(&boxes, 3)), glyphs[0].0));
    }

    #[test]
    fn a_ligature_is_shared_by_its_letters() {
        // The test fonts draw lam-alef as two glyphs, so the ligatures here are made up: one glyph
        // carries the first char of its letters.
        let starts = |b: &[GraphemeBox]| b.iter().map(|b| (b.0.start, b.2, b.3)).collect::<Vec<_>>();
        // Right to left: alef is on the left of lam on screen, and shares lam's glyph.
        assert_eq!(starts(&boxes_from_glyphs("لا", &[(0.0, 10.0, 'ل')])), [(1, 0.0, 5.0), (0, 5.0, 10.0)]);
        // Left to right: "fi" as one glyph, then "x".
        assert_eq!(starts(&boxes_from_glyphs("fix", &[(0.0, 8.0, 'f'), (8.0, 6.0, 'x')])), [(0, 0.0, 4.0), (1, 4.0, 8.0), (2, 8.0, 14.0)]);
        // A grapheme drawn as two glyphs keeps both.
        assert_eq!(starts(&boxes_from_glyphs("ab", &[(0.0, 4.0, 'a'), (4.0, 2.0, 'a'), (6.0, 5.0, 'b')])), [(0, 0.0, 6.0), (1, 6.0, 11.0)]);
        // in a long text every ligature still shares only its own glyph
        let n = 1000;
        let glyphs: Vec<(f32, f32, char)> = (0..n).map(|i| (i as f32 * 10.0, 10.0, 'ل')).collect();
        let boxes = boxes_from_glyphs(&"لا".repeat(n), &glyphs);
        assert_eq!(boxes.len(), 2 * n);
        for (i, b) in boxes.iter().enumerate() {
            assert_eq!((b.0.start, b.2, b.3), (2 * n - 1 - i, i as f32 * 5.0, (i + 1) as f32 * 5.0));
        }
    }

    #[test]
    fn mixed_text_boxes_tile_the_painted_text() {
        let ctx = super::super::bidi::test_fonts_ctx();
        for text in ["Header כותרת", "رقم١٢٣ ok", "כפתור (ראשי)", "שָׁלוֹם", "abc\u{200F}", "لا سلام"] {
            let g = layout(&ctx, text);
            let boxes = grapheme_boxes(text, &g);
            assert_eq!(boxes.len(), super::super::bidi::visual_graphemes(text).len(), "{text}");
            // Glyphs are placed on whole pixels while the galley's width adds up their advances,
            // so the two ends may part by up to a pixel over a line.
            assert!(close(boxes[0].2, 0.0) && (boxes.last().unwrap().3 - g.size().x).abs() < 1.0, "{text}: {boxes:?} in {}", g.size().x);
            for w in boxes.windows(2) {
                assert!(close(w[0].3, w[1].2), "{text}: {boxes:?}");
            }
        }
    }
}
