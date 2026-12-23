//! Inspector sections for components and instances, as in Figma: the instance's property
//! controls (exposed nested instances and slots included), the Properties list of a main
//! component or set (pill rows you rename, edit, reorder and delete), "Current variant",
//! delete-protection notes and the property controls of layers inside a main component.

use super::comp_dialogs::{self as dlg, Dialog, Kind, PropTag};
use super::properties::{row_end, section_sep, sublabel, title, Pane};
use crate::app::App;
use crate::icons::{self, Icon};
use crate::theme;
use crate::widgets;
use crate::widgets::field;
use crate::widgets::menu::{dropdown, popup_menu, MenuItem, MenuResult};
use desigma_doc::*;
use egui::{Align2, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

/// Draws the component-related sections for a single selected layer, right
/// below the name header. Each section ends with a separator.
pub(super) fn sections(app: &mut App, ui: &mut Ui, pane: &mut Pane, id: NodeId) {
    let Some(n) = app.doc.get(id).cloned() else { return };
    match &n.kind {
        NodeKind::Instance { .. } if is_top_instance(&n) => {
            instance_header(app, ui, pane, id);
            instance_props(app, ui, pane, id);
            overrides_row(app, ui, pane, id);
        }
        NodeKind::Component(_) if set_of_variant(&app.doc, id).is_some() => {
            current_variant(app, ui, pane, id);
        }
        NodeKind::Component(_) | NodeKind::ComponentSet(_) => {
            component_props(app, ui, pane, id);
        }
        _ => {
            if n.component.slot && is_linked(&n) {
                slot_section(app, ui, pane, id);
            }
            if is_linked(&n) {
                overrides_row(app, ui, pane, id);
            } else {
                layer_controls(app, ui, pane, id);
            }
        }
    }
}

// ---------------------------------------------------------------- delete protection

/// "This component is used in N designs and can't be deleted." (component spec 06).
fn protection_row(app: &mut App, ui: &mut Ui, pane: &mut Pane, id: NodeId) {
    let Some(n) = app.doc.get(id) else { return };
    let uses = usage_count(&app.doc, id);
    let is_set = matches!(n.kind, NodeKind::ComponentSet(_));
    let variant = set_of_variant(&app.doc, id).is_some();
    let nested = instances_of(&app.doc, id).iter().any(|i| app.doc.get(*i).and_then(|x| x.parent).is_some_and(|p| enclosing_component(&app.doc, p).is_some()));
    if let Some(desc) = component_description(&app.doc, id) {
        let r = pane.rect(theme::SECTION_CONTENT_X, 0.0, theme::SECTION_CONTENT_W + 24.0, 18.0);
        let h = dlg::info_row(ui, r, Icon::Info, theme::TEXT_TERTIARY, &desc);
        pane.y += h + 8.0;
    }
    if uses == 0 {
        return;
    }
    let what = if is_set {
        "One or more variants are used in designs. This component set can't be deleted.".to_string()
    } else if variant {
        format!("This variant is used in {uses} design{} and can't be deleted.", if uses == 1 { "" } else { "s" })
    } else if nested {
        "This component is used inside other components and can't be deleted.".to_string()
    } else {
        format!("This component is used in {uses} design{} and can't be deleted.", if uses == 1 { "" } else { "s" })
    };
    let r = pane.rect(theme::SECTION_CONTENT_X, 0.0, theme::SECTION_CONTENT_W + 24.0, 18.0);
    widgets::record(ui, "protection-note", r);
    let h = dlg::info_row(ui, r, Icon::Info, theme::TEXT_SECONDARY, &what);
    pane.y += h + 8.0;
}

// ---------------------------------------------------------------- instance

fn instance_header(app: &mut App, ui: &mut Ui, pane: &mut Pane, inst: NodeId) {
    let comp = app.main_of(inst);
    let row = pane.rect(theme::SECTION_CONTENT_X, 0.0, theme::SECTION_CONTENT_W, 20.0);
    if let Some(info) = library_instance_info(&app.doc, inst) {
        crate::libraries::instance_library_row(ui, row, &info);
    } else {
        let text = if comp.is_some() { "From this file" } else { "Missing component" };
        ui.painter().text(row.left_center(), Align2::LEFT_CENTER, crate::i18n::tr(text), theme::font_body(), theme::TEXT_SECONDARY);
    }
    if comp.is_some() {
        let go = Rect::from_center_size(Pos2::new(row.right() + 11., row.center().y), Vec2::splat(22.));
        widgets::record(ui, "hdr:Go to main component", go);
        if widgets::icon_button(ui, go, ("main-source", inst), Icon::Instance, false, "Go to main component").clicked() {
            app.go_to_main_with_return();
        }
    }
    pane.y += 24.;
    if let Some(desc) = component_description(&app.doc, inst) {
        let r = pane.rect(theme::SECTION_CONTENT_X, 0.0, theme::SECTION_CONTENT_W + 24.0, 18.0);
        let h = dlg::info_row(ui, r, Icon::Info, theme::TEXT_TERTIARY, &desc);
        pane.y += h + 8.0;
    }
    if let Some(link) = comp.and_then(|c| app.doc.get(props_owner(&app.doc, c))).map(|o| o.component.doc_link.clone()).filter(|l| !l.is_empty()) {
        let r = pane.rect(theme::SECTION_CONTENT_X, 0.0, theme::SECTION_CONTENT_W, 18.0);
        let resp = ui.interact(r, ui.id().with("doc-link"), Sense::click());
        let shown = widgets::elide(ui.painter(), &link, &theme::font_small(), r.width() - 20.0);
        icons::paint(ui.painter(), Icon::Link, Pos2::new(r.left() + 7.0, r.center().y), 12.0, theme::TEXT_BRAND);
        ui.painter().text(Pos2::new(r.left() + 20.0, r.center().y), Align2::LEFT_CENTER, shown, theme::font_small(), theme::TEXT_BRAND);
        if resp.clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(link));
        }
        pane.y += 26.0;
    }
    if let Some(anchor) = app.ui.inst_menu {
        let changed = has_changes(app, inst);
        let items = [
            MenuItem::new("Go to main component").shortcut("Ctrl+Alt+Shift+K").disabled(comp.is_none()),
            MenuItem::new("Swap instance"),
            MenuItem::new("Select matching layers").sep(),
            MenuItem::new("Push changes to main component").disabled(!changed),
            MenuItem::new("Reset all changes").disabled(!changed).sep(),
            MenuItem::new("Detach instance").shortcut("Ctrl+Alt+B"),
        ];
        match popup_menu(ui.ctx(), egui::Id::new("inst-menu"), anchor.left_bottom() + Vec2::new(-200.0, 2.0), 224.0, &items, Some(anchor)) {
            MenuResult::Picked(i) => {
                app.ui.inst_menu = None;
                match i {
                    0 => app.go_to_main_with_return(),
                    1 => dlg::open_swap(app, anchor, inst, None),
                    2 => app.select_matching_layers(),
                    3 => app.push_changes_to_main(inst),
                    4 => app.reset_selection(),
                    _ => app.detach_selection(),
                }
            }
            MenuResult::Closed => app.ui.inst_menu = None,
            MenuResult::Open => {}
        }
    }
}

