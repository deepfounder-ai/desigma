//! UI tests for components and instances.

use super::*;
use crate::app::RailItem;
use desigma_doc::{OverrideField, PropValue};

fn center(app: &App, id: NodeId) -> DV {
    crate::util::rect_center(&crate::util::world_aabb(&app.doc, id))
}

fn ctrl_alt() -> Modifiers {
    Modifiers { alt: true, ctrl: true, command: true, ..Default::default() }
}

fn child_of(d: &desigma_doc::Document, parent: NodeId, name: &str) -> NodeId {
    *d.get(parent).unwrap().children.iter().find(|c| d.get(**c).unwrap().name == name).unwrap_or_else(|| panic!("no child {name}"))
}

#[test]
fn ctrl_alt_k_makes_a_component_and_wraps_shapes() {
    let mut s = Sim::with(Options { select: Some("Hero".into()), ..Default::default() });
    let hero = s.by_name("Hero");
    s.mods = ctrl_alt();
    s.key(Key::K);
    s.mods = Modifiers::NONE;
    let comp = s.app().selection[0];
    assert_ne!(comp, hero);
    assert!(matches!(s.app().doc.get(comp).unwrap().kind, NodeKind::Component(_)));
    assert_eq!(s.app().doc.get(hero).unwrap().parent, Some(comp));
    s.cmd_key(Key::Z);
    assert!(s.app().doc.get(comp).is_none());
    assert_eq!(s.app().doc.get(hero).unwrap().parent, Some(s.by_name("Welcome")));
}

#[test]
fn ctrl_alt_k_converts_a_frame_in_place() {
    let mut s = Sim::with(Options { select: Some("Card".into()), ..Default::default() });
    let card = s.by_name("Card");
    s.mods = ctrl_alt();
    s.key(Key::K);
    s.mods = Modifiers::NONE;
    assert!(matches!(s.app().doc.get(card).unwrap().kind, NodeKind::Component(_)));
    assert_eq!(s.app().selection, vec![card]);
}

#[test]
fn ctrl_alt_b_detaches_an_instance() {
    let mut s = Sim::with(Options { select: Some("Get started".into()), ..Default::default() });
    let inst = s.by_name("Get started");
    assert!(matches!(s.app().doc.get(inst).unwrap().kind, NodeKind::Instance { .. }));
    s.mods = ctrl_alt();
    s.key(Key::B);
    s.mods = Modifiers::NONE;
    let n = s.app().doc.get(inst).unwrap();
    assert!(matches!(n.kind, NodeKind::Frame(_)));
    assert!(n.component.is_empty());
    s.cmd_key(Key::Z);
    assert!(matches!(s.app().doc.get(inst).unwrap().kind, NodeKind::Instance { .. }));
}

#[test]
fn editing_the_main_component_updates_instances_in_one_undo_step() {
    let mut s = Sim::new();
    let main = s.by_name("Primary button");
    let inst = s.by_name("Learn more");
    let main_bg = child_of(&s.app().doc, main, "Bg");
    let inst_bg = child_of(&s.app().doc, inst, "Bg");
    let main_label = child_of(&s.app().doc, main, "Label");
    let inst_label = child_of(&s.app().doc, inst, "Label");

    // The second button overrides its Bg fill, so only the label opacity follows.
    let red = vec![desigma_doc::Paint::solid(Color::rgb(255, 0, 0))];
    let inst_fill = s.app().doc.get(inst_bg).unwrap().fills.clone();
    s.shell.app.edit_nodes(&[main_bg, main_label], |n| {
        if n.name == "Bg" {
            n.fills = red.clone();
        } else {
            n.opacity = 0.5;
        }
    });
    assert_eq!(s.app().doc.get(inst_label).unwrap().opacity, 0.5);
    assert_eq!(s.app().doc.get(inst_bg).unwrap().fills, inst_fill, "overridden fill is kept");
    let first = s.by_name("Get started");
    assert_eq!(s.app().doc.get(child_of(&s.app().doc, first, "Bg")).unwrap().fills, red, "plain instance follows");
    s.cmd_key(Key::Z);
    assert_eq!(s.app().doc.get(inst_label).unwrap().opacity, 1.0);
    assert_ne!(s.app().doc.get(child_of(&s.app().doc, first, "Bg")).unwrap().fills, red);
    assert!(s.app().doc.get(main_label).unwrap().opacity == 1.0);
}

#[test]
fn instances_refuse_style_edits_and_keep_the_source_design() {
    let mut s = Sim::new();
    let inst = s.by_name("Get started");
    let bg = child_of(&s.app().doc, inst, "Bg");
    let before = s.app().doc.get(bg).unwrap().clone();
    s.shell.app.edit_nodes(&[bg], |n| {
        n.opacity = 0.4;
        n.fills = vec![desigma_doc::Paint::solid(Color::rgb(255, 0, 0))];
    });
    let n = s.app().doc.get(bg).unwrap();
    assert_eq!((n.opacity, &n.fills), (before.opacity, &before.fills));
    assert!(n.component.overrides.is_empty());
    assert_eq!(toast(&s), Some(crate::ops::PROPERTY_LOCKED));
    // The instance itself: no fill or radius change either, but it can move and resize.
    s.shell.app.toast = None;
    let fills = s.app().doc.get(inst).unwrap().fills.clone();
    s.shell.app.edit_nodes(&[inst], |n| n.fills = vec![desigma_doc::Paint::solid(Color::rgb(0, 0, 255))]);
    assert_eq!(s.app().doc.get(inst).unwrap().fills, fills);
    s.shell.app.toast = None;
    s.shell.app.edit_nodes(&[inst], |n| n.transform.tx += 10.0);
    assert!(s.app().toast.is_none());
    assert!(!s.app().doc.get(inst).unwrap().component.overrides.contains(&OverrideField::Transform));
    // Source edits still reach the instance.
    let main = s.by_name("Primary button");
    let main_bg = child_of(&s.app().doc, main, "Bg");
    s.shell.app.edit_nodes(&[main_bg], |n| n.opacity = 0.9);
    assert_eq!(s.app().doc.get(bg).unwrap().opacity, 0.9);
}

