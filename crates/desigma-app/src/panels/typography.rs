//! Typography section of the inspector. Edits the selected character range
//! while a text session is open (splitting and merging runs), otherwise every
//! selected text layer. Properties that differ over the range show "Mixed".

use super::properties::{open_picker, row_end, PickTarget};
use super::properties::{segmented, Pane};
use super::var_bind;
use crate::app::App;
use crate::canvas::textsession as ts;
use crate::layout;
use crate::richtext::{self, ListKind, Summary};
use crate::theme;
use crate::widgets::field::{self, Prefix};
use crate::widgets::menu::dropdown;
use crate::widgets::{self};
use desigma_doc::*;
use egui::{Align2, Color32, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

const WEIGHTS: [(&str, u16); 9] = [
    ("Thin", 100),
    ("Extra Light", 200),
    ("Light", 300),
    ("Regular", 400),
    ("Medium", 500),
    ("Semi Bold", 600),
    ("Bold", 700),
    ("Extra Bold", 800),
    ("Black", 900),
];

/// Combines two summaries: properties that differ become mixed.
pub fn combine(a: &Summary, b: &Summary) -> Summary {
    fn m<T: PartialEq + Clone>(x: &Option<T>, y: &Option<T>) -> Option<T> {
        if x == y {
            x.clone()
        } else {
            None
        }
    }
    Summary {
        family: m(&a.family, &b.family),
        weight: m(&a.weight, &b.weight),
        italic: m(&a.italic, &b.italic),
        size: m(&a.size, &b.size),
        line_height: m(&a.line_height, &b.line_height),
        letter_spacing: m(&a.letter_spacing, &b.letter_spacing),
        fills: m(&a.fills, &b.fills),
        decoration: m(&a.decoration, &b.decoration),
        case: m(&a.case, &b.case),
        features: m(&a.features, &b.features),
    }
}

/// Summary over whole text layers (not editing).
pub fn nodes_summary(app: &App, sel: &[NodeId]) -> Option<Summary> {
    sel.iter()
        .filter_map(|id| match app.doc.get(*id).map(|n| &n.kind) {
            Some(NodeKind::Text(t)) => Some(richtext::summary(t, 0..t.content.len())),
            _ => None,
        })
        .reduce(|a, b| combine(&a, &b))
}

fn editing(app: &App, sel: &[NodeId]) -> bool {
    app.canvas.text.as_ref().is_some_and(|s| sel.contains(&s.id))
}

/// Applies `f` to the character range being edited, or to every selected text layer.
pub fn set_style(app: &mut App, sel: &[NodeId], f: impl Fn(&mut TextStyle)) {
    if editing(app, sel) {
        ts::style_selection_as(app, &f, crate::textedit::EditKind::Style);
        return;
    }
    app.edit_nodes(sel, |n| {
        if let NodeKind::Text(t) = &mut n.kind {
            richtext::apply_all(t, &f);
            n.size = layout::fit_text(t, n.size);
        }
    });
}

/// Applies `f` to the base style only (paragraph level fields such as alignment).
fn set_base(app: &mut App, sel: &[NodeId], f: impl Fn(&mut TextStyle)) {
    if editing(app, sel) {
        ts::base_style(app, &f);
        return;
    }
    app.edit_nodes(sel, |n| {
        if let NodeKind::Text(t) = &mut n.kind {
            f(&mut t.style);
            n.size = layout::fit_text(t, n.size);
        }
    });
}

/// Segmented control with short text labels instead of icons.
fn seg_text(ui: &mut Ui, pane: &Pane, x: f32, key: &str, labels: &[&str], selected: Option<usize>, w: f32) -> Option<usize> {
    let mut out = None;
    let n = labels.len();
    for (i, label) in labels.iter().enumerate() {
        let r = pane.rect(x + i as f32 * w, 0.0, w, theme::FIELD_HEIGHT);
        let radius = match (i == 0, i + 1 == n) {
            (true, true) => theme::cr(theme::RADIUS_MEDIUM),
            (true, false) => theme::cr_each(theme::RADIUS_MEDIUM, 0, 0, theme::RADIUS_MEDIUM),
            (false, true) => theme::cr_each(0, theme::RADIUS_MEDIUM, theme::RADIUS_MEDIUM, 0),
            _ => theme::cr(0),
        };
        let resp = ui.interact(r, ui.id().with(("segt", key, i)), Sense::click());
        let sel = selected == Some(i);
        let bg = if sel {
            theme::BG_TERTIARY
        } else if resp.hovered() {
            theme::BG_TERTIARY.gamma_multiply(0.6)
        } else {
            theme::BG_SECONDARY
        };
        ui.painter().rect_filled(r, radius, bg);
        ui.painter().text(r.center(), Align2::CENTER_CENTER, *label, theme::font_body_strong(), if sel { theme::ICON } else { theme::ICON_SECONDARY });
        if i > 0 {
            widgets::vline(ui.painter(), r.left(), r.top(), r.bottom(), theme::BG);
        }
        if resp.clicked() {
            out = Some(i);
        }
    }
    out
}

fn weight_name(w: u16) -> &'static str {
    WEIGHTS.iter().min_by_key(|x| (x.1 as i32 - w as i32).abs()).map(|x| x.0).unwrap_or("Regular")
}

fn solid_of(fills: &[Paint]) -> Option<(Color, f32)> {
    fills.iter().find(|p| p.visible).and_then(|p| match &p.kind {
        PaintKind::Solid(c) => Some((*c, p.opacity)),
        _ => None,
    })
}