fn has_changes(app: &App, inst: NodeId) -> bool {
    let mut any = false;
    app.doc.walk(inst, |n, _| {
        if !n.component.overrides.is_empty() || (n.id == inst && !n.component.values.is_empty()) {
            any = true;
        }
    });
    any
}

/// The slot copy in instance `inst` bound to slot property `name`.
fn slot_copy(doc: &Document, inst: NodeId, name: &str) -> Option<NodeId> {
    let mut found = None;
    doc.walk(inst, |n, _| {
        if found.is_none() && n.component.slot && n.component.bindings.get(&OverrideField::SlotContent).is_some_and(|p| p == name) {
            found = Some(n.id);
        }
    });
    found
}

/// Property controls of an instance, then those of its exposed nested instances.
fn instance_props(app: &mut App, ui: &mut Ui, pane: &mut Pane, inst: NodeId) {
    let Some(comp) = app.main_of(inst) else { return };
    let defs = prop_defs(&app.doc, comp);
    let nested = exposed_copies(&app.doc, inst);
    if defs.is_empty() && nested.is_empty() {
        section_sep(ui, pane, false);
        return;
    }
    for def in &defs {
        prop_control(app, ui, pane, inst, def, "");
    }
    for n in nested {
        let Some(c) = app.doc.get(n).and_then(instance_component) else { continue };
        let nested_defs = prop_defs(&app.doc, c);
        if nested_defs.is_empty() {
            continue;
        }
        let name = app.doc.get(n).map(|x| x.name.clone()).unwrap_or_default();
        pane.y += 4.0;
        let r = pane.rect(theme::SECTION_CONTENT_X, 0.0, theme::SECTION_CONTENT_W, 20.0);
        let resp = ui.interact(r, ui.id().with(("nested-head", n.0)), Sense::click());
        widgets::record(ui, &format!("nested:{name}"), r);
        ui.painter().text(Pos2::new(r.left(), r.center().y), Align2::LEFT_CENTER, &name, theme::font_body_strong(), theme::TEXT_SECONDARY);
        if resp.clicked() {
            // Indicates the corresponding layer.
            app.selection = vec![n];
        }
        pane.y += 24.0;
        for def in &nested_defs {
            prop_control(app, ui, pane, n, def, &format!("{name}/"));
        }
    }
    pane.y += 4.0;
    section_sep(ui, pane, false);
}

