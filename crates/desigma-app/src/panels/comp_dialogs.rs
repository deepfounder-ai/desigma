//! Component dialogs opened from the inspector, as in Figma: "Create component property",
//! "Edit … property" (variant values, slot settings, preferred values), "Component
//! configuration", "Expose properties from" nested instances, "Slot limits" and the
//! "Swap instance" picker. Plus Quick insert (Shift+I) and the canvas pills for
//! "Multi-editing" and "Return to instance".

use crate::app::App;
use crate::icons::{self, Icon};
use crate::theme;
use crate::widgets::{self, popover};
use desigma_doc::*;
use egui::{Align2, Color32, Context, Id, Pos2, Rect, Sense, Stroke, StrokeKind, TextEdit, Ui, Vec2};

const W: f32 = 264.0;
const PAD: f32 = 16.0;
const ROW: f32 = 32.0;
const FIELD_X: f32 = 104.0;
const DESC_H: f32 = 72.0;

/// Which kind of property a form creates or edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PropTag {
    Variant,
    Boolean,
    InstanceSwap,
    Text,
    Slot,
}

impl PropTag {
    pub fn of(k: &PropKind) -> Self {
        match k {
            PropKind::Variant { .. } => PropTag::Variant,
            PropKind::Boolean => PropTag::Boolean,
            PropKind::InstanceSwap { .. } => PropTag::InstanceSwap,
            PropKind::Text => PropTag::Text,
            PropKind::Slot(_) => PropTag::Slot,
        }
    }
    fn word(self) -> &'static str {
        match self {
            PropTag::Variant => "variant",
            PropTag::Boolean => "boolean",
            PropTag::InstanceSwap => "instance swap",
            PropTag::Text => "text",
            PropTag::Slot => "slot",
        }
    }
}

/// Fields of a create / edit property form.
#[derive(Clone, Debug)]
pub struct PropForm {
    pub owner: NodeId,
    pub tag: PropTag,
    /// Editing this existing property (its current name); None when creating.
    pub orig: Option<String>,
    pub name: String,
    /// Text default, or the first value of a new variant property.
    pub text: String,
    pub boolean: bool,
    pub instance: Option<NodeId>,
    pub preferred: Vec<NodeId>,
    pub slot: SlotSettings,
    /// Variant values being edited: (original value, current text), in display order.
    pub values: Vec<(String, String)>,
    /// Layer field to bind once created (the layer's property control).
    pub bind: Option<(NodeId, OverrideField)>,
    pub fresh: bool,
}

#[derive(Clone, Debug)]
pub enum Kind {
    Prop(PropForm),
    Config {
        comp: NodeId,
        description: String,
        link: String,
        fresh: bool,
    },
    Expose {
        owner: NodeId,
    },
    SlotLimits {
        slot: NodeId,
    },
    /// Swap picker for an instance (whole instance) or an instance swap property value.
    Swap {
        inst: NodeId,
        prop: Option<String>,
        owner_default: Option<NodeId>,
        query: String,
    },
}

#[derive(Clone, Debug)]
pub struct Dialog {
    pub anchor: Rect,
    results: Results,
    pub kind: Kind,
}

impl Dialog {
    pub fn new(anchor: Rect, kind: Kind) -> Self {
        Self { anchor, kind, results: Results::default() }
    }

    /// "Create component property" for `owner`.
    pub fn create(doc: &Document, anchor: Rect, owner: NodeId, tag: PropTag, bind: Option<(NodeId, OverrideField)>) -> Self {
        let default_name = match tag {
            PropTag::Variant => "Property",
            PropTag::Boolean => "Boolean",
            PropTag::InstanceSwap => "Instance",
            PropTag::Text => "Text",
            PropTag::Slot => "Slot",
        };
        let taken: Vec<String> = prop_defs_any(doc, owner).into_iter().map(|p| p.name).collect();
        let mut name = default_name.to_string();
        let mut i = 1;
        while taken.contains(&name) {
            i += 1;
            name = format!("{default_name} {i}");
        }
        // A text layer's property starts from its current text; a nested instance's from its component.
        let text = match bind.and_then(|(n, _)| doc.get(n)).map(|n| &n.kind) {
            Some(NodeKind::Text(t)) => t.content.clone(),
            _ if tag == PropTag::Variant => "Default".into(),
            _ => String::new(),
        };
        let instance = bind.and_then(|(n, _)| doc.get(n)).and_then(instance_component).or_else(|| first_component(doc, owner));
        Dialog::new(
            anchor,
            Kind::Prop(PropForm {
                owner,
                tag,
                orig: None,
                name,
                text,
                boolean: true,
                instance,
                preferred: Vec::new(),
                slot: SlotSettings::default(),
                values: Vec::new(),
                bind,
                fresh: true,
            }),
        )
    }

    /// "Edit … property" for property `name` of `owner`.
    pub fn edit_prop(doc: &Document, owner: NodeId, name: &str) -> Option<Self> {
        let def = doc.get(owner)?.component.props.iter().find(|p| p.name == name)?.clone();
        let mut f = PropForm {
            owner,
            tag: PropTag::of(&def.kind),
            orig: Some(def.name.clone()),
            name: def.name.clone(),
            text: String::new(),
            boolean: true,
            instance: None,
            preferred: Vec::new(),
            slot: SlotSettings::default(),
            values: Vec::new(),
            bind: None,
            fresh: true,
        };
        match (&def.kind, &def.default) {
            (PropKind::Variant { options }, _) => f.values = options.iter().map(|o| (o.clone(), o.clone())).collect(),
            (PropKind::Text, PropValue::Text(t)) => f.text = t.clone(),
            (PropKind::Boolean, PropValue::Bool(b)) => f.boolean = *b,
            (PropKind::InstanceSwap { preferred }, v) => {
                f.preferred = preferred.clone();
                if let PropValue::Instance(c) = v {
                    f.instance = Some(*c);
                }
            }
            (PropKind::Slot(s), _) => f.slot = s.clone(),
            _ => {}
        }
        Some(Dialog::new(Rect::from_min_size(Pos2::new(0.0, 120.0), Vec2::new(1.0, 24.0)), Kind::Prop(f)))
    }
}