#[test]
fn instance_text_content_stays_editable() {
    let mut s = Sim::new();
    let inst = s.by_name("Get started");
    let label = child_of(&s.app().doc, inst, "Label");
    s.shell.app.edit_nodes(&[label], |n| {
        if let NodeKind::Text(t) = &mut n.kind {
            t.content = "Continue".into();
        }
    });
    let n = s.app().doc.get(label).unwrap();
    assert!(matches!(&n.kind, NodeKind::Text(t) if t.content == "Continue"));
    assert!(n.component.overrides.contains(&OverrideField::Characters));
    assert!(s.app().toast.is_none());
}

#[test]
fn layers_cannot_be_added_or_reordered_inside_an_instance() {
    let mut s = Sim::new();
    let inst = s.by_name("Get started");
    let bg = child_of(&s.app().doc, inst, "Bg");
    let kids = s.app().doc.get(inst).unwrap().children.clone();
    let n0 = s.count();
    // Duplicating an inner layer would insert into the instance: refused as a whole.
    s.shell.app.selection = vec![bg];
    s.shell.app.duplicate_selection();
    assert_eq!(s.count(), n0);
    assert_eq!(s.app().doc.get(inst).unwrap().children, kids);
    assert_eq!(toast(&s), Some(crate::ops::INNER_LAYER_LOCKED));
}

/// Adds a frame "Slot" holding a rectangle "Default" to the "Primary button" main component,
/// marks it as a slot from the context-menu action, and returns (instance, slot copy).
fn button_with_slot(s: &mut Sim) -> (NodeId, NodeId) {
    let main = s.by_name("Primary button");
    {
        let d = &mut s.shell.app.doc;
        let id = d.alloc_id();
        let mut fr = desigma_doc::Node::frame(id, desigma_doc::Rect::new(0.0, 0.0, 40.0, 20.0));
        fr.name = "Slot".into();
        let slot = d.insert(main, fr).unwrap();
        let id = d.alloc_id();
        let mut r = desigma_doc::Node::rectangle(id, desigma_doc::Rect::new(0.0, 0.0, 8.0, 8.0));
        r.name = "Default".into();
        d.insert(slot, r).unwrap();
    }
    let c = desigma_doc::sync_instances(&mut s.shell.app.doc, main);
    c.apply(&mut s.shell.app.doc).unwrap();
    let slot = child_of(&s.app().doc, main, "Slot");
    s.shell.app.selection = vec![slot];
    assert_eq!(crate::panels::context::is_disabled(s.app(), "Convert to slot"), Some(false));
    s.shell.app.toggle_slot();
    assert!(s.app().doc.get(slot).unwrap().component.slot);
    let inst = s.by_name("Get started");
    let copy = child_of(&s.app().doc, inst, "Slot");
    assert!(s.app().doc.get(copy).unwrap().component.slot);
    (inst, copy)
}

#[test]
fn slot_content_is_free_in_an_instance() {
    let mut s = Sim::new();
    let (_inst, copy) = button_with_slot(&mut s);
    assert_eq!(toast(&s), Some("Converted to slot"));
    // Slot conversion opens settings. Delete must not reach the canvas until dismissed.
    assert!(s.app().ui.comp_dialog.is_some());
    s.shell.app.selection = vec![child_of(&s.app().doc, copy, "Default")];
    s.key(Key::Delete);
    assert_eq!(s.app().doc.get(copy).unwrap().children.len(), 1);
    s.shell.app.ui.comp_dialog = None;
    s.frame(vec![]);
    s.shell.app.toast = None;
    let default = child_of(&s.app().doc, copy, "Default");
    // Restyle, duplicate and delete slot content: all allowed, no toast.
    s.shell.app.edit_nodes(&[default], |n| n.opacity = 0.3);
    assert_eq!(s.app().doc.get(default).unwrap().opacity, 0.3);
    s.shell.app.selection = vec![default];
    s.shell.app.duplicate_selection();
    assert_eq!(s.app().doc.get(copy).unwrap().children.len(), 2);
    assert!(s.app().doc.get(copy).unwrap().component.overrides.contains(&OverrideField::SlotContent));
    s.shell.app.selection = vec![default];
    assert_eq!(crate::panels::context::is_disabled(s.app(), "Delete"), Some(false));
    s.key(Key::Delete);
    assert!(s.app().doc.get(default).is_none());
    assert_eq!(s.app().doc.get(copy).unwrap().children.len(), 1);
    assert_eq!(toast(&s), None);
    // A source edit does not bring the deleted default back.
    let main = s.by_name("Primary button");
    let main_bg = child_of(&s.app().doc, main, "Bg");
    s.shell.app.edit_nodes(&[main_bg], |n| n.opacity = 0.8);
    assert_eq!(s.app().doc.get(copy).unwrap().children.len(), 1);
    // The slot frame itself stays protected.
    s.shell.app.selection = vec![copy];
    assert_eq!(crate::panels::context::is_disabled(s.app(), "Delete"), Some(true));
}

fn toast(s: &Sim) -> Option<&str> {
    s.app().toast.as_ref().map(|t| t.text.as_str())
}

#[test]
fn layers_inside_an_instance_are_neither_deleted_nor_hidden() {
    let mut s = Sim::new();
    let inst = s.by_name("Get started");
    let bg = child_of(&s.app().doc, inst, "Bg");
    s.shell.app.selection = vec![bg];
    let n0 = s.count();
    s.key(Key::Delete);
    assert_eq!(s.count(), n0);
    let n = s.app().doc.get(bg).unwrap();
    assert!(n.visible);
    assert!(!n.component.overrides.contains(&OverrideField::Visible));
    assert_eq!(toast(&s), Some(crate::ops::INNER_LAYER_LOCKED));

    // The layers-panel eye and Show / Hide are refused the same way.
    s.shell.app.toast = None;
    s.shell.app.toggle_visible(bg);
    assert!(s.app().doc.get(bg).unwrap().visible);
    assert_eq!(toast(&s), Some(crate::ops::INNER_LAYER_LOCKED));
}

#[test]
fn deleting_an_instance_with_an_inner_layer_selected_removes_only_the_instance() {
    let mut s = Sim::new();
    let inst = s.by_name("Get started");
    let other = s.by_name("Learn more");
    let bg = child_of(&s.app().doc, other, "Bg");
    s.shell.app.selection = vec![inst, bg];
    s.key(Key::Delete);
    assert!(s.app().doc.get(inst).is_none());
    assert!(s.app().doc.get(bg).unwrap().visible);
}