/// One instance property row: label and control (switch, field, dropdown, swap, slot state).
fn prop_control(app: &mut App, ui: &mut Ui, pane: &mut Pane, inst: NodeId, def: &ComponentPropDef, prefix: &str) {
    let value = prop_value(&app.doc, inst, def);
    let lab = pane.rect(theme::SECTION_CONTENT_X, 0.0, 92.0, theme::FIELD_HEIGHT);
    let is_set = app.doc.get(inst).is_some_and(|n| n.component.values.contains_key(&def.name));
    let shown = widgets::elide(ui.painter(), &def.name, &theme::font_body(), lab.width() - 4.0);
    ui.painter().text(
        Pos2::new(lab.left(), lab.center().y),
        Align2::LEFT_CENTER,
        shown,
        theme::font_body(),
        if is_set { theme::TEXT } else { theme::TEXT_SECONDARY },
    );
    let ctl = pane.col(1, 0.0);
    let key = format!("prop:{prefix}{}", def.name);
    widgets::record(ui, &key, ctl);
    match (&def.kind, &value) {
        (PropKind::Boolean, PropValue::Bool(b)) => {
            if let Some(v) = dlg::switch(ui, ctl, &key, *b) {
                app.set_instance_prop(inst, &def.name, Some(PropValue::Bool(v)));
            }
        }
        (PropKind::Text, PropValue::Text(s)) => {
            if let Some(v) = field::text_input(ui, ctl, &key, s) {
                app.set_instance_prop(inst, &def.name, Some(PropValue::Text(v)));
            }
        }
        (PropKind::Variant { options }, v) => {
            let cur = match v {
                PropValue::Variant(s) => s.clone(),
                _ => String::new(),
            };
            // Two values like True/False, Yes/No or On/Off read as a switch (Figma).
            if let Some((on_v, off_v)) = boolean_pair(options) {
                if let Some(b) = dlg::switch(ui, ctl, &key, cur == on_v) {
                    app.set_instance_prop(inst, &def.name, Some(PropValue::Variant(if b { on_v } else { off_v })));
                }
            } else if let Some(i) = dropdown(ui, ctl, &key, &cur, options) {
                app.set_instance_prop(inst, &def.name, Some(PropValue::Variant(options[i].clone())));
            }
        }
        (PropKind::InstanceSwap { preferred }, v) => {
            let cur = match v {
                PropValue::Instance(c) => app.doc.get(*c).map(|n| n.name.clone()).unwrap_or_default(),
                _ => String::new(),
            };
            let resp = ui.interact(ctl, ui.id().with(("swap-ctl", &key)), Sense::click());
            let p = ui.painter();
            p.rect_filled(ctl, theme::cr(theme::RADIUS_MEDIUM), if resp.hovered() { theme::BG_TERTIARY } else { theme::BG_SECONDARY });
            icons::paint(p, Icon::Instance, Pos2::new(ctl.left() + 10.0, ctl.center().y), 11.0, theme::TEXT_SECONDARY);
            let s = widgets::elide(p, &cur, &theme::font_menu(), ctl.width() - 36.0);
            p.text(Pos2::new(ctl.left() + 20.0, ctl.center().y), Align2::LEFT_CENTER, s, theme::font_menu(), theme::TEXT);
            icons::paint(p, Icon::ChevronDown, Pos2::new(ctl.right() - 12.0, ctl.center().y), 12.0, theme::ICON_SECONDARY);
            if resp.clicked() {
                let mut d = Dialog::new(ctl, Kind::Swap { inst, prop: Some(def.name.clone()), owner_default: None, query: String::new() });
                // Preferred values first: start the search empty but keep them listed on top.
                let _ = preferred;
                d.anchor = ctl;
                app.ui.comp_dialog = Some(d);
            }
        }
        (PropKind::Slot(_), _) => {
            let slot = slot_copy(&app.doc, inst, &def.name);
            let modified = slot.and_then(|s| app.doc.get(s)).is_some_and(|n| n.component.overrides.contains(&OverrideField::SlotContent));
            let checks = slot.map(|s| slot_checks(&app.doc, s)).unwrap_or_default();
            let p = ui.painter();
            p.text(
                Pos2::new(ctl.left(), ctl.center().y),
                Align2::LEFT_CENTER,
                crate::i18n::tr(if modified { "Modified" } else { "Default" }),
                theme::font_body(),
                theme::TEXT,
            );
            if let Some(s) = slot {
                let badge = Rect::from_min_size(Pos2::new(ctl.left() + 60.0, ctl.top() + 4.0), Vec2::new(ctl.width() - 60.0, ctl.height() - 8.0));
                if !checks.is_empty() {
                    let bad = checks.iter().any(|(_, ok)| !ok);
                    let text = format!("{} limit{}", checks.len(), if checks.len() == 1 { "" } else { "s" });
                    let resp = ui.interact(badge, ui.id().with(("slot-limits", &key)), Sense::click());
                    widgets::record(ui, &format!("slot-limits:{}", def.name), badge);
                    let p = ui.painter();
                    let col = if bad { theme::TEXT_WARNING } else { theme::TEXT_SECONDARY };
                    p.rect_stroke(badge, theme::cr(theme::RADIUS_SMALL), Stroke::new(1.0, col.gamma_multiply(0.6)), StrokeKind::Inside);
                    p.text(badge.center(), Align2::CENTER_CENTER, text, theme::font_small(), col);
                    if resp.clicked() {
                        app.ui.comp_dialog = Some(Dialog::new(ctl, Kind::SlotLimits { slot: s }));
                    }
                }
            }
        }
        _ => {}
    }
    // A value changed on this instance can be reset to the main's (Figma's reset arrow).
    if is_set && !matches!(def.kind, PropKind::Slot(_)) {
        let r = pane.rect(theme::SECTION_TRAILING_X, 0.0, theme::PANEL_ACTION_BUTTON, theme::PANEL_ACTION_BUTTON);
        widgets::record(ui, &format!("prop-reset:{prefix}{}", def.name), r);
        if widgets::icon_button(ui, r, ("prop-reset", &key), Icon::Reset, false, "Reset property").clicked() {
            app.set_instance_prop(inst, &def.name, None);
        }
    }
    row_end(pane);
}

/// Variant values that read as a switch: (on value, off value).
fn boolean_pair(options: &[String]) -> Option<(String, String)> {
    let [a, b] = options else { return None };
    let on = |s: &str| matches!(s.to_lowercase().as_str(), "true" | "yes" | "on");
    let off = |s: &str| matches!(s.to_lowercase().as_str(), "false" | "no" | "off");
    if on(a) && off(b) {
        Some((a.clone(), b.clone()))
    } else if on(b) && off(a) {
        Some((b.clone(), a.clone()))
    } else {
        None
    }
}

/// "Changed in this instance" row with a reset button, for instances and the
/// layers inside them.
fn overrides_row(app: &mut App, ui: &mut Ui, pane: &mut Pane, id: NodeId) {
    let Some(n) = app.doc.get(id) else { return };
    let fields: Vec<OverrideField> = n.component.overrides.iter().copied().collect();
    if fields.is_empty() {
        return;
    }
    let names: Vec<&str> = fields.iter().map(|f| override_name(*f)).collect();
    let r = pane.rect(theme::SECTION_CONTENT_X, 0.0, 128.0, theme::FIELD_HEIGHT);
    let shown = widgets::elide(ui.painter(), &format!("Changed: {}", names.join(", ")), &theme::font_body(), r.width());
    ui.painter().text(Pos2::new(r.left(), r.center().y), Align2::LEFT_CENTER, shown, theme::font_body(), theme::TEXT_SECONDARY);
    let btn = pane.rect(theme::FIELD_COL_X[1] + 24.0, 0.0, 64.0, theme::FIELD_HEIGHT);
    widgets::record(ui, "reset-overrides", btn);
    let resp = ui.interact(btn, ui.id().with("reset-overrides"), Sense::click());
    ui.painter().rect_filled(btn, theme::cr(theme::RADIUS_MEDIUM), if resp.hovered() { theme::BG_TERTIARY } else { theme::BG_SECONDARY });
    ui.painter().text(btn.center(), Align2::CENTER_CENTER, "Reset", theme::font_body(), theme::TEXT);
    if resp.clicked() {
        app.reset_node_overrides(id, &fields);
    }
    row_end(pane);
    pane.y += 4.0;
    section_sep(ui, pane, false);
}