fn prop_defs_any(doc: &Document, owner: NodeId) -> Vec<ComponentPropDef> {
    doc.get(owner).map(|o| o.component.props.clone()).unwrap_or_default()
}

fn first_component(doc: &Document, not: NodeId) -> Option<NodeId> {
    all_components(doc).into_iter().find(|c| *c != not && set_of_variant(doc, *c) != Some(not))
}

/// Every main component, sorted by its label.
pub fn all_components(doc: &Document) -> Vec<NodeId> {
    let mut v: Vec<NodeId> = doc.nodes.values().filter(|n| matches!(n.kind, NodeKind::Component(_)) && !is_library_node(doc, n.id)).map(|n| n.id).collect();
    v.sort_by_key(|id| comp_label(doc, *id));
    v
}

/// "Set / Variant" or the component's name.
pub fn comp_label(doc: &Document, comp: NodeId) -> String {
    let Some(c) = doc.get(comp) else { return "Missing component".into() };
    match set_of_variant(doc, comp).and_then(|s| doc.get(s)) {
        Some(set) => format!("{} / {}", set.name, c.name),
        None => c.name.clone(),
    }
}

// ---------------------------------------------------------------- small widgets

/// Single-line text field bound to `text`; returns true when Enter was pressed in it.
fn line_edit(ui: &mut Ui, rect: Rect, id: Id, text: &mut String, hint: &str, focus: bool) -> bool {
    let focused = ui.memory(|m| m.has_focus(id));
    let p = ui.painter();
    p.rect_filled(rect, theme::cr(theme::RADIUS_MEDIUM), theme::BG_SECONDARY);
    if focused {
        p.rect_stroke(rect, theme::cr(theme::RADIUS_MEDIUM), Stroke::new(1.0, theme::BORDER_SELECTED), StrokeKind::Inside);
    }
    let font = theme::font_body();
    let te = TextEdit::singleline(text)
        .id(id)
        .font(font.clone())
        .text_color(theme::TEXT)
        .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(8, 0)))
        .vertical_align(egui::Align::Center)
        .hint_text(egui::RichText::new(hint).font(font).color(theme::TEXT_TERTIARY))
        .min_size(rect.size())
        .desired_width(rect.width());
    let out = ui.put(rect, te);
    if focus && !focused {
        out.request_focus();
        if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), id) {
            let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(text.chars().count()));
            st.cursor.set_char_range(Some(all));
            st.store(ui.ctx(), id);
        }
    }
    out.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
}

fn label(ui: &Ui, x: f32, y: f32, text: &str) {
    ui.painter().text(Pos2::new(x, y + 12.0), Align2::LEFT_CENTER, crate::i18n::tr(text), theme::font_body(), theme::TEXT_SECONDARY);
}

fn heading(ui: &Ui, x: f32, y: f32, text: &str) {
    ui.painter().text(Pos2::new(x, y + 12.0), Align2::LEFT_CENTER, crate::i18n::tr(text), theme::font_body_strong(), theme::TEXT);
}

/// 28x16 switch; returns the new state when clicked.
pub fn switch(ui: &mut Ui, rect: Rect, key: &str, on: bool) -> Option<bool> {
    let r = ui.interact(rect, ui.id().with(("switch", key)), Sense::click());
    widgets::record(ui, &format!("toggle:{key}"), rect);
    let sw = Rect::from_min_size(Pos2::new(rect.left(), rect.center().y - 8.0), Vec2::new(28.0, 16.0));
    let p = ui.painter();
    let bg = if on {
        theme::BG_BRAND
    } else if r.hovered() {
        theme::BG_TERTIARY
    } else {
        theme::BG_SECONDARY
    };
    p.rect_filled(sw, theme::cr(8), bg);
    let kx = if on { sw.right() - 8.0 } else { sw.left() + 8.0 };
    p.circle_filled(Pos2::new(kx, sw.center().y), 6.0, Color32::WHITE);
    r.clicked().then_some(!on)
}

fn primary_button(ui: &mut Ui, rect: Rect, key: &str, text: &str, enabled: bool) -> bool {
    widgets::record(ui, key, rect);
    crate::comments::ui::button(ui, rect, key.to_string(), text, true, enabled).clicked()
}

/// A list of component chips with remove buttons and a "+" picker (preferred values).
fn component_chips(ui: &mut Ui, x: f32, y: f32, w: f32, key: &str, list: &mut Vec<NodeId>, names: &[(NodeId, String)]) -> f32 {
    heading(ui, x, y, "Preferred values");
    let plus = Rect::from_min_size(Pos2::new(x + w - 24.0, y), Vec2::splat(24.0));
    let opts: Vec<String> = names.iter().map(|(_, n)| n.clone()).collect();
    widgets::record(ui, &format!("{key}:add"), plus);
    if let Some(i) = crate::widgets::menu::dropdown_icon(ui, plus, (key, "add"), Icon::Plus, &opts) {
        let id = names[i].0;
        if !list.contains(&id) {
            list.push(id);
        }
    }
    let mut yy = y + 28.0;
    let mut remove = None;
    for (i, c) in list.iter().enumerate() {
        let r = Rect::from_min_size(Pos2::new(x, yy), Vec2::new(w, 24.0));
        let name = names.iter().find(|(id, _)| id == c).map(|(_, n)| n.as_str()).unwrap_or("Missing component");
        let p = ui.painter();
        p.rect_filled(r, theme::cr(theme::RADIUS_MEDIUM), theme::BG_SECONDARY);
        icons::paint(p, Icon::Instance, Pos2::new(r.left() + 12.0, r.center().y), 12.0, theme::TEXT_SECONDARY);
        let shown = widgets::elide(p, name, &theme::font_body(), w - 56.0);
        p.text(Pos2::new(r.left() + 24.0, r.center().y), Align2::LEFT_CENTER, shown, theme::font_body(), theme::TEXT);
        let x_r = Rect::from_min_size(Pos2::new(r.right() - 24.0, r.top()), Vec2::splat(24.0));
        if widgets::icon_button(ui, x_r, (key, i), Icon::Close, false, "Remove").clicked() {
            remove = Some(i);
        }
        yy += 28.0;
    }
    if let Some(i) = remove {
        list.remove(i);
    }
    yy - y
}