#[test]
fn a_main_component_in_use_cannot_be_deleted() {
    let mut s = Sim::new();
    let main = s.by_name("Primary button");
    assert!(!desigma_doc::instances_of(&s.app().doc, main).is_empty());
    s.shell.app.selection = vec![main];
    let n0 = s.count();
    s.key(Key::Delete);
    assert_eq!(s.count(), n0);
    assert!(s.app().doc.get(main).is_some());
    assert_eq!(toast(&s), Some(crate::ops::MAIN_IN_USE));
    assert!(s.app().toast.as_ref().unwrap().error);
}

#[test]
fn delete_is_disabled_in_the_context_menu_for_protected_selections() {
    let mut s = Sim::new();
    let main = s.by_name("Primary button");
    let inst = s.by_name("Get started");
    let bg = child_of(&s.app().doc, inst, "Bg");
    let disabled = |s: &Sim| crate::panels::context::is_disabled(s.app(), "Delete");
    s.shell.app.selection = vec![bg];
    assert_eq!(disabled(&s), Some(true));
    s.shell.app.selection = vec![main];
    assert_eq!(disabled(&s), Some(true));
    // A whole instance can still be deleted.
    s.shell.app.selection = vec![inst];
    assert_eq!(disabled(&s), Some(false));
}

/// Turns "Primary button" and a fresh copy of it into a component set; returns (set, used variant).
fn button_set(s: &mut Sim) -> (NodeId, NodeId) {
    let main = s.by_name("Primary button");
    s.shell.app.selection = vec![main];
    s.shell.app.duplicate_selection();
    let copy = s.shell.app.selection[0];
    s.shell.app.selection = vec![main, copy];
    s.shell.app.combine_selection_as_variants();
    (s.app().selection[0], main)
}

#[test]
fn a_used_variant_and_its_set_cannot_be_deleted() {
    let mut s = Sim::new();
    let (set, variant) = button_set(&mut s);
    let n0 = s.count();
    s.shell.app.selection = vec![variant];
    s.key(Key::Delete);
    assert_eq!(s.count(), n0);
    assert_eq!(toast(&s), Some(crate::ops::VARIANT_IN_USE));
    s.shell.app.selection = vec![set];
    s.key(Key::Delete);
    assert_eq!(s.count(), n0);
    assert!(s.app().doc.get(set).is_some());
    assert_eq!(toast(&s), Some(crate::ops::SET_IN_USE));
}

#[test]
fn an_unused_variant_can_be_deleted() {
    let mut s = Sim::new();
    let (set, variant) = button_set(&mut s);
    let unused = *s.app().doc.get(set).unwrap().children.iter().find(|c| **c != variant).unwrap();
    assert!(desigma_doc::instances_of(&s.app().doc, unused).is_empty());
    s.shell.app.selection = vec![unused];
    s.key(Key::Delete);
    assert!(s.app().doc.get(unused).is_none());
}

#[test]
fn an_icon_used_only_inside_other_components_names_itself() {
    let mut s = Sim::new();
    let main = s.by_name("Primary button");
    let page = s.app().page;
    // A small icon component, placed only inside the button's main component.
    let icon = {
        let d = &mut s.shell.app.doc;
        let id = d.alloc_id();
        let mut n = desigma_doc::Node::frame(id, desigma_doc::Rect::new(0.0, 0.0, 16.0, 16.0));
        n.name = "Icon / Star".into();
        d.insert(page, n).unwrap()
    };
    let c = desigma_doc::create_component(&mut s.shell.app.doc, icon);
    c.apply(&mut s.shell.app.doc).unwrap();
    let c = desigma_doc::create_instance(&mut s.shell.app.doc, icon, main, desigma_doc::Vec2::new(0.0, 0.0));
    c.apply(&mut s.shell.app.doc).unwrap();
    let c = desigma_doc::sync_instances(&mut s.shell.app.doc, main);
    c.apply(&mut s.shell.app.doc).unwrap();
    s.shell.app.selection = vec![icon];
    s.key(Key::Delete);
    assert!(s.app().doc.get(icon).is_some());
    assert_eq!(toast(&s), Some(crate::ops::ICON_IN_USE));
}

#[test]
fn a_main_component_deleted_with_all_its_instances_goes() {
    let mut s = Sim::new();
    let main = s.by_name("Primary button");
    let mut sel = vec![main];
    sel.extend(desigma_doc::instances_of(&s.app().doc, main).into_iter().filter(|i| desigma_doc::instance_root_of(&s.app().doc, *i) == Some(*i)));
    assert!(desigma_doc::components_in_use(&s.app().doc, &sel).is_empty());
    s.shell.app.selection = sel;
    s.key(Key::Delete);
    assert!(s.app().doc.get(main).is_none());
    s.cmd_key(Key::Z);
    assert!(s.app().doc.get(main).is_some());
}

#[test]
fn inspector_toggle_changes_the_boolean_property() {
    let mut s = Sim::with(Options { select: Some("Learn more".into()), ..Default::default() });
    let inst = s.by_name("Learn more");
    let icon = child_of(&s.app().doc, inst, "Icon");
    assert!(!s.app().doc.get(icon).unwrap().visible);
    let r = s.rect_of("toggle:prop:Show icon");
    s.click(r.left_center() + Vec2::new(10.0, 0.0));
    assert!(s.app().doc.get(icon).unwrap().visible, "toggle turns the icon on");
    assert_eq!(s.app().doc.get(inst).unwrap().component.values["Show icon"], PropValue::Bool(true));
    s.cmd_key(Key::Z);
    assert!(!s.app().doc.get(icon).unwrap().visible);
}

#[test]
fn inspector_text_property_relabels_the_instance() {
    let mut s = Sim::with(Options { select: Some("Get started".into()), ..Default::default() });
    let inst = s.by_name("Get started");
    let label = child_of(&s.app().doc, inst, "Label");
    let r = s.rect_of("prop:Label");
    s.click(r.center());
    s.frame(vec![Event::Key { key: Key::A, physical_key: Some(Key::A), pressed: true, repeat: false, modifiers: Modifiers::COMMAND }]);
    s.type_text("Go");
    s.key(Key::Enter);
    s.frame(vec![]);
    match &s.app().doc.get(label).unwrap().kind {
        NodeKind::Text(t) => assert_eq!(t.content, "Go"),
        k => panic!("{k:?}"),
    }
}