fn override_name(f: OverrideField) -> &'static str {
    match f {
        OverrideField::Name => "name",
        OverrideField::Visible => "visibility",
        OverrideField::Locked => "lock",
        OverrideField::Opacity => "opacity",
        OverrideField::Blend => "blend",
        OverrideField::Size => "size",
        OverrideField::Transform => "position",
        OverrideField::Fills => "fill",
        OverrideField::Stroke => "stroke",
        OverrideField::Effects => "effects",
        OverrideField::CornerRadii => "radius",
        OverrideField::Characters => "text",
        OverrideField::TextStyle => "text style",
        OverrideField::Layout => "layout",
        OverrideField::MainComponent => "component",
        OverrideField::SlotContent => "slot content",
    }
}

/// A slot (in an instance) selected: its state, limits and More actions (spec 02E).
fn slot_section(app: &mut App, ui: &mut Ui, pane: &mut Pane, slot: NodeId) {
    let def = slot_prop_of(&app.doc, slot);
    let name = def.as_ref().map(|d| d.name.clone()).unwrap_or_else(|| "Slot".into());
    title(ui, pane, &name, None, false);
    let more = pane.rect(theme::SECTION_TRAILING_X, -theme::SECTION_TITLE_HEIGHT + 8.0, theme::PANEL_ACTION_BUTTON, theme::PANEL_ACTION_BUTTON);
    widgets::record(ui, "slot-more", more);
    let id = egui::Id::new("slot-more-menu");
    let open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    if widgets::icon_button(ui, more, "slot-more", Icon::More, open, "More actions").clicked() {
        ui.data_mut(|d| d.insert_temp(id, !open));
    }
    let modified = app.doc.get(slot).is_some_and(|n| n.component.overrides.contains(&OverrideField::SlotContent));
    sublabel(ui, pane, if modified { "Modified in this instance" } else { "Default content" });
    if let Some(PropKind::Slot(s)) = def.as_ref().map(|d| &d.kind) {
        if !s.description.is_empty() {
            let r = pane.rect(theme::SECTION_CONTENT_X, 0.0, theme::SECTION_CONTENT_W + 24.0, 18.0);
            let h = dlg::info_row(ui, r, Icon::Info, theme::TEXT_TERTIARY, &s.description);
            pane.y += h + 6.0;
        }
    }
    let checks = slot_checks(&app.doc, slot);
    if !checks.is_empty() {
        let r = pane.rect(theme::SECTION_CONTENT_X, 0.0, theme::SECTION_CONTENT_W, theme::FIELD_HEIGHT);
        widgets::record(ui, "slot-limits", r);
        let bad = checks.iter().filter(|(_, ok)| !ok).count();
        if crate::comments::ui::button(
            ui,
            r,
            "slot-limits-btn",
            &if bad == 0 { "Limits: all met".to_string() } else { format!("Limits: {bad} issue{}", if bad == 1 { "" } else { "s" }) },
            false,
            true,
        )
        .clicked()
        {
            app.ui.comp_dialog = Some(Dialog::new(r, Kind::SlotLimits { slot }));
        }
        pane.y += theme::FIELD_HEIGHT + 4.0;
    }
    if open {
        let has_kids = app.doc.get(slot).is_some_and(|n| !n.children.is_empty());
        let items = [MenuItem::new("Delete contents").disabled(!has_kids), MenuItem::new("Reset slot").disabled(!modified)];
        match popup_menu(ui.ctx(), id.with("popup"), more.left_bottom() + Vec2::new(-150.0, 2.0), 170.0, &items, Some(more)) {
            MenuResult::Picked(i) => {
                ui.data_mut(|d| d.insert_temp(id, false));
                if i == 0 {
                    app.clear_slot(slot);
                } else {
                    app.reset_slot(slot);
                }
            }
            MenuResult::Closed => {
                ui.data_mut(|d| d.insert_temp(id, false));
            }
            MenuResult::Open => {}
        }
    }
    pane.y += 4.0;
    section_sep(ui, pane, false);
}

// ---------------------------------------------------------------- main component

/// The "+" menu of Properties: Figma's "Create new property" and "Expose properties from".
fn prop_add_menu(app: &mut App, ui: &mut Ui, owner: NodeId) {
    let Some(anchor) = app.ui.prop_menu else { return };
    let can_expose = !nested_instances_with_props(&app.doc, owner).is_empty();
    let items = [
        MenuItem::new("Create new property").disabled(true),
        MenuItem::new("Variant").icon(Icon::Instance),
        MenuItem::new("Boolean").icon(Icon::BoolProp),
        MenuItem::new("Instance swap").icon(Icon::SwapProp),
        MenuItem::new("Text").icon(Icon::Text),
        MenuItem::new("Slot").icon(Icon::Radius).sep(),
        MenuItem::new("Expose properties from").disabled(true),
        MenuItem::new("Nested instances").icon(Icon::Component).disabled(!can_expose),
    ];
    match popup_menu(ui.ctx(), egui::Id::new("prop-add-menu"), anchor.left_bottom() + Vec2::new(-180.0, 2.0), 204.0, &items, Some(anchor)) {
        MenuResult::Picked(i) => {
            app.ui.prop_menu = None;
            let tag = match i {
                1 => Some(PropTag::Variant),
                2 => Some(PropTag::Boolean),
                3 => Some(PropTag::InstanceSwap),
                4 => Some(PropTag::Text),
                5 => Some(PropTag::Slot),
                _ => None,
            };
            match tag {
                Some(t) => app.ui.comp_dialog = Some(Dialog::create(&app.doc, anchor, owner, t, None)),
                None if i == 7 => app.ui.comp_dialog = Some(Dialog::new(anchor, Kind::Expose { owner })),
                None => {}
            }
        }
        MenuResult::Closed => app.ui.prop_menu = None,
        MenuResult::Open => {}
    }
}