fn none_or(n: Option<u32>) -> String {
    n.map(|v| v.to_string()).unwrap_or_else(|| "None".into())
}

fn count_dropdown(ui: &mut Ui, r: Rect, key: &str, v: Option<u32>) -> Option<Option<u32>> {
    let mut opts = vec!["None".to_string()];
    opts.extend((1..=20).map(|i| i.to_string()));
    widgets::record(ui, key, r);
    crate::widgets::menu::dropdown(ui, r, key.to_string(), &none_or(v), &opts).map(|i| if i == 0 { None } else { Some(i as u32) })
}

// ---------------------------------------------------------------- the inspector dialogs

/// Draws the open component dialog next to the inspector (`region`), if any.
pub fn show(app: &mut App, ui: &mut Ui, region: Rect) {
    let Some(mut d) = app.ui.comp_dialog.take() else { return };
    let ctx = ui.ctx().clone();
    let anchor = if d.anchor.width() <= 1.0 { Rect::from_min_size(Pos2::new(region.left(), region.top() + 120.0), Vec2::new(1.0, 24.0)) } else { d.anchor };
    let names: Vec<(NodeId, String)> = all_components(&app.doc).into_iter().map(|c| (c, comp_label(&app.doc, c))).collect();
    let mut keep = true;
    match &mut d.kind {
        Kind::Prop(f) => {
            let editing = f.orig.is_some();
            let title = if editing { format!("Edit {} property", f.tag.word()) } else { "Create component property".to_string() };
            let h = prop_form_height(f);
            let mut submit = false;
            let close = popover::show(&ctx, Id::new("comp-dialog"), anchor, region, W, h, &title, |ui, body| {
                submit = prop_form(ui, body, f, &names);
            });
            if submit && !editing {
                let (kind, default) = form_kind(f);
                if app.create_prop(f.owner, &f.name, kind, default, f.bind).is_some() {
                    keep = false;
                }
            } else if close || submit {
                if editing {
                    apply_edit(app, f);
                }
                keep = false;
            }
        }
        Kind::Config { comp, description, link, fresh } => {
            let comp = *comp;
            let simplify = app.doc.get(comp).is_some_and(|c| c.component.simplify_instances);
            let mut simplify_to: Option<bool> = None;
            let h = popover::HEADER_H + 8.0 + 28.0 + DESC_H + 12.0 + 28.0 + 28.0 + 36.0 + 16.0;
            let close = popover::show(&ctx, Id::new("comp-dialog"), anchor, region, 300.0, h, "Component configuration", |ui, body| {
                let x = body.left() + PAD;
                let w = body.width() - 2.0 * PAD;
                let mut y = body.top() + 8.0;
                heading(ui, x, y, "Description");
                y += 28.0;
                let dr = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, DESC_H));
                widgets::record(ui, "config-description", dr);
                crate::comments::ui::text_box(ui, dr, Id::new("config-description"), description, "How to use this component", *fresh);
                *fresh = false;
                y += DESC_H + 12.0;
                heading(ui, x, y, "Link");
                y += 28.0;
                let lr = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, 28.0));
                widgets::record(ui, "config-link", lr);
                line_edit(ui, lr, Id::new("config-link"), link, "Link to documentation", false);
                y += 36.0;
                let sr = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, 24.0));
                widgets::record(ui, "config-simplify", sr);
                if let Some(v) = popover::check(ui, sr, "config-simplify", simplify) {
                    simplify_to = Some(v);
                }
                ui.painter().text(
                    Pos2::new(sr.left() + 22.0, sr.center().y),
                    Align2::LEFT_CENTER,
                    crate::i18n::tr("Simplify all instances"),
                    theme::font_body(),
                    theme::TEXT,
                );
            });
            if let Some(v) = simplify_to {
                app.set_simplify_instances(comp, v);
            }
            if close {
                let (d2, l2) = (description.clone(), link.clone());
                app.set_component_info(comp, &d2, &l2);
                keep = false;
            }
        }
        Kind::Expose { owner } => {
            let owner = *owner;
            let cands = nested_instances_with_props(&app.doc, owner);
            let mut exposed = app.doc.get(owner).map(|o| o.component.exposed.clone()).unwrap_or_default();
            let rows = cands.len().max(1);
            let h = popover::HEADER_H + 8.0 + rows as f32 * ROW + 8.0;
            let labels: Vec<(NodeId, String, String)> = cands
                .iter()
                .map(|c| {
                    let n = app.doc.get(*c);
                    let name = n.map(|n| n.name.clone()).unwrap_or_default();
                    let src = n.and_then(instance_component).map(|m| comp_label(&app.doc, m)).unwrap_or_default();
                    (*c, name, src)
                })
                .collect();
            let mut changed = false;
            let close = popover::show(&ctx, Id::new("comp-dialog"), anchor, region, W, h, "Expose properties from", |ui, body| {
                let x = body.left() + PAD;
                let mut y = body.top() + 8.0;
                if labels.is_empty() {
                    label(ui, x, y, "No nested instances with properties");
                }
                for (id, name, src) in &labels {
                    let r = Rect::from_min_size(Pos2::new(x, y), Vec2::new(body.width() - 2.0 * PAD, 24.0));
                    widgets::record(ui, &format!("expose:{name}"), r);
                    let on = exposed.contains(id);
                    if let Some(v) = popover::check(ui, r, ("expose", id.0), on) {
                        if v {
                            exposed.push(*id);
                        } else {
                            exposed.retain(|e| e != id);
                        }
                        changed = true;
                    }
                    let p = ui.painter();
                    p.text(Pos2::new(r.left() + 24.0, r.center().y), Align2::LEFT_CENTER, name, theme::font_body(), theme::TEXT);
                    let nw = widgets::text_width(p, name, &theme::font_body());
                    let shown = widgets::elide(p, src, &theme::font_small(), r.width() - 40.0 - nw);
                    p.text(Pos2::new(r.left() + 32.0 + nw, r.center().y), Align2::LEFT_CENTER, shown, theme::font_small(), theme::TEXT_TERTIARY);
                    y += ROW;
                }
            });
            if changed {
                // Keep the main's order: the order the nested instances appear in.
                let ordered: Vec<NodeId> = cands.iter().copied().filter(|c| exposed.contains(c)).collect();
                app.set_exposed(owner, &ordered);
            }
            if close {
                keep = false;
            }
        }
        Kind::SlotLimits { slot } => {
            let slot = *slot;
            let checks = slot_checks(&app.doc, slot);
            let issues = checks.iter().filter(|(_, ok)| !ok).count();
            let h = popover::HEADER_H + 8.0 + checks.len().max(1) as f32 * ROW + 40.0;
            let title = if issues == 0 { "Slot limits".to_string() } else { format!("Slot limits · {issues} issue{}", if issues == 1 { "" } else { "s" }) };
            let mut view = false;
            let close = popover::show(&ctx, Id::new("comp-dialog"), anchor, region, W, h, &title, |ui, body| {
                let x = body.left() + PAD;
                let mut y = body.top() + 8.0;
                if checks.is_empty() {
                    label(ui, x, y, "No limits set for this slot");
                    y += ROW;
                }
                for (msg, ok) in &checks {
                    let p = ui.painter();
                    let (ic, col) = if *ok { (Icon::Ok, theme::TEXT_SUCCESS) } else { (Icon::Warning, theme::TEXT_WARNING) };
                    icons::paint(p, ic, Pos2::new(x + 8.0, y + 12.0), 14.0, col);
                    let shown = widgets::elide(p, msg, &theme::font_body(), body.width() - 2.0 * PAD - 24.0);
                    p.text(Pos2::new(x + 24.0, y + 12.0), Align2::LEFT_CENTER, shown, theme::font_body(), theme::TEXT);
                    y += ROW;
                }
                let r = Rect::from_min_size(Pos2::new(x, y), Vec2::new(96.0, 28.0));
                widgets::record(ui, "slot-view-layers", r);
                if crate::comments::ui::button(ui, r, "slot-view-layers", "View layers", false, true).clicked() {
                    view = true;
                }
            });
            if view {
                let kids = app.doc.get(slot).map(|n| n.children.clone()).unwrap_or_default();
                app.selection = if kids.is_empty() { vec![slot] } else { kids };
                keep = false;
            } else if close {
                keep = false;
            }
        }
        Kind::Swap { inst, prop, owner_default, query } => {
            let inst = *inst;
            let q = query.to_lowercase();
            let mine = app.doc.get(inst).and_then(instance_component);
            // Instance swap property: its preferred values come first (Figma "Preferred").
            let preferred: Vec<NodeId> = prop
                .as_ref()
                .and_then(|p| mine.and(app.doc.get(inst)).and_then(instance_component).and_then(|m| prop_defs(&app.doc, m).into_iter().find(|d| d.name == *p)))
                .and_then(|d| match d.kind {
                    PropKind::InstanceSwap { preferred } => Some(preferred),
                    _ => None,
                })
                .unwrap_or_default();
            let mut names = names.clone();
            names.sort_by_key(|(c, _)| !preferred.contains(c));

            let list: Vec<&(NodeId, String)> = names
                .iter()
                .filter(|(c, n)| {
                    (q.is_empty() || n.to_lowercase().contains(&q))
                        && !would_nest_in_itself(&app.doc, *c, app.doc.get(inst).and_then(|i| i.parent))
                        && Some(*c) != *owner_default
                })
                .collect();
            let rows = list.len().clamp(1, 10);
            let h = popover::HEADER_H + 8.0 + 28.0 + 8.0 + rows as f32 * 28.0 + 8.0;
            let mut picked = None;
            let title = "Swap instance";
            let close = popover::show(&ctx, Id::new("comp-dialog"), anchor, region, W, h, title, |ui, body| {
                let x = body.left() + PAD;
                let w = body.width() - 2.0 * PAD;
                let mut y = body.top() + 8.0;
                let sr = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, 28.0));
                widgets::record(ui, "swap-search", sr);
                let area = Rect::from_min_size(Pos2::new(x - 8., y + 36.), Vec2::new(w + 16., rows as f32 * 28.));
                let enter = d.results.update(ui, area, 28., list.len(), query);
                line_edit(ui, sr, Id::new("swap-search"), query, "Search components", true);
                if query.to_lowercase() != q {
                    ctx.request_repaint();
                    return;
                }
                y += 36.0;
                if list.is_empty() {
                    label(ui, x, y, "No components found");
                }
                if enter {
                    picked = Some(list[d.results.selected].0);
                }
                super::clipped(ui, area, |ui| {
                    y -= d.results.offset;
                    for (i, (c, n)) in list.iter().enumerate() {
                        if y >= area.bottom() {
                            break;
                        }
                        if y + 28. <= area.top() {
                            y += 28.;
                            continue;
                        }
                        let r = Rect::from_min_size(Pos2::new(x - 8.0, y), Vec2::new(w + 16.0, 28.0));
                        widgets::record(ui, &format!("swap:{n}"), r);
                        let resp = ui.interact(r, ui.id().with(("swap-row", c.0)), Sense::click());
                        if resp.hovered() && ui.input(|i| i.pointer.delta() != Vec2::ZERO) {
                            d.results.selected = i;
                        }
                        let p = ui.painter();
                        if resp.hovered() || i == d.results.selected || Some(*c) == mine {
                            p.rect_filled(
                                r,
                                theme::cr(theme::RADIUS_MEDIUM),
                                if i == d.results.selected {
                                    theme::BG_SELECTED
                                } else if resp.hovered() {
                                    theme::BG_HOVER
                                } else {
                                    theme::BG_SECONDARY
                                },
                            );
                        }
                        icons::paint(
                            p,
                            if preferred.contains(c) { Icon::Ok } else { Icon::Component },
                            Pos2::new(x + 6.0, r.center().y),
                            12.0,
                            theme::TEXT_COMPONENT,
                        );
                        let shown = widgets::elide(p, n, &theme::font_body(), w - 24.0);
                        p.text(Pos2::new(x + 20.0, r.center().y), Align2::LEFT_CENTER, shown, theme::font_body(), theme::TEXT);
                        if resp.clicked() {
                            picked = Some(*c);
                        }
                        y += 28.0;
                    }
                });
            });
            if let Some(c) = picked {
                match prop.clone() {
                    Some(p) => app.set_instance_prop(inst, &p, Some(PropValue::Instance(c))),
                    None => app.swap_instance(inst, c),
                }
                keep = false;
            } else if close {
                keep = false;
            }
        }
    }
    if keep && app.ui.comp_dialog.is_none() {
        app.ui.comp_dialog = Some(d);
    }
}