pub(super) fn section(app: &mut App, ui: &mut Ui, pane: &mut Pane, sel: &[NodeId], t: &TextProps) {
    let in_session = editing(app, sel);
    let sum = if in_session { ts::session_summary(app) } else { nodes_summary(app, sel) };
    let Some(sum) = sum else { return };
    let more_id = ui.id().with("typo-more");
    let more = ui.data(|d| d.get_temp::<bool>(more_id)).unwrap_or(false);

    // "Styles" (4-dots) button, left of "Type settings" in the title row.
    let sb = pane.rect(
        theme::SECTION_TRAILING_X - 2.0 * (theme::PANEL_ACTION_BUTTON + 2.0),
        -theme::SECTION_TITLE_HEIGHT + 8.0,
        theme::PANEL_ACTION_BUTTON,
        theme::PANEL_ACTION_BUTTON,
    );
    let styles_open = app.props.text_styles_menu;
    if widgets::icon_button(ui, sb, "typo-styles", crate::icons::Icon::Styles, styles_open, "Apply text style").clicked() {
        app.props.text_styles_menu = !styles_open;
    }
    if app.props.text_styles_menu {
        let entries = crate::styles::style_entries(&app.doc, true);
        let mut items: Vec<crate::widgets::menu::MenuItem> = if entries.is_empty() {
            vec![crate::widgets::menu::MenuItem::new("No text styles").disabled(true).sep()]
        } else {
            let mut v: Vec<_> = entries.iter().map(|e| crate::widgets::menu::MenuItem::new(app.doc.style_name(&e.key))).collect();
            if let Some(last) = v.last_mut() {
                last.separator_after = true;
            }
            v
        };
        let create_idx = items.len();
        items.push(crate::widgets::menu::MenuItem::new("Create style..."));
        let pos = Pos2::new(sb.right() - 180.0, sb.bottom() + 4.0);
        match crate::widgets::menu::popup_menu(ui.ctx(), egui::Id::new("text-styles-menu"), pos, 180.0, &items, Some(sb)) {
            crate::widgets::menu::MenuResult::Picked(i) if i < create_idx => {
                app.props.text_styles_menu = false;
                if let Some(e) = entries.get(i) {
                    app.apply_style(sel, &e.key);
                }
            }
            crate::widgets::menu::MenuResult::Picked(i) if i == create_idx => {
                app.props.text_styles_menu = false;
                let (_, n) = app.doc.fresh_style_key("Text style");
                let key = app.create_text_style(&format!("Text style {n}"), t.style.clone());
                app.apply_style(sel, &key);
                app.props.editing_text_style = Some(key);
                app.props.pop = Some(super::effects::PopState { kind: super::effects::PopKind::TextStyleEdit, anchor: sb, ids: Vec::new() });
            }
            crate::widgets::menu::MenuResult::Picked(_) | crate::widgets::menu::MenuResult::Closed => {
                app.props.text_styles_menu = false;
            }
            crate::widgets::menu::MenuResult::Open => {}
        }
    }

    // "Type settings" (Details popover) button, left of the "More" toggle in the title row.
    let tb = pane.rect(
        theme::SECTION_TRAILING_X - theme::PANEL_ACTION_BUTTON - 2.0,
        -theme::SECTION_TITLE_HEIGHT + 8.0,
        theme::PANEL_ACTION_BUTTON,
        theme::PANEL_ACTION_BUTTON,
    );
    let details_open = app.props.pop.as_ref().is_some_and(|p| p.kind == super::effects::PopKind::TextDetails);
    if widgets::icon_button(ui, tb, "type-details", crate::icons::Icon::StrokeSettings, details_open, "Type settings").clicked() {
        app.props.pop = (!details_open).then(|| super::effects::PopState { kind: super::effects::PopKind::TextDetails, anchor: tb, ids: sel.to_vec() });
    }

    // "More type settings" toggle sits in the title row (the title was drawn by the caller).
    let mb = pane.rect(theme::SECTION_TRAILING_X, -theme::SECTION_TITLE_HEIGHT + 8.0, theme::PANEL_ACTION_BUTTON, theme::PANEL_ACTION_BUTTON);
    let mr = ui.interact(mb, ui.id().with("typo-more-btn"), Sense::click());
    if mr.hovered() || more {
        ui.painter().rect_filled(mb, theme::cr(theme::RADIUS_MEDIUM), if more { theme::BG_TERTIARY } else { theme::BG_SECONDARY });
    }
    ui.painter().text(mb.center(), Align2::CENTER_CENTER, "\u{2026}", theme::font_body_strong(), if more { theme::ICON } else { theme::ICON_SECONDARY });
    mr.clone().on_hover_text("More type settings");
    if mr.clicked() {
        ui.data_mut(|d| d.insert_temp(more_id, !more));
    }

    // ---- applied text style indicator
    let applied_key = sel.first().and_then(|id| app.doc.get(*id)).and_then(|n| n.style_refs.get("text").cloned());
    if let Some(ref key) = applied_key {
        let r = pane.full(0.0);
        let resp = ui.interact(r, ui.id().with(("applied-tstyle", key)), Sense::click());
        let editing_this = app.props.pop.as_ref().is_some_and(|p| p.kind == super::effects::PopKind::TextStyleEdit)
            && app.props.editing_text_style.as_deref() == Some(key.as_str());
        let bg = if editing_this || app.props.text_style_actions_menu {
            theme::BG_TERTIARY
        } else if resp.hovered() {
            theme::BG_TERTIARY.gamma_multiply(0.8)
        } else {
            theme::BG_SECONDARY
        };
        ui.painter().rect_filled(r, theme::cr(theme::RADIUS_MEDIUM), bg);
        crate::icons::paint(ui.painter(), crate::icons::Icon::Styles, Pos2::new(r.left() + 12.0, r.center().y), 12.0, theme::ICON_SECONDARY);
        let sname = widgets::elide(ui.painter(), app.doc.style_name(key), &theme::font_body_strong(), r.width() - 72.0);
        ui.painter().text(Pos2::new(r.left() + 24.0, r.center().y), Align2::LEFT_CENTER, sname, theme::font_body_strong(), theme::TEXT);
        let edit_r = Rect::from_center_size(Pos2::new(r.right() - 34.0, r.center().y), Vec2::splat(20.0));
        let detach_r = Rect::from_center_size(Pos2::new(r.right() - 12.0, r.center().y), Vec2::splat(20.0));
        let edit_clicked = widgets::icon_button(ui, edit_r, ("applied-ts-edit", key), crate::icons::Icon::StrokeSettings, editing_this, "Edit style").clicked();
        let detach_clicked = widgets::icon_button(ui, detach_r, ("applied-ts-detach", key), crate::icons::Icon::Minus, false, "Detach style").clicked();
        if detach_clicked {
            app.detach_text_style(sel);
        } else if edit_clicked {
            app.props.editing_text_style = Some(key.clone());
            app.props.pop = Some(super::effects::PopState { kind: super::effects::PopKind::TextStyleEdit, anchor: r, ids: Vec::new() });
        } else if resp.clicked() {
            app.props.text_style_actions_menu = !app.props.text_style_actions_menu;
        }
        if app.props.text_style_actions_menu {
            let items = [
                crate::widgets::menu::MenuItem::new("Apply another style..."),
                crate::widgets::menu::MenuItem::new("Edit style"),
                crate::widgets::menu::MenuItem::new("Update style from selection"),
                crate::widgets::menu::MenuItem::new("Detach style"),
                crate::widgets::menu::MenuItem::new("Create style from selection"),
            ];
            let pos = Pos2::new(r.left(), r.bottom() + 4.0);
            match crate::widgets::menu::popup_menu(ui.ctx(), egui::Id::new("applied-tstyle-menu"), pos, 196.0, &items, Some(r)) {
                crate::widgets::menu::MenuResult::Picked(0) => {
                    app.props.text_style_actions_menu = false;
                    app.props.text_styles_menu = true;
                }
                crate::widgets::menu::MenuResult::Picked(1) => {
                    app.props.text_style_actions_menu = false;
                    app.props.editing_text_style = Some(key.clone());
                    app.props.pop = Some(super::effects::PopState { kind: super::effects::PopKind::TextStyleEdit, anchor: r, ids: Vec::new() });
                }
                crate::widgets::menu::MenuResult::Picked(2) => {
                    app.props.text_style_actions_menu = false;
                    app.update_text_style(key, None, t.style.clone());
                }
                crate::widgets::menu::MenuResult::Picked(3) => {
                    app.props.text_style_actions_menu = false;
                    app.detach_text_style(sel);
                }
                crate::widgets::menu::MenuResult::Picked(4) => {
                    app.props.text_style_actions_menu = false;
                    let (_, n) = app.doc.fresh_style_key("Text style");
                    let new_key = app.create_text_style(&format!("Text style {n}"), t.style.clone());
                    app.apply_style(sel, &new_key);
                }
                crate::widgets::menu::MenuResult::Picked(_) | crate::widgets::menu::MenuResult::Closed => {
                    app.props.text_style_actions_menu = false;
                }
                crate::widgets::menu::MenuResult::Open => {}
            }
        }
        row_end(pane);
    }

    // ---- family
    let fam_label = sum.family.clone().unwrap_or_else(|| "Mixed".to_string());
    let fam_r = pane.full(0.0);
    if !var_bind::pill_field(app, ui, fam_r, sel, &["fontFamily"]) {
        if let Some(f) = family_picker(ui, fam_r, &fam_label) {
            set_style(app, sel, |s| s.font_family = f.clone());
            app.fonts.load_for(&app.doc);
        }
        if !in_session {
            var_bind::hover_button(app, ui, fam_r, sel, &["fontFamily"], VariableKind::String);
        }
    }
    row_end(pane);

    // ---- weight + size
    let names: Vec<String> = WEIGHTS.iter().map(|w| w.0.to_string()).collect();
    let cur = sum.weight.map(weight_name).unwrap_or("Mixed");
    let fw_r = pane.col(0, 0.0);
    if !var_bind::pill_field(app, ui, fw_r, sel, &["fontWeight"]) {
        if let Some(i) = dropdown(ui, fw_r, "font-weight", cur, &names) {
            let w = WEIGHTS[i].1;
            set_style(app, sel, |s| s.font_weight = w);
            app.fonts.load_for(&app.doc);
        }
        if !in_session {
            var_bind::hover_button(app, ui, fw_r, sel, &["fontWeight"], VariableKind::Number);
        }
    }
    let fs_r = pane.col(1, 0.0);
    if let Some(v) = var_bind::numeric(app, ui, fs_r, sel, &["fontSize"], |ui| field::num_field(ui, fs_r, "font-size", Prefix::Text("S"), sum.size, "")) {
        let v = v.max(1.0);
        set_style(app, sel, |s| s.font_size = v);
    }
    row_end(pane);

    // ---- line height + letter spacing
    let lh = match sum.line_height {
        Some(l) => Some(
            richtext::line_height_px(l, sum.size.unwrap_or(t.style.font_size))
                .unwrap_or_else(|| ((sum.size.unwrap_or(t.style.font_size) * 1.21) * 10.0).round() / 10.0),
        ),
        None => None,
    };
    let lh_r = pane.col(0, 0.0);
    if let Some(v) = var_bind::numeric(app, ui, lh_r, sel, &["lineHeight"], |ui| field::num_field(ui, lh_r, "line-height", Prefix::Text("\u{2195}"), lh, "")) {
        let v = v.max(1.0);
        set_style(app, sel, |s| s.line_height = LineHeight::Pixels(v));
    }
    let ls_r = pane.col(1, 0.0);
    if let Some(v) = var_bind::numeric(app, ui, ls_r, sel, &["letterSpacing"], |ui| {
        field::num_field(ui, ls_r, "letter-spacing", Prefix::Text("\u{2194}"), sum.letter_spacing, "")
    }) {
        set_style(app, sel, |s| s.letter_spacing = v);
    }
    row_end(pane);

    // ---- alignment (paragraph level: always the base style)
    let cur = match t.style.align_h {
        TextAlignH::Left | TextAlignH::Justified => 0,
        TextAlignH::Center => 1,
        TextAlignH::Right => 2,
    };
    if let Some(i) = segmented(
        ui,
        pane,
        theme::SECTION_CONTENT_X,
        "text-align",
        &[crate::icons::Icon::TextLeft, crate::icons::Icon::TextCenter, crate::icons::Icon::TextRight],
        Some(cur),
    ) {
        let a = [TextAlignH::Left, TextAlignH::Center, TextAlignH::Right][i];
        set_base(app, sel, |s| s.align_h = a);
    }
    // list buttons share the row
    // the buttons show the list kind of the edited paragraphs (or of the whole layer)
    let list_range = if in_session { app.canvas.text.as_ref().map(|s| s.range()) } else { Some(0..t.content.len()) };
    let list_now = list_range.and_then(|r| richtext::list_kind_in(t, r)).map(|k| if k == ListKind::Bullet { 0 } else { 1 });
    if let Some(i) = seg_text(ui, pane, theme::FIELD_COL_X[1], "list", &["\u{2022}", "1."], list_now, theme::SEGMENT_W) {
        ts::text_command(app, ts::TextCmd::List(if i == 0 { ListKind::Bullet } else { ListKind::Numbered }));
    }
    row_end(pane);

    if more {
        // ---- decoration + case
        let dec = sum.decoration.map(|d| match d {
            TextDecoration::None => 0,
            TextDecoration::Underline => 1,
            TextDecoration::Strikethrough => 2,
        });
        if let Some(i) = seg_text(ui, pane, theme::SECTION_CONTENT_X, "decoration", &["\u{2013}", "U", "S"], dec, theme::SEGMENT_W) {
            let d = [TextDecoration::None, TextDecoration::Underline, TextDecoration::Strikethrough][i];
            set_style(app, sel, |s| s.decoration = d);
        }
        let case = sum.case.and_then(|c| match c {
            TextCase::Original => Some(0),
            TextCase::Upper => Some(1),
            TextCase::Lower => Some(2),
            TextCase::Title => Some(3),
            TextCase::SmallCaps => None,
        });
        if let Some(i) = seg_text(ui, pane, theme::FIELD_COL_X[1], "case", &["\u{2013}", "AG", "ag", "Ag"], case, theme::SEGMENT_W) {
            let c = [TextCase::Original, TextCase::Upper, TextCase::Lower, TextCase::Title][i];
            set_style(app, sel, |s| s.case = c);
        }
        row_end(pane);
        let italic = sum.italic;
        if let Some(i) = seg_text(ui, pane, theme::SECTION_CONTENT_X, "italic", &["Normal", "Italic"], italic.map(|b| b as usize), 48.0) {
            set_style(app, sel, |s| s.italic = i == 1);
            app.fonts.load_for(&app.doc);
        }
        row_end(pane);
    }
}