const ROW_H: f32 = 28.0;

/// Properties of a main component or set: pill rows "◇ Size · Small, Medium". Double-click
/// renames, hover shows edit and delete, drag reorders, right-click opens the row menu.
fn component_props(app: &mut App, ui: &mut Ui, pane: &mut Pane, id: NodeId) {
    let owner = if matches!(app.doc.get(id).map(|n| &n.kind), Some(NodeKind::ComponentSet(_))) { id } else { app.prop_owner(id) };
    let defs = app.doc.get(owner).map(|n| n.component.props.clone()).unwrap_or_default();
    let exposed = app.doc.get(owner).map(|n| n.component.exposed.clone()).unwrap_or_default();
    let plus = pane.rect(theme::SECTION_TRAILING_X, 8.0, theme::PANEL_ACTION_BUTTON, theme::PANEL_ACTION_BUTTON);
    widgets::record(ui, "prop-add", plus);
    let empty = defs.is_empty() && exposed.is_empty();
    if title(ui, pane, if empty { "Add property" } else { "Properties" }, Some(Icon::Plus), empty) {
        app.ui.prop_menu = if app.ui.prop_menu.is_some() { None } else { Some(plus) };
    }
    let drag_id = egui::Id::new("prop-drag");
    let rename_id = egui::Id::new("prop-rename");
    let renaming: Option<String> = ui.data(|d| d.get_temp(rename_id));
    let dragging: Option<String> = ui.data(|d| d.get_temp(drag_id));
    let top = pane.oy + pane.y;
    let mut drop_at: Option<usize> = None;
    let mut row_menu: Option<(String, Rect)> = None;
    for (i, def) in defs.iter().enumerate() {
        let r = pane.rect(theme::SECTION_CONTENT_X, 0.0, theme::SECTION_CONTENT_W, ROW_H - 4.0);
        let key = format!("propdef:{}", def.name);
        widgets::record(ui, &key, r);
        if renaming.as_deref() == Some(def.name.as_str()) {
            let tid = ui.id().with(("prop-rename-field", &def.name));
            if let Some(new) = field::edit_text(ui, r, tid, &def.name, theme::font_body(), theme::TEXT, 28.0) {
                ui.data_mut(|d| d.remove::<String>(rename_id));
                app.rename_prop_def(owner, &def.name, &new);
            }
            if !ui.memory(|m| m.has_focus(tid)) {
                ui.memory_mut(|m| m.request_focus(tid));
            }
            icons::paint(ui.painter(), dlg::kind_icon(&def.kind), Pos2::new(r.left() + 12.0, r.center().y), 13.0, theme::TEXT_SECONDARY);
            pane.y += ROW_H;
            continue;
        }
        let resp = ui.interact(r.expand2(Vec2::new(0.0, 2.0)), ui.id().with(("prop-row", &def.name)), Sense::click_and_drag());
        let hot = resp.hovered() || dragging.as_deref() == Some(def.name.as_str());
        {
            let p = ui.painter();
            p.rect_filled(r, theme::cr(theme::RADIUS_MEDIUM), if hot { theme::BG_TERTIARY } else { theme::BG_SECONDARY });
            icons::paint(p, dlg::kind_icon(&def.kind), Pos2::new(r.left() + 12.0, r.center().y), 13.0, theme::TEXT_SECONDARY);
            let name_w = widgets::text_width(p, &def.name, &theme::font_body_strong()).min(r.width() - 40.0);
            let shown = widgets::elide(p, &def.name, &theme::font_body_strong(), r.width() - 40.0);
            p.text(Pos2::new(r.left() + 26.0, r.center().y), Align2::LEFT_CENTER, shown, theme::font_body_strong(), theme::TEXT);
            let summary = dlg::prop_summary(&app.doc, def);
            let room = r.width() - 26.0 - name_w - 12.0 - if hot { 52.0 } else { 6.0 };
            if !summary.is_empty() && room > 24.0 {
                let s = widgets::elide(p, &format!("· {summary}"), &theme::font_body(), room);
                p.text(Pos2::new(r.left() + 30.0 + name_w, r.center().y), Align2::LEFT_CENTER, s, theme::font_body(), theme::TEXT_SECONDARY);
            }
        }
        // Hover controls: edit property and delete (variant properties come from the variants).
        let edit_r = Rect::from_min_size(Pos2::new(r.right() - 48.0, r.top()), Vec2::new(22.0, r.height()));
        let del_r = Rect::from_min_size(Pos2::new(r.right() + 4.0, r.top()), Vec2::new(22.0, r.height()));
        widgets::record(ui, &format!("propedit:{}", def.name), edit_r);
        widgets::record(ui, &format!("propdel:{}", def.name), del_r);
        let pointer_in = ui.rect_contains_pointer(r.union(del_r));
        if pointer_in || dragging.is_none() && resp.hovered() {
            if widgets::icon_button(ui, edit_r, ("propedit", &def.name), Icon::Configure, false, "Edit property").clicked() {
                if let Some(mut d) = Dialog::edit_prop(&app.doc, owner, &def.name) {
                    d.anchor = r;
                    app.ui.comp_dialog = Some(d);
                }
            }
            if !matches!(def.kind, PropKind::Variant { .. })
                && widgets::icon_button(ui, del_r, ("propdel", &def.name), Icon::Minus, false, "Delete property").clicked()
            {
                delete_prop_checked(app, owner, def);
            }
        }
        if resp.double_clicked() {
            ui.data_mut(|d| d.insert_temp(rename_id, def.name.clone()));
        }
        if resp.secondary_clicked() {
            row_menu = Some((def.name.clone(), r));
        }
        if resp.drag_started() {
            ui.data_mut(|d| d.insert_temp(drag_id, def.name.clone()));
        }
        let _ = i;
        pane.y += ROW_H;
    }
    // Drag-reorder: an insertion line follows the pointer; release drops the row there.
    if let Some(name) = dragging.clone() {
        let pos = ui.ctx().pointer_latest_pos();
        let released = ui.input(|i| i.pointer.any_released());
        if let Some(pos) = pos {
            let idx = (((pos.y - top) / ROW_H).round().max(0.0) as usize).min(defs.len());
            let y = top + idx as f32 * ROW_H - 2.0;
            let x0 = pane.x0 + theme::SECTION_CONTENT_X;
            ui.painter().line_segment([Pos2::new(x0, y), Pos2::new(x0 + theme::SECTION_CONTENT_W, y)], Stroke::new(2.0, theme::BORDER_SELECTED));
            drop_at = Some(idx);
        }
        if released {
            ui.data_mut(|d| d.remove::<String>(drag_id));
            if let (Some(idx), Some(from)) = (drop_at, defs.iter().position(|d| d.name == name)) {
                let to = if idx > from { idx - 1 } else { idx };
                if to != from {
                    app.move_prop_def(owner, &name, to);
                }
            }
        }
    }
    // Nested instances whose properties are exposed (spec 02F): hover to remove.
    if !exposed.is_empty() {
        pane.y += 4.0;
        sublabel(ui, pane, "Nested instances");
        let mut remove = None;
        for e in &exposed {
            let name = app.doc.get(*e).map(|n| n.name.clone()).unwrap_or_else(|| "Missing layer".into());
            let r = pane.rect(theme::SECTION_CONTENT_X, 0.0, theme::SECTION_CONTENT_W, ROW_H - 4.0);
            widgets::record(ui, &format!("exposed:{name}"), r);
            let resp = ui.interact(r, ui.id().with(("exposed-row", e.0)), Sense::click());
            let p = ui.painter();
            p.rect_filled(r, theme::cr(theme::RADIUS_MEDIUM), if resp.hovered() { theme::BG_TERTIARY } else { theme::BG_SECONDARY });
            icons::paint(p, Icon::Instance, Pos2::new(r.left() + 12.0, r.center().y), 12.0, theme::TEXT_SECONDARY);
            p.text(Pos2::new(r.left() + 26.0, r.center().y), Align2::LEFT_CENTER, &name, theme::font_body(), theme::TEXT);
            let del_r = Rect::from_min_size(Pos2::new(r.right() + 4.0, r.top()), Vec2::new(22.0, r.height()));
            widgets::record(ui, &format!("exposed-del:{name}"), del_r);
            if (resp.hovered() || ui.rect_contains_pointer(del_r))
                && widgets::icon_button(ui, del_r, ("exposed-del", e.0), Icon::Minus, false, "Remove").clicked()
            {
                remove = Some(*e);
            }
            if resp.clicked() {
                app.selection = vec![*e];
            }
            pane.y += ROW_H;
        }
        if let Some(r) = remove {
            let left: Vec<NodeId> = exposed.iter().copied().filter(|x| *x != r).collect();
            app.set_exposed(owner, &left);
        }
    }
    if let Some((name, r)) = row_menu {
        ui.data_mut(|d| d.insert_temp(egui::Id::new("prop-row-menu"), (name, r)));
    }
    let menu: Option<(String, Rect)> = ui.data(|d| d.get_temp(egui::Id::new("prop-row-menu")));
    if let Some((name, r)) = menu {
        let variant = defs.iter().find(|d| d.name == name).is_some_and(|d| matches!(d.kind, PropKind::Variant { .. }));
        let items = [MenuItem::new("Edit property"), MenuItem::new("Rename"), MenuItem::new("Delete property").disabled(variant)];
        match popup_menu(ui.ctx(), egui::Id::new("prop-row-popup"), r.left_bottom() + Vec2::new(0.0, 2.0), 170.0, &items, Some(r)) {
            MenuResult::Picked(i) => {
                ui.data_mut(|d| d.remove::<(String, Rect)>(egui::Id::new("prop-row-menu")));
                match i {
                    0 => {
                        if let Some(mut d) = Dialog::edit_prop(&app.doc, owner, &name) {
                            d.anchor = r;
                            app.ui.comp_dialog = Some(d);
                        }
                    }
                    1 => {
                        ui.data_mut(|d| d.insert_temp(rename_id, name.clone()));
                    }
                    _ => {
                        if let Some(def) = defs.iter().find(|d| d.name == name) {
                            delete_prop_checked(app, owner, def);
                        }
                    }
                }
            }
            MenuResult::Closed => {
                ui.data_mut(|d| d.remove::<(String, Rect)>(egui::Id::new("prop-row-menu")));
            }
            MenuResult::Open => {}
        }
    }
    prop_add_menu(app, ui, owner);
    pane.y += 4.0;
    protection_row(app, ui, pane, id);
    section_sep(ui, pane, false);
}