fn form_kind(f: &PropForm) -> (PropKind, PropValue) {
    match f.tag {
        PropTag::Variant => (PropKind::Variant { options: vec![f.text.trim().to_string()] }, PropValue::Variant(f.text.trim().to_string())),
        PropTag::Boolean => (PropKind::Boolean, PropValue::Bool(f.boolean)),
        PropTag::Text => (PropKind::Text, PropValue::Text(f.text.clone())),
        PropTag::InstanceSwap => (PropKind::InstanceSwap { preferred: f.preferred.clone() }, PropValue::Instance(f.instance.unwrap_or(NodeId(0)))),
        PropTag::Slot => (PropKind::Slot(f.slot.clone()), PropValue::Bool(true)),
    }
}

/// Applies an edit form: rename first, then the definition (or variant values).
fn apply_edit(app: &mut App, f: &PropForm) {
    let Some(orig) = f.orig.clone() else { return };
    let name = f.name.trim().to_string();
    if f.tag == PropTag::Variant {
        let renames: Vec<(String, String)> = f.values.iter().filter(|(a, b)| a != b.trim()).map(|(a, b)| (a.clone(), b.trim().to_string())).collect();
        let order: Vec<String> = f.values.iter().map(|(_, b)| b.trim().to_string()).collect();
        let cur_order: Vec<String> = f.values.iter().map(|(a, _)| a.clone()).collect();
        if name != orig || !renames.is_empty() || order != cur_order {
            app.edit_variant_prop(f.owner, &orig, &name, &renames, &order);
        }
        return;
    }
    let mut cur = orig.clone();
    if !name.is_empty() && name != orig {
        app.rename_prop_def(f.owner, &orig, &name);
        if app.doc.get(f.owner).is_some_and(|o| o.component.props.iter().any(|p| p.name == name)) {
            cur = name;
        }
    }
    let (kind, default) = form_kind(f);
    let unchanged = app.doc.get(f.owner).and_then(|o| o.component.props.iter().find(|p| p.name == cur)).is_some_and(|d| d.kind == kind && d.default == default);
    if !unchanged {
        app.update_prop_def(f.owner, &cur, kind, default);
    }
}