/// The Fill section of text layers: the text colour (`TextStyle::fills`, per character range
/// while a text session has a selection) with the variable bind button.
pub(super) fn fill_section(app: &mut App, ui: &mut Ui, pane: &mut Pane, sel: &[NodeId]) {
    let sum = if editing(app, sel) { ts::session_summary(app) } else { nodes_summary(app, sel) };
    if let Some(sum) = sum {
        color_row(app, ui, pane, sel, &sum);
    }
}

fn color_row(app: &mut App, ui: &mut Ui, pane: &mut Pane, sel: &[NodeId], sum: &Summary) {
    let sw = pane.rect(theme::SWATCH_ROW_X, 4.0, theme::SWATCH_SIZE, theme::SWATCH_SIZE);
    let hex_r = pane.rect(theme::SWATCH_ROW_X + theme::SWATCH_SIZE + 8.0, 0.0, 96.0, theme::FIELD_HEIGHT);
    let op_r = pane.rect(theme::SWATCH_ROW_X + theme::SWATCH_SIZE + 8.0 + 96.0 + 4.0, 0.0, theme::OPACITY_FIELD_W, theme::FIELD_HEIGHT);
    let solid = sum.fills.as_deref().and_then(solid_of);
    match (&sum.fills, solid) {
        (Some(_), Some((c, op))) => {
            let col = {
                let f = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                Color32::from_rgba_unmultiplied(f(c.r), f(c.g), f(c.b), f(c.a * op))
            };
            widgets::swatch(ui.painter(), sw, col);
            widgets::record(ui, "text-sw", sw);
            widgets::record(ui, "text-hex", hex_r);
            let swr = ui.interact(sw, ui.id().with("typo-sw"), Sense::click());
            // A variable binds the whole layer's colour (key `fills/0`, as the renderer resolves it).
            let field_r = Rect::from_min_max(hex_r.min, Pos2::new(op_r.left() - 4.0, hex_r.bottom()));
            let bound = var_bind::pill_field(app, ui, field_r, sel, &["fills/0"]);
            if swr.clicked() && !bound {
                open_picker(app, PickTarget::TextFill, col, sw, sel.to_vec());
            }
            if !bound {
                if let Some(s) = field::text_input(ui, hex_r, "text-hex", &c.to_hex()) {
                    if let Some(nc) = Color::from_hex(&s) {
                        set_style(app, sel, |st| set_solid(st, Color { a: c.a, ..nc }, None));
                    }
                }
                // Not offered while a character range is being edited: bindings are per layer.
                if !editing(app, sel) {
                    var_bind::hover_button(app, ui, hex_r, sel, &["fills/0"], VariableKind::Color);
                }
            }
            if let Some(v) = field::num_field(ui, op_r, "text-op", Prefix::None, Some((op * 100.0).round()), "%") {
                let o = (v / 100.0).clamp(0.0, 1.0);
                set_style(app, sel, |st| set_solid(st, c, Some(o)));
            }
        }
        (None, _) => {
            widgets::swatch(ui.painter(), sw, Color32::TRANSPARENT);
            field::field_bg(ui, hex_r, ui.id().with("text-mixed"));
            ui.painter().text(Pos2::new(hex_r.left() + 8.0, hex_r.center().y), Align2::LEFT_CENTER, "Mixed", theme::font_body(), theme::TEXT);
        }
        _ => {
            widgets::swatch(ui.painter(), sw, Color32::TRANSPARENT);
            field::field_bg(ui, hex_r, ui.id().with("text-other"));
            ui.painter().text(Pos2::new(hex_r.left() + 8.0, hex_r.center().y), Align2::LEFT_CENTER, "Gradient / image", theme::font_body(), theme::TEXT);
        }
    }
    pane.y += theme::FIELD_HEIGHT + 8.0;
}