/// Deletes a property, warning first when it would remove slot content from instances
/// (spec 02G: no silent destructive slot removal). A second click confirms.
fn delete_prop_checked(app: &mut App, owner: NodeId, def: &ComponentPropDef) {
    if matches!(def.kind, PropKind::Slot(_)) {
        let customised = components_of(&app.doc, owner)
            .iter()
            .flat_map(|c| instances_of(&app.doc, *c))
            .filter_map(|i| slot_copy(&app.doc, i, &def.name))
            .any(|s| app.doc.get(s).is_some_and(|n| n.component.overrides.contains(&OverrideField::SlotContent)));
        let confirmed = app.ui.confirm_delete_prop.as_ref().is_some_and(|(id, name, until)| *id == owner && *name == def.name && app.now <= *until);
        if customised && !confirmed {
            app.ui.confirm_delete_prop = Some((owner, def.name.clone(), app.now + 4.0));
            app.show_toast("Instances have custom content in this slot. Click delete again to remove the slot property.", true);
            return;
        }
    }
    app.ui.confirm_delete_prop = None;
    app.delete_prop_def(owner, &def.name);
}

/// "Current variant" for a selected variant (Figma): one editable value per variant property
/// of its set, "+" adds a variant, and a variant that repeats another's values is flagged.
fn current_variant(app: &mut App, ui: &mut Ui, pane: &mut Pane, id: NodeId) {
    let Some(set) = set_of_variant(&app.doc, id) else { return };
    let plus = pane.rect(theme::SECTION_TRAILING_X, 8.0, theme::PANEL_ACTION_BUTTON, theme::PANEL_ACTION_BUTTON);
    widgets::record(ui, "variant-add", plus);
    if title(ui, pane, "Current variant", Some(Icon::Plus), false) {
        app.add_variant_from(id);
        return;
    }
    let name = app.doc.get(id).map(|n| n.name.clone()).unwrap_or_default();
    let mine = parse_variant_name(&name);
    let keys: Vec<String> = app
        .doc
        .get(set)
        .map(|s| s.component.props.iter().filter(|d| matches!(d.kind, PropKind::Variant { .. })).map(|d| d.name.clone()).collect())
        .unwrap_or_default();
    for key in keys {
        let lab = pane.col(0, 0.0);
        ui.painter().text(Pos2::new(lab.left(), lab.center().y), Align2::LEFT_CENTER, &key, theme::font_body(), theme::TEXT_SECONDARY);
        let ctl = pane.col(1, 0.0);
        let cur = mine.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone()).unwrap_or_default();
        widgets::record(ui, &format!("variant-value:{key}"), ctl);
        if let Some(v) = field::text_input(ui, ctl, ("variant-value", &key), &cur) {
            app.set_variant_value_of(id, &key, &v);
        }
        row_end(pane);
    }
    if !variant_conflicts(&app.doc, id).is_empty() {
        sublabel(ui, pane, "Another variant has the same property values.");
    }
    prop_add_menu(app, ui, set);
    pane.y += 4.0;
    protection_row(app, ui, pane, id);
    section_sep(ui, pane, false);
}