#[test]
fn instance_header_swaps_and_goes_to_main() {
    let mut s = Sim::with(Options { select: Some("Get started".into()), ..Default::default() });
    let inst = s.by_name("Get started");
    let main = s.by_name("Primary button");
    let go = s.rect_of("hdr:Go to main component");
    s.click(go.center());
    assert_eq!(s.app().selection, vec![main]);
    assert_eq!(s.app().doc.page_of(main), Some(s.app().page));
    assert_eq!(s.app().doc.get(s.app().page).unwrap().name, "Components");
    let _ = inst;
}

#[test]
fn component_selected_shows_property_definitions_and_adds_one() {
    let mut s = Sim::with(Options { select: Some("Primary button".into()), ..Default::default() });
    let main = s.by_name("Primary button");
    assert_eq!(s.app().doc.get(main).unwrap().component.props.len(), 2);
    let plus = s.rect_of("prop-add");
    s.click(plus.center());
    assert!(s.app().ui.prop_menu.is_some());
    // Figma's menu: "Create new property" (header), Variant, Boolean, ...
    let at = plus.left_bottom() + Vec2::new(-180.0, 2.0);
    s.click(at + Vec2::new(40.0, theme::MENU_PADDING + theme::MENU_ITEM_HEIGHT * 2.5));
    // "Create component property" dialog: name it, then Create property.
    assert!(s.app().ui.comp_dialog.is_some(), "the create dialog opens");
    s.frame(vec![]);
    s.click(s.rect_of("prop-form-create").center());
    let props = &s.app().doc.get(main).unwrap().component.props;
    assert_eq!(props.len(), 3);
    assert_eq!(props[2].kind, desigma_doc::PropKind::Boolean);
    // Delete it again through its minus button.
    let name = props[2].name.clone();
    s.mv(s.rect_of(&format!("propdef:{name}")).center());
    s.frame(vec![]);
    let del = s.rect_of(&format!("propdel:{name}"));
    s.click(del.center());
    assert_eq!(s.app().doc.get(main).unwrap().component.props.len(), 2);
}

#[test]
fn binding_a_layer_to_a_property_from_its_inspector() {
    let mut s = Sim::new();
    let main = s.by_name("Primary button");
    let bg = child_of(&s.app().doc, main, "Bg");
    s.shell.app.selection = vec![bg];
    s.frame(vec![]);
    s.frame(vec![]);
    // Appearance's "Apply variable/property" control: Component properties (header), Show icon.
    let dd = s.rect_of("apply-prop:visibility");
    s.click(dd.center());
    let at = dd.left_bottom() + Vec2::new(-180.0, 2.0);
    s.click(at + Vec2::new(40.0, theme::MENU_PADDING + theme::MENU_ITEM_HEIGHT * 1.5));
    assert_eq!(s.app().doc.get(bg).unwrap().component.bindings.get(&OverrideField::Visible).map(String::as_str), Some("Show icon"));
}

#[test]
fn assets_panel_lists_components_and_drag_places_an_instance() {
    let mut s = Sim::new();
    s.shell.app.ui.rail = Some(RailItem::Assets);
    s.frame(vec![]);
    s.frame(vec![]);
    let row = s.rect_of("asset:Primary button");
    let main = s.by_name("Primary button");
    let before = desigma_doc::instances_of(&s.app().doc, main).len();
    let target = s.screen(300.0, 820.0);
    s.drag(row.center(), target);
    let insts = desigma_doc::instances_of(&s.app().doc, main);
    assert_eq!(insts.len(), before + 1);
    let new = *insts.iter().find(|i| s.app().selection == vec![**i]).expect("new instance selected");
    let n = s.app().doc.get(new).unwrap();
    assert_eq!(n.parent, Some(s.app().page));
    let c = center(s.app(), new);
    assert!((c.x - 300.0).abs() < 6.0 && (c.y - 820.0).abs() < 6.0, "centred on the drop point: {c:?}");
    assert_eq!(n.children.len(), 3);
    s.cmd_key(Key::Z);
    assert_eq!(desigma_doc::instances_of(&s.app().doc, main).len(), before);
}

#[test]
fn assets_search_filters_rows() {
    let mut s = Sim::new();
    s.shell.app.ui.rail = Some(RailItem::Assets);
    s.shell.app.assets.query = "zzz".into();
    s.frame(vec![]);
    s.frame(vec![]);
    let entries = s.shell.app.local_components();
    assert!(!entries.is_empty());
    assert!(crate::panels::assets::filtered(&entries, "zzz").is_empty());
    assert_eq!(crate::panels::assets::filtered(&entries, "PRIMARY").len(), 1);
    assert_eq!(crate::panels::assets::filtered(&entries, "components").len(), 1, "matches the page name");
}

#[test]
fn alt_drag_duplicate_of_an_instance_stays_an_instance() {
    let mut s = Sim::with(Options { select: Some("Get started".into()), ..Default::default() });
    let inst = s.by_name("Get started");
    let main = s.by_name("Primary button");
    let c = center(s.app(), inst);
    s.mods = Modifiers::ALT;
    let a = s.screen(c.x, c.y);
    s.drag(a, a + Vec2::new(0.0, 90.0));
    s.mods = Modifiers::NONE;
    let insts = desigma_doc::instances_of(&s.app().doc, main);
    assert_eq!(insts.len(), 3, "the copy is a third instance");
    let copy = *insts.iter().find(|i| **i != inst && s.app().selection == vec![**i]).expect("copy selected");
    let n = s.app().doc.get(copy).unwrap();
    assert_eq!(n.component.source, Some(main));
    assert!(n.children.iter().all(|k| s.app().doc.get(*k).unwrap().component.source.is_some()));
    // The copy keeps following the main component.
    let main_bg = child_of(&s.app().doc, main, "Bg");
    s.shell.app.edit_nodes(&[main_bg], |n| n.opacity = 0.3);
    assert_eq!(s.app().doc.get(child_of(&s.app().doc, copy, "Bg")).unwrap().opacity, 0.3);
}