/// Sets the first fill to a solid colour (keeping other paints), optionally changing its opacity.
pub fn set_solid(st: &mut TextStyle, c: Color, opacity: Option<f32>) {
    match st.fills.iter_mut().find(|p| p.visible) {
        Some(p) => {
            p.kind = PaintKind::Solid(c);
            if let Some(o) = opacity {
                p.opacity = o;
            }
        }
        None => {
            let mut p = Paint::solid(c);
            if let Some(o) = opacity {
                p.opacity = o;
            }
            st.fills.push(p);
        }
    }
}

// ------------------------------------------------------------------ font family picker
fn family_picker(ui: &mut Ui, rect: Rect, label: &str) -> Option<String> {
    let id = ui.id().with("font-family");
    #[cfg(test)]
    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("field-rect", format!("{:?}", "font-family"))), rect));
    let open_id = id.with("open");
    let open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
    let r = ui.interact(rect, id, Sense::click());
    let p = ui.painter();
    p.rect_filled(rect, theme::cr(theme::RADIUS_MEDIUM), theme::BG_SECONDARY);
    if r.hovered() || open {
        p.rect_stroke(rect, theme::cr(theme::RADIUS_MEDIUM), Stroke::new(1.0, if open { theme::BORDER_SELECTED } else { theme::BORDER }), StrokeKind::Inside);
    }
    let font = theme::font_body();
    let shown = widgets::elide(p, label, &font, rect.width() - 28.0);
    p.text(Pos2::new(rect.left() + 8.0, rect.center().y), Align2::LEFT_CENTER, shown, font, theme::TEXT);
    crate::icons::paint(p, crate::icons::Icon::ChevronDown, Pos2::new(rect.right() - 12.0, rect.center().y), 12.0, theme::ICON_SECONDARY);
    if r.clicked() {
        ui.data_mut(|d| {
            d.insert_temp(open_id, !open);
            d.insert_temp(id.with("q"), String::new());
        });
    }
    if !open {
        return None;
    }
    let ctx = ui.ctx().clone();
    let mut picked = None;
    let mut close = false;
    let pos = Pos2::new(rect.left() - 4.0, rect.bottom() + 2.0);
    let w = rect.width() + 8.0;
    let area = egui::Area::new(id.with("popup")).order(egui::Order::Foreground).fixed_pos(pos).show(&ctx, |ui| {
        widgets::disable_if_modal(ui);
        let panel = Rect::from_min_size(pos, Vec2::new(w, 296.0));
        ui.allocate_exact_size(panel.size(), Sense::hover());
        widgets::menu_panel(ui.painter(), panel, theme::MENU_RADIUS);
        let search = Rect::from_min_size(panel.min + Vec2::new(8.0, 8.0), Vec2::new(w - 16.0, theme::FIELD_HEIGHT));
        let mut q = ui.data(|d| d.get_temp::<String>(id.with("q"))).unwrap_or_default();
        let qid = id.with("q-edit");
        field::field_bg(ui, search, qid);
        let te = egui::TextEdit::singleline(&mut q)
            .id(qid)
            .frame(egui::Frame::NONE)
            .hint_text("Search fonts")
            .font(theme::font_body())
            .text_color(theme::TEXT)
            .margin(egui::Margin::symmetric(8, 0))
            .vertical_align(egui::Align::Center)
            .desired_width(search.width());
        let resp = ui.put(search, te);
        if !resp.has_focus() && !ui.data(|d| d.get_temp::<bool>(id.with("focused"))).unwrap_or(false) {
            resp.request_focus();
            ui.data_mut(|d| d.insert_temp(id.with("focused"), true));
        }
        ui.data_mut(|d| d.insert_temp(id.with("q"), q.clone()));
        let families = families_cached(&ctx);
        let needle = q.to_lowercase();
        let list: Vec<&String> = families.iter().filter(|f| needle.is_empty() || f.to_lowercase().contains(&needle)).collect();
        let body = Rect::from_min_max(panel.min + Vec2::new(0.0, 8.0 + theme::FIELD_HEIGHT + 4.0), panel.max - Vec2::new(0.0, 8.0));
        let row_h = theme::MENU_ITEM_HEIGHT;
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body));
        child.set_clip_rect(body);
        if !widgets::modal_active(&ctx) && resp.has_focus() && ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
            if let Some(f) = list.first() {
                picked = Some((*f).clone());
            }
        }
        egui::ScrollArea::vertical().max_height(body.height()).auto_shrink([false, false]).show_rows(&mut child, row_h, list.len(), |ui, range| {
            for i in range {
                let (row, rr) = ui.allocate_exact_size(Vec2::new(body.width(), row_h), Sense::click());
                let cur = list[i].eq_ignore_ascii_case(label);
                if rr.hovered() {
                    ui.painter().rect_filled(row.shrink2(Vec2::new(theme::MENU_PILL_INSET, 0.0)), theme::cr(theme::MENU_PILL_RADIUS), theme::BG_MENU_SELECTED);
                }
                if cur {
                    crate::icons::paint(
                        ui.painter(),
                        crate::icons::Icon::Check,
                        Pos2::new(row.left() + 20.0, row.center().y),
                        theme::MENU_ICON_SIZE,
                        theme::TEXT,
                    );
                }
                ui.painter().text(Pos2::new(row.left() + 36.0, row.center().y), Align2::LEFT_CENTER, list[i], theme::font_menu(), theme::TEXT);
                if rr.clicked() {
                    picked = Some(list[i].clone());
                }
            }
        });
        if list.is_empty() {
            ui.painter().text(body.left_top() + Vec2::new(16.0, 12.0), Align2::LEFT_CENTER, "No matching fonts", theme::font_menu(), theme::TEXT_SECONDARY);
        }
        panel
    });
    let (pressed, ptr, esc) = widgets::popover_dismiss_input(&ctx);
    if esc || (pressed && ptr.is_some_and(|p| !area.response.rect.contains(p) && !rect.contains(p))) || picked.is_some() {
        close = true;
    }
    if close {
        ui.data_mut(|d| {
            d.insert_temp(open_id, false);
            d.insert_temp(id.with("focused"), false);
        });
    }
    picked
}