// ---------------------------------------------------------------- layers inside a main component

/// The component a layer's property controls apply to, if the layer sits in a main component.
pub(super) fn layer_owner(doc: &Document, id: NodeId) -> Option<NodeId> {
    let n = doc.get(id)?;
    if is_linked(n) || matches!(n.kind, NodeKind::Component(_) | NodeKind::ComponentSet(_)) {
        return None;
    }
    let comp = enclosing_component(doc, n.parent?)?;
    Some(props_owner(doc, comp))
}

/// "Apply variable/property" control for `field` of layer `id` (Figma's hexagon button in the
/// Appearance title, the Text section and the instance header): pick a property of the right
/// kind, unlink, or create one bound to the layer.
pub(super) fn apply_prop_button(app: &mut App, ui: &mut Ui, rect: Rect, id: NodeId, field: OverrideField) {
    let Some(owner) = layer_owner(&app.doc, id) else { return };
    let tag = match field {
        OverrideField::Visible => PropTag::Boolean,
        OverrideField::Characters => PropTag::Text,
        OverrideField::MainComponent => PropTag::InstanceSwap,
        _ => return,
    };
    let bound = app.doc.get(id).and_then(|n| n.component.bindings.get(&field).cloned());
    let key = format!("apply-prop:{}", override_name(field));
    widgets::record(ui, &key, rect);
    let mid = egui::Id::new(("apply-prop-menu", id.0, override_name(field)));
    let open = ui.data(|d| d.get_temp::<bool>(mid)).unwrap_or(false);
    let tip = match tag {
        PropTag::InstanceSwap => "Apply instance swap property",
        _ => "Apply variable/property",
    };
    let icon = if tag == PropTag::InstanceSwap { Icon::SwapProp } else { Icon::Variables };
    if widgets::icon_button(ui, rect, ("apply-prop", id.0, override_name(field)), icon, open || bound.is_some(), tip).clicked() {
        ui.data_mut(|d| d.insert_temp(mid, !open));
    }
    if !open {
        return;
    }
    let defs: Vec<ComponentPropDef> = app.doc.get(owner).map(|o| o.component.props.clone()).unwrap_or_default();
    let matching: Vec<&ComponentPropDef> = defs.iter().filter(|d| PropTag::of(&d.kind) == tag).collect();
    let mut items: Vec<MenuItem> = Vec::new();
    items.push(MenuItem::new("Component properties").disabled(true));
    for d in &matching {
        items.push(MenuItem::new(d.name.clone()).icon(dlg::kind_icon(&d.kind)).checked(bound.as_deref() == Some(d.name.as_str())));
    }
    if let Some(last) = items.last_mut() {
        last.separator_after = true;
    }
    items.push(MenuItem::new("Create property…").icon(Icon::Plus));
    if bound.is_some() {
        items.push(MenuItem::new("Detach property").icon(Icon::Unlink));
    }
    match popup_menu(ui.ctx(), mid.with("popup"), rect.left_bottom() + Vec2::new(-180.0, 2.0), 204.0, &items, Some(rect)) {
        MenuResult::Picked(i) => {
            ui.data_mut(|d| d.insert_temp(mid, false));
            if i >= 1 && i <= matching.len() {
                let name = matching[i - 1].name.clone();
                app.bind_prop(id, field, Some(&name));
            } else if i == matching.len() + 1 {
                app.ui.comp_dialog = Some(Dialog::create(&app.doc, rect, owner, tag, Some((id, field))));
            } else if i == matching.len() + 2 {
                app.bind_prop(id, field, None);
            }
        }
        MenuResult::Closed => {
            ui.data_mut(|d| d.insert_temp(mid, false));
        }
        MenuResult::Open => {}
    }
}