fn prop_form_height(f: &PropForm) -> f32 {
    let editing = f.orig.is_some();
    let mut h = popover::HEADER_H + 8.0 + ROW; // name
    match f.tag {
        PropTag::Variant if editing => h += 28.0 + f.values.len() as f32 * 28.0 + 4.0,
        PropTag::Variant | PropTag::Text | PropTag::Boolean => h += ROW,
        PropTag::InstanceSwap => h += ROW + 32.0 + f.preferred.len() as f32 * 28.0,
        PropTag::Slot => h += 28.0 + DESC_H + 12.0 + 28.0 + 2.0 * ROW + 3.0 * 28.0 + 32.0 + f.slot.preferred.len() as f32 * 28.0,
    }
    if !editing {
        h += 44.0;
    }
    h + 8.0
}

/// Body of the create / edit property dialog. Returns true when it is submitted.
fn prop_form(ui: &mut Ui, body: Rect, f: &mut PropForm, names: &[(NodeId, String)]) -> bool {
    let editing = f.orig.is_some();
    let x = body.left() + PAD;
    let w = body.width() - 2.0 * PAD;
    let fx = body.left() + FIELD_X;
    let fw = body.right() - PAD - fx;
    let mut y = body.top() + 8.0;
    let mut enter = false;
    label(ui, x, y, "Name");
    let nr = Rect::from_min_size(Pos2::new(fx, y), Vec2::new(fw, 24.0));
    widgets::record(ui, "prop-form-name", nr);
    enter |= line_edit(ui, nr, Id::new("prop-form-name"), &mut f.name, "Name", f.fresh);
    f.fresh = false;
    y += ROW;
    match f.tag {
        PropTag::Variant if editing => {
            heading(ui, x, y, "Values");
            y += 28.0;
            let mut swap: Option<(usize, usize)> = None;
            let n = f.values.len();
            for i in 0..n {
                let r = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w - 48.0, 24.0));
                widgets::record(ui, &format!("prop-form-value:{i}"), r);
                line_edit(ui, r, Id::new(("prop-form-value", i)), &mut f.values[i].1, "Value", false);
                let up = Rect::from_min_size(Pos2::new(r.right() + 2.0, y), Vec2::splat(22.0));
                let down = Rect::from_min_size(Pos2::new(r.right() + 24.0, y), Vec2::splat(22.0));
                widgets::record(ui, &format!("prop-form-up:{i}"), up);
                widgets::record(ui, &format!("prop-form-down:{i}"), down);
                if i > 0 && widgets::icon_button(ui, up, ("val-up", i), Icon::ChevronUp, false, "Move up").clicked() {
                    swap = Some((i, i - 1));
                }
                if i + 1 < n && widgets::icon_button(ui, down, ("val-down", i), Icon::ChevronDown, false, "Move down").clicked() {
                    swap = Some((i, i + 1));
                }
                y += 28.0;
            }
            if let Some((a, b)) = swap {
                f.values.swap(a, b);
            }
            y += 4.0;
        }
        PropTag::Variant | PropTag::Text => {
            label(ui, x, y, "Value");
            let r = Rect::from_min_size(Pos2::new(fx, y), Vec2::new(fw, 24.0));
            widgets::record(ui, "prop-form-value", r);
            enter |= line_edit(ui, r, Id::new("prop-form-value"), &mut f.text, "", false);
            y += ROW;
        }
        PropTag::Boolean => {
            label(ui, x, y, "Value");
            let r = Rect::from_min_size(Pos2::new(fx, y), Vec2::new(fw, 24.0));
            if let Some(v) = switch(ui, r, "prop-form-bool", f.boolean) {
                f.boolean = v;
            }
            ui.painter().text(
                Pos2::new(r.left() + 36.0, r.center().y),
                Align2::LEFT_CENTER,
                if f.boolean { "True" } else { "False" },
                theme::font_body(),
                theme::TEXT,
            );
            y += ROW;
        }
        PropTag::InstanceSwap => {
            label(ui, x, y, "Value");
            let r = Rect::from_min_size(Pos2::new(fx, y), Vec2::new(fw, 24.0));
            let opts: Vec<String> = names.iter().map(|(_, n)| n.clone()).collect();
            let cur = f.instance.and_then(|c| names.iter().find(|(id, _)| *id == c)).map(|(_, n)| n.clone()).unwrap_or_else(|| "Choose component".into());
            widgets::record(ui, "prop-form-instance", r);
            if let Some(i) = crate::widgets::menu::dropdown(ui, r, "prop-form-instance".to_string(), &cur, &opts) {
                f.instance = Some(names[i].0);
            }
            y += ROW + 4.0;
            y += component_chips(ui, x, y, w, "prop-form-preferred", &mut f.preferred, names);
        }
        PropTag::Slot => {
            heading(ui, x, y, "Description");
            y += 28.0;
            let dr = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, DESC_H));
            widgets::record(ui, "slot-description", dr);
            crate::comments::ui::text_box(ui, dr, Id::new("slot-description"), &mut f.slot.description, "How to use this slot", false);
            y += DESC_H + 12.0;
            heading(ui, x, y, "Settings");
            y += 28.0;
            label(ui, x, y, "Minimum layers");
            if let Some(v) = count_dropdown(ui, Rect::from_min_size(Pos2::new(fx + 24.0, y), Vec2::new(fw - 24.0, 24.0)), "slot-min", f.slot.min_layers) {
                f.slot.min_layers = v;
            }
            y += ROW;
            label(ui, x, y, "Maximum layers");
            if let Some(v) = count_dropdown(ui, Rect::from_min_size(Pos2::new(fx + 24.0, y), Vec2::new(fw - 24.0, 24.0)), "slot-max", f.slot.max_layers) {
                f.slot.max_layers = v;
            }
            y += ROW;
            for (key, text, val) in [
                ("slot-preferred-only", "Only allow preferred instances", &mut f.slot.preferred_only),
                ("slot-empty", "By default, display empty slot", &mut f.slot.empty_by_default),
                ("slot-fill", "By default, fill items on slot's counter axis", &mut f.slot.fill_counter_axis),
            ] {
                let r = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, 24.0));
                widgets::record(ui, key, r);
                if let Some(v) = popover::check(ui, r, key, *val) {
                    *val = v;
                }
                let shown = widgets::elide(ui.painter(), text, &theme::font_body(), w - 24.0);
                ui.painter().text(Pos2::new(r.left() + 22.0, r.center().y), Align2::LEFT_CENTER, shown, theme::font_body(), theme::TEXT);
                y += 28.0;
            }
            y += 4.0;
            let mut pref = f.slot.preferred.clone();
            y += component_chips(ui, x, y, w, "slot-preferred", &mut pref, names);
            f.slot.preferred = pref;
        }
    }
    if !editing {
        let bw = 120.0;
        let r = Rect::from_min_size(Pos2::new(body.right() - PAD - bw, y + 8.0), Vec2::new(bw, 28.0));
        let ok = !f.name.trim().is_empty() && (f.tag != PropTag::InstanceSwap || f.instance.is_some());
        return primary_button(ui, r, "prop-form-create", "Create property", ok) || (enter && ok);
    }
    enter
}