/// Installed families, cached per font generation.
fn families_cached(ctx: &egui::Context) -> std::sync::Arc<Vec<String>> {
    let key = egui::Id::new("typo-families");
    let gen = desigma_render::font_generation();
    if let Some((g, v)) = ctx.data(|d| d.get_temp::<(usize, std::sync::Arc<Vec<String>>)>(key)) {
        if g == gen {
            return v;
        }
    }
    let v = std::sync::Arc::new(desigma_render::available_families());
    ctx.data_mut(|d| d.insert_temp(key, (gen, v.clone())));
    v
}

// ------------------------------------------------------------------ type settings: Details
const DETAILS_W: f32 = 312.0;
const DETAIL_LABEL_X: f32 = 16.0;
const DETAIL_CONTROL_X: f32 = 152.0;
const DETAIL_CONTROL_W: f32 = 144.0;
const SET_CHIP_W: f32 = 32.0;
const SET_CHIP_GAP: f32 = 2.0;
const SETS_PER_ROW: usize = 8;

/// Segmented control with text labels inside `rect` (items share its width).
fn seg_rect(ui: &mut Ui, rect: Rect, key: &str, labels: &[&str], selected: Option<usize>) -> Option<usize> {
    let mut out = None;
    let n = labels.len();
    let w = rect.width() / n as f32;
    for (i, label) in labels.iter().enumerate() {
        let r = Rect::from_min_size(Pos2::new(rect.left() + i as f32 * w, rect.top()), Vec2::new(w, rect.height()));
        let radius = match (i == 0, i + 1 == n) {
            (true, true) => theme::cr(theme::RADIUS_MEDIUM),
            (true, false) => theme::cr_each(theme::RADIUS_MEDIUM, 0, 0, theme::RADIUS_MEDIUM),
            (false, true) => theme::cr_each(0, theme::RADIUS_MEDIUM, theme::RADIUS_MEDIUM, 0),
            _ => theme::cr(0),
        };
        let resp = ui.interact(r, ui.id().with(("segr", key, i)), Sense::click());
        let sel = selected == Some(i);
        let bg = if sel {
            theme::BG_TERTIARY
        } else if resp.hovered() {
            theme::BG_TERTIARY.gamma_multiply(0.6)
        } else {
            theme::BG_SECONDARY
        };
        ui.painter().rect_filled(r, radius, bg);
        ui.painter().text(r.center(), Align2::CENTER_CENTER, *label, theme::font_body_strong(), if sel { theme::ICON } else { theme::ICON_SECONDARY });
        if i > 0 {
            widgets::vline(ui.painter(), r.left(), r.top(), r.bottom(), theme::BG);
        }
        if resp.clicked() {
            out = Some(i);
        }
    }
    out
}