#[test]
fn context_menu_detaches_and_combines() {
    let mut s = Sim::new();
    let inst = s.by_name("Get started");
    let c = center(s.app(), inst);
    let p = s.screen(c.x, c.y - 10.0);
    s.right_click(p);
    assert_eq!(s.app().selection, vec![inst]);
    let at = s.app().ui.ctx_menu.expect("menu opens at the pointer");
    let labels = crate::panels::context::labels(s.app());
    let idx = labels.iter().position(|l| l == "Detach instance").unwrap();
    assert!(labels.contains(&"Combine as variants".to_string()) && labels.contains(&"Create component".to_string()));
    // Items are 24px tall with a 17px separator block after "Add auto layout" (index 4).
    let sep = if idx > 4 { crate::widgets::menu::SEP_H } else { 0.0 };
    let y = at.y + theme::MENU_PADDING + idx as f32 * theme::MENU_ITEM_HEIGHT + sep + theme::MENU_ITEM_HEIGHT / 2.0;
    s.click(Pos2::new(at.x + 60.0, y));
    assert!(s.app().ui.ctx_menu.is_none());
    assert!(matches!(s.app().doc.get(inst).unwrap().kind, NodeKind::Frame(_)));
}

#[test]
fn combine_selection_builds_a_component_set() {
    let mut s = Sim::new();
    let main = s.by_name("Primary button");
    let first = s.app().doc.get(main).unwrap().clone();
    s.shell.app.selection = vec![main];
    s.shell.app.duplicate_selection();
    let copy = s.shell.app.selection[0];
    assert_ne!(copy, main);
    s.shell.app.selection = vec![main, copy];
    s.shell.app.combine_selection_as_variants();
    let set = s.app().selection[0];
    let n = s.app().doc.get(set).unwrap();
    assert!(matches!(n.kind, NodeKind::ComponentSet(_)));
    assert_eq!(n.children.len(), 2);
    assert_eq!(s.app().doc.get(main).unwrap().parent, Some(set));
    assert!(s.app().doc.get(main).unwrap().name.contains('='));
    let _ = first;
    s.cmd_key(Key::Z);
    assert!(s.app().doc.get(set).is_none());
}

/// Adds a frame "Inner" (with a rectangle "Dot") inside the top-level "Welcome" frame.
fn nested_card(s: &mut Sim) -> (NodeId, NodeId) {
    let welcome = s.by_name("Welcome");
    let d = &mut s.shell.app.doc;
    let id = d.alloc_id();
    let mut f = desigma_doc::Node::frame(id, desigma_doc::Rect::new(24.0, 420.0, 200.0, 100.0));
    f.name = "Inner".into();
    let inner = d.insert(welcome, f).unwrap();
    let id = d.alloc_id();
    let mut r = desigma_doc::Node::rectangle(id, desigma_doc::Rect::new(10.0, 10.0, 40.0, 40.0));
    r.name = "Dot".into();
    let dot = d.insert(inner, r).unwrap();
    (inner, dot)
}

#[test]
fn clicks_select_layer_by_layer_like_figma() {
    let mut s = Sim::new();
    let (inner, dot) = nested_card(&mut s);
    // Welcome is at (120, 120): Dot covers (154, 550) to (194, 590) on the page.
    let on_dot = s.screen(170.0, 570.0);
    s.click(on_dot);
    assert_eq!(s.app().selection, vec![inner], "a click inside a nested frame selects the frame");
    s.shell.app.selection = vec![inner];
    s.click(on_dot);
    s.click(on_dot);
    assert_eq!(s.app().selection, vec![dot], "a double-click goes one level in");
    // Direct children of a top-level frame stay one click away.
    s.shell.app.selection.clear();
    let hero = s.by_name("Hero");
    let on_hero = s.screen(300.0, 180.0);
    s.click(on_hero);
    assert_eq!(s.app().selection, vec![hero]);
}

#[test]
fn variants_are_added_from_the_canvas_plus_and_edited_as_current_variant() {
    let mut s = Sim::new();
    let (set, variant) = button_set(&mut s);
    s.shell.app.selection = vec![variant];
    assert_eq!(crate::panels::context::is_disabled(s.app(), "Add variant"), Some(false));
    let before = s.app().doc.get(set).unwrap().children.len();
    let (r, from) = crate::canvas::draw::add_variant_button(s.app(), s.app().canvas_rect).expect("+ under the set");
    assert_eq!(from, variant);
    s.click(r.center());
    let kids = s.app().doc.get(set).unwrap().children.clone();
    assert_eq!(kids.len(), before + 1);
    let new = *kids.last().unwrap();
    assert_eq!(s.app().selection, vec![new], "the new variant is selected");
    assert!(desigma_doc::variant_conflicts(&s.app().doc, new).is_empty());
    // Current variant: give the new variant the original's values and the conflict is flagged.
    let theirs = desigma_doc::parse_variant_name(&s.app().doc.get(variant).unwrap().name);
    for (k, v) in &theirs {
        s.shell.app.set_variant_value_of(new, k, v);
    }
    assert!(desigma_doc::variant_conflicts(&s.app().doc, new).contains(&variant));
    s.cmd_key(Key::Z);
    assert!(desigma_doc::variant_conflicts(&s.app().doc, new).is_empty(), "renaming is one undo step per edit");
}

#[test]
fn header_create_component_split_button_works_for_several_frames() {
    let mut s = Sim::with(Options { select: Some("Hero".into()), ..Default::default() });
    let hero = s.by_name("Hero");
    let parent = s.app().doc.get(hero).unwrap().parent.unwrap();
    let sibling = *s.app().doc.get(parent).unwrap().children.iter().find(|c| **c != hero).expect("a sibling");
    s.shell.app.selection = vec![hero, sibling];
    s.frame(vec![]);
    // The main half creates one component around both layers, in one undo step.
    s.click(s.rect_of("hdr:Create component").center());
    let comp = s.app().selection[0];
    assert!(matches!(s.app().doc.get(comp).unwrap().kind, NodeKind::Component(_)));
    assert_eq!(s.app().doc.get(hero).unwrap().parent, Some(comp));
    assert_eq!(s.app().doc.get(sibling).unwrap().parent, Some(comp));
    s.cmd_key(Key::Z);
    assert_eq!(s.app().doc.get(hero).unwrap().parent, Some(parent));
    assert!(s.app().doc.get(comp).is_none());
    // The chevron opens the three options; "Create multiple components" makes one each.
    s.shell.app.selection = vec![hero, sibling];
    s.frame(vec![]);
    s.click(s.rect_of("hdr:Create component menu").center());
    s.frame(vec![]);
    assert!(s.ctx.data(|d| d.get_temp::<bool>(egui::Id::new("hdr-create-component-menu"))).unwrap_or(false), "menu opens");
    s.shell.app.create_component();
    for id in [hero, sibling] {
        let c = s.app().doc.get(id).unwrap();
        let own = matches!(c.kind, NodeKind::Component(_)) || c.parent.is_some_and(|p| p != parent);
        assert!(own, "each layer becomes its own component");
    }
}