// ---------------------------------------------------------------- Quick insert

/// One scroll model for the swap and insert menus. A keyboard move scrolls
/// the active row into view even if the mouse is parked over another row.
#[derive(Clone, Debug, Default)]
struct Results {
    query: String,
    selected: usize,
    offset: f32,
}
impl Results {
    fn update(&mut self, ui: &Ui, area: Rect, row: f32, count: usize, query: &str) -> bool {
        if self.query != query {
            *self = Self { query: query.to_owned(), ..Default::default() };
        }
        let (down, up, enter) = ui.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
            )
        });
        self.selected = (self.selected + usize::from(down)).saturating_sub(usize::from(up)).min(count.saturating_sub(1));
        let height = row * count as f32;
        super::wheel_scroll(ui, area, &mut self.offset, height);
        if down || up {
            let y = self.selected as f32 * row;
            self.offset = self.offset.min(y).max(y + row - area.height());
        }
        super::scrollbar(ui, area, self.offset, height);
        enter && count > 0
    }
}

/// Quick insert (Shift+I): search the file's components and insert one at the view centre.
pub fn quick_insert(app: &mut App, ctx: &Context) {
    let Some(mut query) = app.ui.quick_insert.take() else { return };
    let screen = ctx.content_rect();
    let library = app.library_entries();
    let mut list: Vec<_> = app.local_components().into_iter().map(|e| (Some(e.id), e.name, None)).collect();
    list.extend(library.iter().map(|e| (None, format!("{}  /  {}", e.library_name, e.name), Some(e))));
    let q = query.to_lowercase();
    list.retain(|(_, n, _)| n.to_lowercase().contains(&q));
    let sel_id = Id::new("quick-insert-sel");
    let mut results: Results = ctx.data(|d| d.get_temp(sel_id)).unwrap_or_default();
    let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let rows = list.len().clamp(1, 8);
    let w = 420.0_f32.min((screen.width() - 16.).max(320.));
    let h = 16.0 + 32.0 + 12.0 + rows as f32 * 32.0 + 12.0 + 32.0 + 16.0;
    let rect = Rect::from_min_size(
        Pos2::new(screen.center().x - w / 2.0, (screen.top() + 120.).min(screen.bottom() - h - 8.).max(screen.top() + 8.)),
        Vec2::new(w, h),
    );
    let mut insert = None;
    let mut go_main = false;
    let mut close = esc;
    egui::Area::new(Id::new("quick-insert")).order(egui::Order::Foreground).fixed_pos(screen.min).interactable(true).show(ctx, |ui| {
        let scrim = ui.allocate_rect(screen, Sense::click());
        if scrim.clicked() && !rect.contains(scrim.interact_pointer_pos().unwrap_or(Pos2::ZERO)) {
            close = true;
        }
        let p = ui.painter().clone();
        widgets::menu_panel(&p, rect, theme::MENU_RADIUS);
        widgets::hline(&p, rect.left(), rect.right(), rect.bottom() - 56., theme::BORDER);
        let x = rect.left() + 16.0;
        let iw = w - 32.0;
        let mut y = rect.top() + 16.0;
        let sr = Rect::from_min_size(Pos2::new(x, y), Vec2::new(iw, 32.0));
        widgets::record(ui, "quick-insert-search", sr);
        let area = Rect::from_min_size(Pos2::new(x, y + 44.), Vec2::new(iw, rows as f32 * 32.));
        let enter = results.update(ui, area, 32., list.len(), &query);
        let before = query.clone();
        line_edit(ui, sr, Id::new("quick-insert-search"), &mut query, "Search components", true);
        if query != before {
            ctx.request_repaint();
            return;
        }
        y += 44.0;
        if list.is_empty() {
            p.text(Pos2::new(x, y + 16.0), Align2::LEFT_CENTER, crate::i18n::tr("No matching components"), theme::font_body(), theme::TEXT_SECONDARY);
        }
        if enter {
            insert = Some(results.selected);
        }
        super::clipped(ui, area, |ui| {
            let p = ui.painter().clone();
            y -= results.offset;
            for (i, (_, n, _)) in list.iter().enumerate() {
                if y >= area.bottom() {
                    break;
                }
                if y + 32. <= area.top() {
                    y += 32.;
                    continue;
                }
                let r = Rect::from_min_size(Pos2::new(x, y), Vec2::new(iw, 30.0));
                widgets::record(ui, &format!("quick-insert:{n}"), r);
                let resp = ui.interact(r, ui.id().with(("qi-row", i)), Sense::click());
                if resp.hovered() && ui.input(|i| i.pointer.delta() != Vec2::ZERO) {
                    results.selected = i;
                }
                if i == results.selected {
                    p.rect_filled(r, theme::cr(theme::RADIUS_MEDIUM), theme::BG_SELECTED);
                }
                icons::paint(&p, Icon::Component, Pos2::new(r.left() + 14.0, r.center().y), 14.0, theme::TEXT_COMPONENT);
                let shown = widgets::elide(&p, n, &theme::font_body(), iw - 46.);
                p.text(Pos2::new(r.left() + 32.0, r.center().y), Align2::LEFT_CENTER, shown, theme::font_body(), theme::TEXT);
                if resp.clicked() {
                    insert = Some(i);
                }
                y += 32.0;
            }
        });
        let by = rect.bottom() - 16.0 - 32.0;
        let ins = Rect::from_min_size(Pos2::new(rect.right() - 16.0 - 80.0, by), Vec2::new(80.0, 32.0));
        let gm = Rect::from_min_size(Pos2::new(ins.left() - 8.0 - 170.0, by), Vec2::new(170.0, 32.0));
        widgets::record(ui, "quick-insert-insert", ins);
        widgets::record(ui, "quick-insert-main", gm);
        if crate::comments::ui::button(ui, gm, "qi-main", "Go to main component", false, list.get(results.selected).is_some_and(|entry| entry.0.is_some()))
            .clicked()
        {
            go_main = true;
        }
        if crate::comments::ui::button(ui, ins, "qi-insert", "Insert", true, !list.is_empty()).clicked() {
            insert = Some(results.selected);
        }
    });
    let sel = results.selected;
    ctx.data_mut(|d| d.insert_temp(sel_id, if close || insert.is_some() || go_main { Results::default() } else { results }));
    if let Some((id, _, entry)) = insert.and_then(|i| list.get(i)) {
        if let Some(e) = entry {
            let at = app.view.to_page(app.canvas_rect.min, app.canvas_rect.center());
            app.drop_library_asset(&e.library_id, &e.key, at);
        } else if let Some(id) = id {
            app.insert_at_view_center(*id);
        }
        return;
    }
    if go_main {
        if let Some((Some(id), _, _)) = list.get(sel) {
            app.go_to_main_component(*id);
        }
        return;
    }
    if !close {
        app.ui.quick_insert = Some(query);
    }
}