/// A labelled row of the Details popover (32px pitch). `dim` greys the label (feature missing in the font).
fn detail_row(ui: &mut Ui, body: Rect, y: f32, label: &str, dim: bool, control: impl FnOnce(&mut Ui, Rect)) {
    let line = Rect::from_min_size(Pos2::new(body.left(), body.top() + 8.0 + y), Vec2::new(body.width(), 24.0));
    let font = theme::font_body();
    let color = if dim { theme::TEXT_TERTIARY } else { theme::TEXT_SECONDARY };
    widgets::text_on_baseline(ui.painter(), body.left() + DETAIL_LABEL_X, widgets::centered_baseline(line, &font), label, font, color);
    control(ui, Rect::from_min_size(Pos2::new(body.left() + DETAIL_CONTROL_X, line.top()), Vec2::new(DETAIL_CONTROL_W, 24.0)));
}

/// OpenType feature tags of the face a style resolves to, cached per font generation.
fn features_cached(ctx: &egui::Context, family: &str, weight: u16, italic: bool) -> std::sync::Arc<Vec<String>> {
    let key = egui::Id::new(("typo-features", family, weight, italic));
    let gen = desigma_render::font_generation();
    if let Some((g, v)) = ctx.data(|d| d.get_temp::<(usize, std::sync::Arc<Vec<String>>)>(key)) {
        if g == gen {
            return v;
        }
    }
    let v = std::sync::Arc::new(desigma_render::font_features(family, weight, italic));
    ctx.data_mut(|d| d.insert_temp(key, (gen, v.clone())));
    v
}

/// Applies `f` to the text properties (paragraph settings, lists, direction) of the edited text or of every selected layer.
pub fn set_text_props(app: &mut App, sel: &[NodeId], f: impl Fn(&mut TextProps)) {
    if editing(app, sel) {
        ts::edit_text_props(app, &f);
        return;
    }
    app.edit_nodes(sel, |n| {
        if let NodeKind::Text(t) = &mut n.kind {
            f(t);
            n.size = layout::fit_text(t, n.size);
        }
    });
}

/// Sets (`Some`) or removes (`None`) OpenType features on the edited range / selected layers.
fn set_features(app: &mut App, sel: &[NodeId], changes: Vec<(&str, Option<u32>)>) {
    let changes: Vec<(String, Option<u32>)> = changes.into_iter().map(|(t, v)| (t.to_string(), v)).collect();
    set_style(app, sel, move |s| {
        for (tag, v) in &changes {
            richtext::set_feature(&mut s.features, tag, *v);
        }
    });
}

/// Rows of the Details popover for a font with `sets` stylistic sets.
fn details_rows(sets: usize) -> f32 {
    let chips = if sets == 0 { 0 } else { 1 + sets.div_ceil(SETS_PER_ROW) };
    (7 + chips + 7) as f32 + 0.25
}