#[test]
fn component_configuration_saves_description_and_link_on_close() {
    let mut s = Sim::with(Options { select: Some("Primary button".into()), ..Default::default() });
    let main = s.by_name("Primary button");
    s.click(s.rect_of("hdr:Component configuration").center());
    assert!(s.app().ui.comp_dialog.is_some());
    s.frame(vec![]);
    s.click(s.rect_of("config-description").center());
    s.type_text("Use for the main action");
    s.click(s.rect_of("config-link").center());
    s.type_text("https://example.com/button");
    s.key(Key::Escape);
    s.frame(vec![]);
    assert!(s.app().ui.comp_dialog.is_none());
    let c = &s.app().doc.get(main).unwrap().component;
    assert_eq!(c.description, "Use for the main action");
    assert_eq!(c.doc_link, "https://example.com/button");
    // Instances show it under their header.
    let inst = s.by_name("Get started");
    assert_eq!(desigma_doc::component_description(&s.app().doc, inst).as_deref(), Some("Use for the main action"));
}

#[test]
fn multi_edit_variants_toggles_with_q_and_repeats_edits() {
    let mut s = Sim::new();
    let (set, variant) = button_set(&mut s);
    let other = *s.app().doc.get(set).unwrap().children.iter().find(|c| **c != variant).unwrap();
    let bg = child_of(&s.app().doc, variant, "Bg");
    let other_bg = child_of(&s.app().doc, other, "Bg");
    let page = s.app().doc.page_of(set).unwrap();
    s.shell.app.switch_page(page);
    s.shell.app.selection = vec![bg];
    s.frame(vec![]);
    // Off by default: only this variant changes.
    s.shell.app.edit_nodes(&[bg], |n| n.opacity = 0.4);
    assert_eq!(s.app().doc.get(other_bg).unwrap().opacity, 1.0);
    s.key(Key::Q);
    assert!(s.app().ui.multi_edit);
    s.frame(vec![]);
    assert!(s.rect_of("pill:multi").width() > 0.0, "the Multi-editing pill shows");
    s.shell.app.edit_nodes(&[bg], |n| n.opacity = 0.7);
    assert_eq!(s.app().doc.get(other_bg).unwrap().opacity, 0.7);
    s.key(Key::Q);
    assert!(!s.app().ui.multi_edit);
    // Q does nothing outside a component set.
    s.shell.app.selection.clear();
    s.key(Key::Q);
    assert!(!s.app().ui.multi_edit);
}

#[test]
fn go_to_main_shortcut_and_return_to_instance() {
    let mut s = Sim::with(Options { select: Some("Get started".into()), ..Default::default() });
    let inst = s.by_name("Get started");
    let main = s.by_name("Primary button");
    let page = s.app().page;
    s.mods = Modifiers { alt: true, ctrl: true, command: true, shift: true, ..Default::default() };
    s.key(Key::K);
    s.mods = Modifiers::NONE;
    assert_eq!(s.app().selection, vec![main]);
    s.frame(vec![]);
    s.click(s.rect_of("pill:return").center());
    assert_eq!(s.app().selection, vec![inst]);
    assert_eq!(s.app().page, page);
    assert!(s.app().ui.return_to.is_none());
}

#[test]
fn quick_insert_finds_and_inserts_a_component() {
    let mut s = Sim::new();
    let main = s.by_name("Primary button");
    let before = desigma_doc::instances_of(&s.app().doc, main).len();
    s.mods = Modifiers { shift: true, ..Default::default() };
    s.key(Key::I);
    s.mods = Modifiers::NONE;
    assert!(s.app().ui.quick_insert.is_some());
    s.frame(vec![]);
    s.type_text("primary");
    s.frame(vec![]);
    s.click(s.rect_of("quick-insert-insert").center());
    assert!(s.app().ui.quick_insert.is_none());
    let insts = desigma_doc::instances_of(&s.app().doc, main);
    assert_eq!(insts.len(), before + 1);
    assert!(insts.contains(&s.app().selection[0]));
}

#[test]
fn wrap_in_new_slot_then_clear_and_reset_in_an_instance() {
    let mut s = Sim::new();
    let main = s.by_name("Primary button");
    let bg = child_of(&s.app().doc, main, "Bg");
    s.shell.app.selection = vec![bg];
    assert!(s.app().can_wrap_in_slot());
    s.shell.app.wrap_in_new_slot();
    let slot = s.app().doc.get(bg).unwrap().parent.unwrap();
    assert!(s.app().doc.get(slot).unwrap().component.slot);
    assert!(s.app().doc.get(main).unwrap().component.props.iter().any(|p| matches!(p.kind, desigma_doc::PropKind::Slot(_))));
    assert!(s.app().ui.comp_dialog.is_some(), "the slot settings open");
    s.shell.app.ui.comp_dialog = None;
    let inst = s.by_name("Get started");
    let copy = *s.app().doc.get(inst).unwrap().children.iter().find(|c| s.app().doc.get(**c).unwrap().component.slot).expect("slot copy");
    s.shell.app.selection = vec![copy];
    s.shell.app.clear_slot(copy);
    assert!(s.app().doc.get(copy).unwrap().children.is_empty());
    assert!(s.app().doc.get(copy).unwrap().component.overrides.contains(&OverrideField::SlotContent));
    s.shell.app.reset_slot(copy);
    assert_eq!(s.app().doc.get(copy).unwrap().children.len(), 1);
}

#[test]
fn text_property_is_created_from_the_text_layer_control() {
    let mut s = Sim::new();
    let main = s.by_name("Primary button");
    let label = child_of(&s.app().doc, main, "Label");
    s.shell.app.bind_prop(label, OverrideField::Characters, None);
    s.shell.app.selection = vec![label];
    s.frame(vec![]);
    s.frame(vec![]);
    let dd = s.rect_of("apply-prop:text");
    s.click(dd.center());
    // Component properties (header), Label, then Create property… after the separator.
    let at = dd.left_bottom() + Vec2::new(-180.0, 2.0);
    s.click(at + Vec2::new(40.0, theme::MENU_PADDING + theme::MENU_ITEM_HEIGHT * 2.5 + crate::widgets::menu::SEP_H));
    assert!(s.app().ui.comp_dialog.is_some());
    s.frame(vec![]);
    s.click(s.rect_of("prop-form-create").center());
    let bound = s.app().doc.get(label).unwrap().component.bindings.get(&OverrideField::Characters).cloned().expect("bound");
    assert!(s.app().doc.get(main).unwrap().component.props.iter().any(|p| p.name == bound && p.kind == desigma_doc::PropKind::Text));
}