// ---------------------------------------------------------------- canvas pills

/// "Multi-editing ×" and "↶ Return to instance ×" pills above the toolbar.
pub fn canvas_pills(app: &mut App, ctx: &Context) {
    if app.ui.multi_edit && !app.multi_edit_available() {
        app.ui.multi_edit = false;
    }
    let canvas = app.canvas_rect;
    let mut pills: Vec<(&'static str, &'static str)> = Vec::new();
    if app.ui.multi_edit {
        pills.push(("multi", "Multi-editing"));
    }
    if app.ui.return_to.is_some() {
        pills.push(("return", "Return to instance"));
    }
    if pills.is_empty() {
        return;
    }
    let font = theme::font_body_strong();
    let mut y = canvas.bottom() - 72.0 - 40.0;
    for (key, text) in pills {
        let tw = ctx.fonts_mut(|f| f.layout_no_wrap(crate::i18n::tr(text).to_string(), font.clone(), theme::TEXT).size().x);
        let icon_w = if key == "return" { 28.0 } else { 0.0 };
        let w = 12.0 + icon_w + tw + 12.0 + 28.0;
        let r = Rect::from_min_size(Pos2::new(canvas.center().x - w / 2.0, y), Vec2::new(w, 36.0));
        egui::Area::new(Id::new(("canvas-pill", key))).order(egui::Order::Foreground).fixed_pos(r.min).show(ctx, |ui| {
            ui.allocate_rect(r, Sense::hover());
            let p = ui.painter();
            widgets::menu_panel(p, r, theme::RADIUS_LARGE);
            let mut x = r.left() + 12.0;
            if key == "return" {
                icons::paint(p, Icon::Undo, Pos2::new(x + 8.0, r.center().y), 14.0, theme::TEXT);
                x += icon_w;
            }
            let tr = Rect::from_min_size(Pos2::new(x - 4.0, r.top() + 4.0), Vec2::new(tw + 8.0, 28.0));
            widgets::record(ui, &format!("pill:{key}"), tr);
            let resp = ui.interact(tr, ui.id().with(("pill-main", key)), Sense::click());
            if resp.hovered() && key == "return" {
                p.rect_filled(tr, theme::cr(theme::RADIUS_MEDIUM), theme::BG_HOVER);
            }
            p.text(Pos2::new(x, r.center().y), Align2::LEFT_CENTER, crate::i18n::tr(text), font.clone(), theme::TEXT);
            let xr = Rect::from_min_size(Pos2::new(r.right() - 32.0, r.top() + 6.0), Vec2::splat(24.0));
            widgets::record(ui, &format!("pill-close:{key}"), xr);
            let closed = widgets::icon_button(ui, xr, ("pill-x", key), Icon::Close, false, "").clicked();
            match key {
                "multi" if closed => app.ui.multi_edit = false,
                "return" if resp.clicked() => app.return_to_instance(),
                "return" if closed => app.ui.return_to = None,
                _ => {}
            }
        });
        y -= 44.0;
    }
}