/// The Details popover of the type settings: number styles, fractions, ligatures, stylistic sets and paragraph settings.
pub(super) fn details_popover(app: &mut App, ui: &mut Ui, region: Rect, st: &super::effects::PopState) {
    let ctx = ui.ctx().clone();
    let ids = st.ids.clone();
    let Some(t) = ids.first().and_then(|id| match app.doc.get(*id).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => Some(t.clone()),
        _ => None,
    }) else {
        app.props.pop = None;
        return;
    };
    let sum = if editing(app, &ids) { ts::session_summary(app) } else { nodes_summary(app, &ids) };
    let Some(sum) = sum else {
        app.props.pop = None;
        return;
    };
    let feats = sum.features.clone().unwrap_or_default();
    let family = sum.family.clone().unwrap_or_else(|| t.style.font_family.clone());
    let available = features_cached(&ctx, &family, sum.weight.unwrap_or(t.style.font_weight), sum.italic.unwrap_or(t.style.italic));
    let has = |tag: &str| available.is_empty() || available.iter().any(|f| f == tag);
    let sets: Vec<u32> = (1..=20u32).filter(|i| available.iter().any(|f| *f == format!("ss{i:02}"))).collect();
    let height = widgets::popover::HEADER_H + 8.0 + details_rows(sets.len()) * widgets::popover::ROW_H + 8.0;
    let val = |tag: &str| richtext::feature_value(&feats, tag);
    let pop = widgets::popover::show(&ctx, egui::Id::new("inspector-popover"), st.anchor, region, DETAILS_W, height, "Type settings", |ui, body| {
        let y = std::cell::Cell::new(0.0f32);
        let next = || {
            let v = y.get();
            y.set(v + widgets::popover::ROW_H);
            v
        };

        // ---- numbers
        let spacing = ["Default", "Tabular", "Proportional"];
        let cur = if val("tnum") == Some(1) {
            1
        } else if val("pnum") == Some(1) {
            2
        } else {
            0
        };
        detail_row(ui, body, next(), "Number spacing", !has("tnum"), |ui, r| {
            let items = spacing.map(String::from);
            if let Some(i) = dropdown(ui, r, "det-spacing", spacing[cur], &items) {
                let (tn, pn) = match i {
                    1 => (Some(1), None),
                    2 => (None, Some(1)),
                    _ => (None, None),
                };
                set_features(app, &ids, vec![("tnum", tn), ("pnum", pn)]);
            }
        });
        let figures = ["Default", "Lining", "Oldstyle"];
        let cur = if val("lnum") == Some(1) {
            1
        } else if val("onum") == Some(1) {
            2
        } else {
            0
        };
        detail_row(ui, body, next(), "Number style", !has("lnum") && !has("onum"), |ui, r| {
            let items = figures.map(String::from);
            if let Some(i) = dropdown(ui, r, "det-figures", figures[cur], &items) {
                let (l, o) = match i {
                    1 => (Some(1), None),
                    2 => (None, Some(1)),
                    _ => (None, None),
                };
                set_features(app, &ids, vec![("lnum", l), ("onum", o)]);
            }
        });
        for (label, tag, key) in [("Fractions", "frac", "det-frac"), ("Slashed zero", "zero", "det-zero"), ("Case sensitive forms", "case", "det-case")] {
            detail_row(ui, body, next(), label, !has(tag), |ui, r| {
                widgets::record(ui, key, r);
                if let Some(on) = widgets::popover::check(ui, r, key, val(tag) == Some(1)) {
                    set_features(app, &ids, vec![(tag, on.then_some(1))]);
                }
            });
        }
        // ligatures and contextual alternates are on unless switched off
        for (label, tag, key) in [("Ligatures", "liga", "det-liga"), ("Contextual alternates", "calt", "det-calt")] {
            detail_row(ui, body, next(), label, !has(tag), |ui, r| {
                widgets::record(ui, key, r);
                if let Some(on) = widgets::popover::check(ui, r, key, val(tag) != Some(0)) {
                    set_features(app, &ids, vec![(tag, (!on).then_some(0))]);
                }
            });
        }

        // ---- stylistic sets (only those the font has)
        if !sets.is_empty() {
            let top = next();
            detail_row(ui, body, top, "Stylistic sets", false, |_, _| {});
            for (row, chunk) in sets.chunks(SETS_PER_ROW).enumerate() {
                let line_y = next();
                for (i, set) in chunk.iter().enumerate() {
                    let tag = format!("ss{set:02}");
                    let on = val(&tag) == Some(1);
                    let x = body.left() + DETAIL_LABEL_X + i as f32 * (SET_CHIP_W + SET_CHIP_GAP);
                    let r = Rect::from_min_size(Pos2::new(x, body.top() + 8.0 + line_y), Vec2::new(SET_CHIP_W, 24.0));
                    widgets::record(ui, &format!("det-ss-{set}"), r);
                    let resp = ui.interact(r, ui.id().with(("det-ss", row, i)), Sense::click());
                    let bg = if on {
                        theme::BG_BRAND
                    } else if resp.hovered() {
                        theme::BG_TERTIARY
                    } else {
                        theme::BG_SECONDARY
                    };
                    ui.painter().rect_filled(r, theme::cr(theme::RADIUS_MEDIUM), bg);
                    ui.painter().text(
                        r.center(),
                        Align2::CENTER_CENTER,
                        format!("{set}"),
                        theme::font_body(),
                        if on { Color32::WHITE } else { theme::TEXT_SECONDARY },
                    );
                    resp.clone().on_hover_text(format!("Stylistic set {set}"));
                    if resp.clicked() {
                        set_features(app, &ids, vec![(tag.as_str(), (!on).then_some(1))]);
                    }
                }
            }
        }

        // ---- paragraph
        let sep = body.top() + 8.0 + y.get() - 4.0;
        widgets::hline(ui.painter(), body.left(), body.right(), sep, theme::BORDER);
        y.set(y.get() + 8.0);
        let p = t.paragraph.clone();
        detail_row(ui, body, next(), "Paragraph indent", false, |ui, r| {
            if let Some(v) = field::num_field(ui, r, "det-indent", Prefix::None, Some(p.indent), "") {
                set_text_props(app, &ids, |t| t.paragraph.indent = v.max(0.0));
            }
        });
        detail_row(ui, body, next(), "Paragraph spacing", false, |ui, r| {
            if let Some(v) = field::num_field(ui, r, "det-pspacing", Prefix::None, Some(t.style.paragraph_spacing), "") {
                set_base(app, &ids, |s| s.paragraph_spacing = v.max(0.0));
            }
        });
        detail_row(ui, body, next(), "List spacing", false, |ui, r| {
            if let Some(v) = field::num_field(ui, r, "det-lspacing", Prefix::None, Some(p.list_spacing), "") {
                set_text_props(app, &ids, |t| t.paragraph.list_spacing = v.max(0.0));
            }
        });
        detail_row(ui, body, next(), "Hanging punctuation", false, |ui, r| {
            widgets::record(ui, "det-hangp", r);
            if let Some(on) = widgets::popover::check(ui, r, "det-hangp", p.hanging_punctuation) {
                set_text_props(app, &ids, |t| t.paragraph.hanging_punctuation = on);
            }
        });
        detail_row(ui, body, next(), "Hanging lists", false, |ui, r| {
            if let Some(on) = widgets::popover::check(ui, r, "det-hangl", p.hanging_list) {
                set_text_props(app, &ids, |t| t.paragraph.hanging_list = on);
            }
        });
        detail_row(ui, body, next(), "Vertical trim", false, |ui, r| {
            let items = ["Standard", "Cap height"].map(String::from);
            let cur = if p.leading_trim == LeadingTrim::CapHeight { 1 } else { 0 };
            if let Some(i) = dropdown(ui, r, "det-trim", &items[cur], &items) {
                set_text_props(app, &ids, |t| t.paragraph.leading_trim = if i == 1 { LeadingTrim::CapHeight } else { LeadingTrim::None });
            }
        });
        detail_row(ui, body, next(), "Text direction", false, |ui, r| {
            let cur = match t.direction {
                TextDirection::Auto => 0,
                TextDirection::Ltr => 1,
                TextDirection::Rtl => 2,
            };
            widgets::record(ui, "det-dir", r);
            if let Some(i) = seg_rect(ui, r, "det-dir", &["Auto", "LTR", "RTL"], Some(cur)) {
                let d = [TextDirection::Auto, TextDirection::Ltr, TextDirection::Rtl][i];
                set_text_props(app, &ids, |t| t.direction = d);
            }
        });
    });
    if pop {
        app.props.pop = None;
    }
}