/// Controls of a layer inside a main component: the Text row (content + property control) of
/// a text layer, and the slot row of a slot frame.
fn layer_controls(app: &mut App, ui: &mut Ui, pane: &mut Pane, id: NodeId) {
    let Some(owner) = layer_owner(&app.doc, id) else { return };
    let Some(n) = app.doc.get(id).cloned() else { return };
    let mut any = false;
    if let NodeKind::Text(t) = &n.kind {
        title(ui, pane, "Text", None, false);
        let r = pane.rect(theme::SECTION_CONTENT_X, 0.0, theme::SECTION_CONTENT_W - 4.0, theme::FIELD_HEIGHT);
        let btn = pane.rect(theme::SECTION_TRAILING_X, 0.0, theme::PANEL_ACTION_BUTTON, theme::PANEL_ACTION_BUTTON);
        match n.component.bindings.get(&OverrideField::Characters).cloned() {
            Some(prop) => {
                // Bound: show the property as a chip, like Figma.
                let p = ui.painter();
                p.rect_filled(r, theme::cr(theme::RADIUS_MEDIUM), theme::BG_SECONDARY);
                p.rect_stroke(r, theme::cr(theme::RADIUS_MEDIUM), Stroke::new(1.0, theme::CANVAS_COMPONENT.gamma_multiply(0.55)), StrokeKind::Inside);
                icons::paint(p, Icon::Text, Pos2::new(r.left() + 12.0, r.center().y), 12.0, theme::TEXT_COMPONENT);
                p.text(Pos2::new(r.left() + 26.0, r.center().y), Align2::LEFT_CENTER, &prop, theme::font_body(), theme::TEXT_COMPONENT);
                widgets::record(ui, "text-bound", r);
            }
            None => {
                widgets::record(ui, "text-content", r);
                let first_line = t.content.lines().next().unwrap_or_default().to_string();
                if let Some(v) = field::text_input(ui, r, ("layer-text", id.0), &first_line) {
                    app.edit_nodes(&[id], |n| {
                        if let NodeKind::Text(t) = &mut n.kind {
                            t.content = v.clone();
                        }
                    });
                }
            }
        }
        apply_prop_button(app, ui, btn, id, OverrideField::Characters);
        row_end(pane);
        any = true;
    }
    if n.component.slot {
        title(ui, pane, "Slot", None, false);
        let name = n.component.bindings.get(&OverrideField::SlotContent).cloned().unwrap_or_default();
        let r = pane.rect(theme::SECTION_CONTENT_X, 0.0, theme::SECTION_CONTENT_W - 4.0, theme::FIELD_HEIGHT);
        let p = ui.painter();
        p.rect_filled(r, theme::cr(theme::RADIUS_MEDIUM), theme::BG_SECONDARY);
        icons::paint(p, Icon::Radius, Pos2::new(r.left() + 12.0, r.center().y), 12.0, theme::TEXT_COMPONENT);
        p.text(Pos2::new(r.left() + 26.0, r.center().y), Align2::LEFT_CENTER, &name, theme::font_body(), theme::TEXT_COMPONENT);
        let edit = pane.rect(theme::SECTION_TRAILING_X, 0.0, theme::PANEL_ACTION_BUTTON, theme::PANEL_ACTION_BUTTON);
        widgets::record(ui, "slot-edit", edit);
        if widgets::icon_button(ui, edit, "slot-edit", Icon::Configure, false, "Edit slot property").clicked() {
            if let Some(mut d) = Dialog::edit_prop(&app.doc, owner, &name) {
                d.anchor = r;
                app.ui.comp_dialog = Some(d);
            }
        }
        row_end(pane);
        any = true;
    } else if can_be_slot(&app.doc, id) {
        // Convert to slot from the panel: a new slot property or an existing one.
        let slots: Vec<String> = app
            .doc
            .get(owner)
            .map(|o| o.component.props.iter().filter(|p| matches!(p.kind, PropKind::Slot(_))).map(|p| p.name.clone()).collect())
            .unwrap_or_default();
        title(ui, pane, "Slot", None, true);
        let r = pane.rect(theme::SECTION_CONTENT_X, 0.0, theme::SECTION_CONTENT_W, theme::FIELD_HEIGHT);
        let mut opts = vec!["New slot property".to_string()];
        opts.extend(slots.iter().cloned());
        widgets::record(ui, "convert-to-slot", r);
        if let Some(i) = dropdown(ui, r, "convert-to-slot", "Convert to slot", &opts) {
            if i == 0 {
                app.convert_to_slot(id, None);
            } else {
                app.convert_to_slot(id, Some(&opts[i]));
            }
        }
        row_end(pane);
        any = true;
    }
    if any {
        pane.y += 4.0;
        section_sep(ui, pane, false);
    }
}