/// Opens the swap picker for an instance (or one of its instance swap property values).
pub fn open_swap(app: &mut App, anchor: Rect, inst: NodeId, prop: Option<String>) {
    app.ui.comp_dialog = Some(Dialog::new(anchor, Kind::Swap { inst, prop, owner_default: None, query: String::new() }));
}

/// The kind icon shown in a property row.
pub fn kind_icon(k: &PropKind) -> Icon {
    match k {
        PropKind::Variant { .. } => Icon::Instance,
        PropKind::Boolean => Icon::BoolProp,
        PropKind::InstanceSwap { .. } => Icon::SwapProp,
        PropKind::Text => Icon::Text,
        PropKind::Slot(_) => Icon::Radius,
    }
}

/// Short summary after a property's name: "Small, Medium" / "True" / default text.
pub fn prop_summary(doc: &Document, def: &ComponentPropDef) -> String {
    match (&def.kind, &def.default) {
        (PropKind::Variant { options }, _) => options.join(", "),
        (PropKind::Boolean, PropValue::Bool(b)) => if *b { "True" } else { "False" }.into(),
        (PropKind::Text, PropValue::Text(t)) => t.clone(),
        (PropKind::InstanceSwap { .. }, PropValue::Instance(c)) => doc.get(*c).map(|n| n.name.clone()).unwrap_or_default(),
        (PropKind::Slot(s), _) => {
            let mut parts = Vec::new();
            if let Some(m) = s.min_layers {
                parts.push(format!("min {m}"));
            }
            if let Some(m) = s.max_layers {
                parts.push(format!("max {m}"));
            }
            if parts.is_empty() {
                "Slot".into()
            } else {
                parts.join(", ")
            }
        }
        _ => String::new(),
    }
}

/// Paints an "i" info row (delete protection notes, component descriptions).
pub fn info_row(ui: &Ui, rect: Rect, icon: Icon, color: Color32, text: &str) -> f32 {
    let p = ui.painter();
    icons::paint(p, icon, Pos2::new(rect.left() + 7.0, rect.top() + 9.0), 14.0, color);
    let galley = p.layout(crate::i18n::tr(text).to_string(), theme::font_small(), theme::TEXT_SECONDARY, rect.width() - 22.0);
    let h = galley.size().y.max(18.0);
    p.galley(Pos2::new(rect.left() + 22.0, rect.top() + 1.0), galley, theme::TEXT_SECONDARY);
    h
}