/// Shared text style editor popover: edits name/folder, family, weight, size, line height,
/// letter spacing, italic, decoration, and case, live-propagating changes to referencing nodes.
pub(super) fn style_edit_popover(app: &mut App, ui: &mut Ui, region: Rect, st: &super::effects::PopState) {
    let Some(key) = app.props.editing_text_style.clone() else {
        app.props.pop = None;
        return;
    };
    let Some(Style::Text(ts)) = app.doc.styles.get(&key).cloned() else {
        app.props.pop = None;
        app.props.editing_text_style = None;
        return;
    };
    let cur_name = app.doc.style_name(&key).to_string();
    let ctx = ui.ctx().clone();
    let pop = widgets::popover::show(
        &ctx,
        egui::Id::new("inspector-popover"),
        st.anchor,
        region,
        240.0,
        widgets::popover::height(9),
        "Edit text style",
        |ui, body| {
            widgets::popover::row(ui, body, 0, "Name", |ui, r| {
                if let Some(new_name) = field::text_input(ui, r, ("ts-name", &key), &cur_name) {
                    app.update_text_style(&key, Some(&new_name), ts.clone());
                }
            });
            widgets::popover::row(ui, body, 1, "Family", |ui, r| {
                let fams = families_cached(&ctx);
                if let Some(i) = dropdown(ui, r, ("ts-fam", &key), &ts.font_family, &fams) {
                    let mut next = ts.clone();
                    next.font_family = fams[i].clone();
                    app.update_text_style(&key, None, next);
                }
            });
            widgets::popover::row(ui, body, 2, "Weight", |ui, r| {
                let names: Vec<String> = WEIGHTS.iter().map(|w| w.0.to_string()).collect();
                let cur = weight_name(ts.font_weight);
                if let Some(i) = dropdown(ui, r, ("ts-weight", &key), cur, &names) {
                    let mut next = ts.clone();
                    next.font_weight = WEIGHTS[i].1;
                    app.update_text_style(&key, None, next);
                }
            });
            widgets::popover::row(ui, body, 3, "Size", |ui, r| {
                if let Some(v) = field::num_field(ui, r, ("ts-size", &key), Prefix::None, Some(ts.font_size), "px") {
                    let mut next = ts.clone();
                    next.font_size = v.max(1.0);
                    app.update_text_style(&key, None, next);
                }
            });
            widgets::popover::row(ui, body, 4, "Line height", |ui, r| {
                let lh = richtext::line_height_px(ts.line_height, ts.font_size).unwrap_or_else(|| ((ts.font_size * 1.21) * 10.0).round() / 10.0);
                if let Some(v) = field::num_field(ui, r, ("ts-lh", &key), Prefix::None, Some(lh), "px") {
                    let mut next = ts.clone();
                    next.line_height = LineHeight::Pixels(v.max(1.0));
                    app.update_text_style(&key, None, next);
                }
            });
            widgets::popover::row(ui, body, 5, "Spacing", |ui, r| {
                if let Some(v) = field::num_field(ui, r, ("ts-ls", &key), Prefix::None, Some(ts.letter_spacing), "px") {
                    let mut next = ts.clone();
                    next.letter_spacing = v;
                    app.update_text_style(&key, None, next);
                }
            });
            widgets::popover::row(ui, body, 6, "Italic", |ui, r| {
                if let Some(on) = widgets::popover::check(ui, r, ("ts-italic", &key), ts.italic) {
                    let mut next = ts.clone();
                    next.italic = on;
                    app.update_text_style(&key, None, next);
                }
            });
            widgets::popover::row(ui, body, 7, "Decoration", |ui, r| {
                let items = ["None", "Underline", "Strikethrough"].map(String::from);
                let cur = match ts.decoration {
                    TextDecoration::None => 0,
                    TextDecoration::Underline => 1,
                    TextDecoration::Strikethrough => 2,
                };
                if let Some(i) = dropdown(ui, r, ("ts-dec", &key), &items[cur], &items) {
                    let mut next = ts.clone();
                    next.decoration = [TextDecoration::None, TextDecoration::Underline, TextDecoration::Strikethrough][i];
                    app.update_text_style(&key, None, next);
                }
            });
            widgets::popover::row(ui, body, 8, "Case", |ui, r| {
                let items = ["Original", "Upper", "Lower", "Title"].map(String::from);
                let cur = match ts.case {
                    TextCase::Original | TextCase::SmallCaps => 0,
                    TextCase::Upper => 1,
                    TextCase::Lower => 2,
                    TextCase::Title => 3,
                };
                if let Some(i) = dropdown(ui, r, ("ts-case", &key), &items[cur], &items) {
                    let mut next = ts.clone();
                    next.case = [TextCase::Original, TextCase::Upper, TextCase::Lower, TextCase::Title][i];
                    app.update_text_style(&key, None, next);
                }
            });
        },
    );
    if pop {
        app.props.pop = None;
        app.props.editing_text_style = None;
    }
}