#[test]
fn several_main_components_offer_combine_as_variants() {
    let mut s = Sim::new();
    let main = s.by_name("Primary button");
    s.shell.app.selection = vec![main];
    s.shell.app.duplicate_selection();
    let copy = s.shell.app.selection[0];
    s.shell.app.selection = vec![main, copy];
    s.frame(vec![]);
    s.click(s.rect_of("combine-as-variants").center());
    assert!(desigma_doc::set_of_variant(&s.app().doc, main).is_some());
}

#[test]
fn one_click_add_variant_on_a_lone_component_makes_the_set_and_a_variant() {
    let mut s = Sim::with(Options { select: Some("Primary button".into()), ..Default::default() });
    let main = s.by_name("Primary button");
    assert!(desigma_doc::set_of_variant(&s.app().doc, main).is_none());
    s.click(s.rect_of("hdr:Add variant").center());
    let set = desigma_doc::set_of_variant(&s.app().doc, main).expect("a set around the component");
    assert_eq!(desigma_doc::components_of(&s.app().doc, set).len(), 2);
    let new = s.app().selection[0];
    assert_ne!(new, main);
    assert_eq!(desigma_doc::set_of_variant(&s.app().doc, new), Some(set));
    // One undo step removes both.
    s.cmd_key(Key::Z);
    assert!(desigma_doc::set_of_variant(&s.app().doc, main).is_none());
}

#[test]
fn instances_can_be_resized_from_the_panel() {
    let mut s = Sim::with(Options { select: Some("Get started".into()), ..Default::default() });
    let inst = s.by_name("Get started");
    let r = s.field_rect("w");
    s.click(r.center());
    s.cmd_key(Key::A);
    s.type_text("240");
    s.key(Key::Enter);
    assert_eq!(s.app().doc.get(inst).unwrap().size.x, 240.0);
}

#[test]
fn push_changes_to_main_and_reset_a_single_property() {
    let mut s = Sim::with(Options { select: Some("Get started".into()), ..Default::default() });
    let inst = s.by_name("Get started");
    let main = s.by_name("Primary button");
    // A property value changed on the instance gets a reset arrow.
    s.shell.app.set_instance_prop(inst, "Show icon", Some(PropValue::Bool(false)));
    s.frame(vec![]);
    s.click(s.rect_of("prop-reset:Show icon").center());
    assert!(!s.app().doc.get(inst).unwrap().component.values.contains_key("Show icon"));
    // Override the instance's background fill, then push it to the main.
    let bg = *s.app().doc.get(inst).unwrap().children.iter().find(|c| s.app().doc.get(**c).unwrap().name == "Bg").unwrap();
    let red = vec![Paint::solid(Color::rgb(255, 0, 0))];
    // (Instances lock styles, so set the override as an older file would carry it.)
    {
        let n = s.shell.app.doc.get_mut(bg).unwrap();
        n.fills = red.clone();
        n.component.overrides.insert(OverrideField::Fills);
    }
    let main_bg = child_of(&s.app().doc, main, "Bg");
    assert_ne!(s.app().doc.get(main_bg).unwrap().fills, red);
    s.shell.app.push_changes_to_main(inst);
    assert_eq!(s.app().doc.get(main_bg).unwrap().fills, red);
    assert!(s.app().doc.get(bg).unwrap().component.overrides.is_empty());
}

#[test]
fn simplify_all_instances_hides_inner_layers() {
    let mut s = Sim::new();
    let main = s.by_name("Primary button");
    let inst = s.by_name("Get started");
    s.shell.app.layers.expanded.insert(inst);
    let page = s.app().doc.page_of(inst).unwrap();
    s.shell.app.switch_page(page);
    let rows = |s: &Sim| {
        crate::panels::layers::flatten(&s.app().doc, s.app().page, &s.app().layers.expanded).iter().any(|r| s.app().doc.get(r.id).unwrap().parent == Some(inst))
    };
    s.shell.app.layers.expanded.insert(inst);
    assert!(rows(&s));
    s.shell.app.set_simplify_instances(main, true);
    assert!(!rows(&s));
}

#[test]
fn asset_details_preview_inserts_linked_instance_and_undoes() {
    let mut s = Sim::new();
    s.shell.app.ui.rail = Some(RailItem::Assets);
    s.frame(vec![]);
    s.frame(vec![]);
    let main = s.by_name("Primary button");
    let count = desigma_doc::instances_of(&s.app().doc, main).len();
    s.click(s.rect_of("asset:Primary button").center());
    s.frame(vec![]);
    s.frame(vec![]);
    assert!(s.rect_of("asset-detail-preview").width() > 200.);
    s.click(s.rect_of("asset-detail-insert").center());
    let after = desigma_doc::instances_of(&s.app().doc, main);
    assert_eq!(after.len(), count + 1);
    assert!(after.contains(&s.app().selection[0]));
    s.cmd_key(Key::Z);
    assert_eq!(desigma_doc::instances_of(&s.app().doc, main).len(), count);
}

#[test]
fn mac_control_option_command_k_navigates_instead_of_creating() {
    let mut s = Sim::with(Options { select: Some("Get started".into()), ..Default::default() });
    let main = s.by_name("Primary button");
    let count = s.app().doc.nodes.len();
    s.mods = Modifiers { mac_cmd: true, command: true, ctrl: true, alt: true, ..Default::default() };
    s.key(Key::K);
    assert_eq!(s.app().selection, vec![main]);
    assert_eq!(s.app().doc.nodes.len(), count);
}

#[test]
fn quick_insert_reaches_beyond_eight_results() {
    let mut s = Sim::new();
    let page = s.app().page;
    for j in 0..14 {
        let d = &mut s.shell.app.doc;
        let id = d.alloc_id();
        let mut node = desigma_doc::Node::frame(id, desigma_doc::Rect::new(0., 0., 36., 36.));
        node.name = format!("Audit {j:02}");
        d.insert(page, node).unwrap();
        let cmd = desigma_doc::create_component(d, id);
        cmd.apply(d).unwrap();
    }
    s.shell.app.ui.quick_insert = Some("Audit".to_owned());
    s.frame(vec![]);
    s.frame(vec![]);
    for _ in 0..12 {
        s.key(Key::ArrowDown);
    }
    let row = s.rect_of("quick-insert:Audit 12");
    assert!(row.bottom() < s.rect_of("quick-insert-insert").top());
    s.key(Key::Enter);
    assert_eq!(desigma_doc::instance_component(s.app().doc.get(s.app().selection[0]).unwrap()), Some(s.by_name("Audit 12")));
}

#[test]
fn swap_keyboard_reaches_hidden_rows_and_undo_restores_source() {
    let mut s = Sim::with(Options { select: Some("Get started".into()), ..Default::default() });
    let inst = s.by_name("Get started");
    let original = s.by_name("Primary button");
    let page = s.app().page;
    for j in 0..14 {
        let d = &mut s.shell.app.doc;
        let id = d.alloc_id();
        let mut node = desigma_doc::Node::frame(id, desigma_doc::Rect::new(0., 0., 36., 36.));
        node.name = format!("Audit {j:02}");
        d.insert(page, node).unwrap();
        desigma_doc::create_component(d, id).apply(d).unwrap();
    }
    let target = s.by_name("Audit 12");
    crate::panels::comp_dialogs::open_swap(&mut s.shell.app, Rect::ZERO, inst, None);
    s.frame(vec![]);
    s.frame(vec![]);
    s.type_text("Aud");
    s.type_text("it");
    for _ in 0..12 {
        s.key(Key::ArrowDown);
    }
    let r = s.rect_of("swap:Audit 12");
    assert!(r.top() > s.rect_of("swap-search").bottom());
    s.key(Key::Enter);
    assert_eq!(s.app().main_of(inst), Some(target));
    s.cmd_key(Key::Z);
    assert_eq!(s.app().main_of(inst), Some(original));
}

#[test]
fn asset_preview_drag_places_one_instance() {
    let mut s = Sim::new();
    s.shell.app.ui.rail = Some(RailItem::Assets);
    s.frame(vec![]);
    s.frame(vec![]);
    let main = s.by_name("Primary button");
    let before = desigma_doc::instances_of(&s.app().doc, main).len();
    s.click(s.rect_of("asset:Primary button").center());
    s.frame(vec![]);
    s.frame(vec![]);
    s.drag(s.rect_of("asset-detail-preview").center(), s.screen(300., 820.));
    assert_eq!(desigma_doc::instances_of(&s.app().doc, main).len(), before + 1);
}

#[test]
fn instance_rename_is_blocked_until_detach() {
    let mut s = Sim::new();
    let inst = s.by_name("Get started");
    let bg = child_of(&s.app().doc, inst, "Bg");
    assert!(s.app().can_rename(s.by_name("Primary button")));
    for id in [inst, bg] {
        let original = s.app().doc.get(id).unwrap().name.clone();
        inspect_layers(&mut s, &[id]);
        assert_eq!(crate::panels::context::is_disabled(s.app(), "Rename"), Some(true));
        let name = s.rect_of(&format!("layer-name-{}", id.0)).center();
        s.click(name);
        s.click(name);
        assert!(s.app().layers.renaming.is_none());
        s.cmd_key(Key::R);
        assert!(s.app().layers.renaming.is_none());
        s.key(Key::F2);
        assert!(s.app().layers.renaming.is_none());
        s.click(s.rect_of("inspector-layer-name").center());
        if id == inst {
            assert!(s.app().ui.comp_dialog.is_some());
            s.key(Key::Escape);
        } else {
            assert!(!s.ctx.egui_wants_keyboard_input());
        }
        s.shell.app.rename(id, "Invalid");
        assert_eq!(s.app().doc.get(id).unwrap().name, original);
    }
    inspect_layers(&mut s, &[inst]);
    s.mods = ctrl_alt();
    s.key(Key::B);
    s.mods = Modifiers::NONE;
    assert!(s.app().can_rename(inst));
    s.shell.app.rename(inst, "Detached");
    assert_eq!(s.app().doc.get(inst).unwrap().name, "Detached");
    s.cmd_key(Key::Z);
    s.cmd_key(Key::Z);
    assert!(!s.app().can_rename(inst));
}
#[test]
fn instance_rename_blocks_slot_frames_and_bulk_edits() {
    let mut s = Sim::new();
    let (inst, slot) = button_with_slot(&mut s);
    s.shell.app.ui.comp_dialog = None;
    let child = child_of(&s.app().doc, slot, "Default");
    for id in [inst, slot, child] {
        assert!(!s.app().can_rename(id));
    }
    let app = &mut s.shell.app;
    app.find.open = true;
    app.find.query = "Get started".into();
    app.find.replacement = "New name".into();
    app.find_replace_all();
    assert_eq!(app.doc.get(inst).unwrap().name, "Get started");
}

#[test]
fn component_frame_rename_syncs_to_instance_and_undo() {
    let mut s = Sim::new();
    let main = s.by_name("Primary button");
    let inst = s.by_name("Get started");
    let d = &mut s.shell.app.doc;
    let frame = d.alloc_id();
    let mut node = desigma_doc::Node::frame(frame, desigma_doc::Rect::new(0., 0., 48., 32.));
    node.name = "Inner frame".into();
    d.insert(main, node).unwrap();
    let cmd = desigma_doc::sync_instances(d, main);
    cmd.apply(d).unwrap();
    let copy = child_of(&s.app().doc, inst, "Inner frame");
    let page = s.app().doc.page_of(main).unwrap();
    s.shell.app.switch_page(page);
    inspect_layers(&mut s, &[frame]);
    s.cmd_key(Key::R);
    s.frame(vec![]);
    s.type_text("Content");
    s.key(Key::Enter);
    for id in [frame, copy] {
        assert_eq!(s.app().doc.get(id).unwrap().name, "Content");
    }
    assert!(!s.app().can_rename(copy));
    s.cmd_key(Key::Z);
    for id in [frame, copy] {
        assert_eq!(s.app().doc.get(id).unwrap().name, "Inner frame");
    }
}
