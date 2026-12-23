//! Component and instance editing glue: override recording, main-component
//! sync at commit time, and the selection commands (create, detach, swap,
//! variants, properties). Pure logic lives in `desigma_doc::components`.

use crate::app::App;
use crate::canvas::create::container_at;
use crate::edit::Tx;
use crate::layout;
use desigma_doc::*;

pub use desigma_engine::components::{record_overrides, with_sync};

fn is_noop(c: &Command) -> bool {
    matches!(c, Command::Batch(v) if v.is_empty())
}

/// One row of the Assets panel.
pub struct AssetEntry {
    pub page: String,
    /// Frame or section the component sits in (empty when directly on the page).
    pub container: String,
    pub name: String,
    pub id: NodeId,
    /// Number of variants when the entry stands for a component set.
    pub variants: usize,
}

impl App {
    fn push_cmd(&mut self, tx: &mut Tx, cmd: Command) -> bool {
        if is_noop(&cmd) {
            return false;
        }
        // Component operations rebuild instance contents themselves: no instance locks.
        tx.trusted = true;
        match tx.cmd(&mut self.doc, cmd) {
            Ok(()) => true,
            Err(e) => {
                self.show_toast(format!("Edit failed: {e}"), true);
                false
            }
        }
    }

    /// Re-fits self-sizing texts below `root` (after a property changed their characters).
    fn refit_texts(&mut self, tx: &mut Tx, root: NodeId) {
        let mut ids = Vec::new();
        self.doc.walk(root, |n, _| {
            if matches!(&n.kind, NodeKind::Text(t) if t.auto_resize != TextAutoResize::None) {
                ids.push(n.id);
            }
        });
        for id in ids {
            let Some(n) = self.doc.get(id) else { continue };
            let NodeKind::Text(t) = &n.kind else { continue };
            let size = layout::fit_text(t, n.size);
            if size != n.size {
                if let Some(n) = tx.ed.node(&mut self.doc, id) {
                    n.size = size;
                }
                layout::relayout_around(&mut self.doc, &mut tx.ed, id);
            }
        }
    }

    /// Selected instance roots (a selected layer inside an instance counts as its instance).
    pub fn selected_instances(&self) -> Vec<NodeId> {
        let mut out = Vec::new();
        for id in self.top_selection() {
            let inst = match self.doc.get(id).map(|n| &n.kind) {
                Some(NodeKind::Instance { .. }) if self.doc.get(id).is_some_and(is_top_instance) => Some(id),
                _ => instance_root_of(&self.doc, id),
            };
            if let Some(i) = inst {
                if !out.contains(&i) {
                    out.push(i);
                }
            }
        }
        out
    }

    /// Component an instance was made from.
    pub fn main_of(&self, instance: NodeId) -> Option<NodeId> {
        self.doc.get(instance).and_then(instance_component).filter(|c| self.doc.get(*c).is_some())
    }

    /// Ctrl+Alt+K: turns the selection into main components.
    pub fn create_component(&mut self) {
        let tops = self.top_selection();
        let mut tx = Tx::new();
        let mut made = Vec::new();
        for id in tops {
            let cmd = create_component(&mut self.doc, id);
            if self.push_cmd(&mut tx, cmd) {
                made.push(id);
            }
        }
        if made.is_empty() {
            return;
        }
        self.run_tx(tx);
        self.selection = made.iter().filter_map(|id| self.component_for(*id)).collect();
        self.show_toast(if made.len() == 1 { "Created component" } else { "Created components" }, false);
    }

    /// Figma's "Create component" (Alt+Ctrl+K): one selected layer becomes a component; several
    /// siblings are wrapped in one new frame that becomes the component, in a single undo step.
    /// Layers under different parents fall back to one component each.
    pub fn create_single_component(&mut self) {
        let tops = self.top_selection();
        let ids = self.same_parent_tops();
        if tops.len() > 1 && ids.len() != tops.len() {
            self.show_toast("Select layers in the same parent, or choose Create multiple components.", true);
            return;
        }
        if tops.len() <= 1 {
            self.create_component();
            return;
        }
        let mut tx = Tx::new();
        let Some(frame) = self.wrap_in_container(&mut tx, &ids, true) else {
            tx.cancel(&mut self.doc);
            return;
        };
        if let Some(n) = tx.ed.node(&mut self.doc, frame) {
            n.name = "Component 1".into();
        }
        let cmd = create_component(&mut self.doc, frame);
        if !self.push_cmd(&mut tx, cmd) {
            tx.cancel(&mut self.doc);
            return;
        }
        self.run_tx(tx);
        self.selection = self.component_for(frame).into_iter().collect();
        self.show_toast("Created component", false);
    }

    /// The component a just-converted node became (itself, or its wrapper).
    fn component_for(&self, id: NodeId) -> Option<NodeId> {
        let n = self.doc.get(id)?;
        if matches!(n.kind, NodeKind::Component(_)) {
            return Some(id);
        }
        n.parent.filter(|p| matches!(self.doc.get(*p).map(|n| &n.kind), Some(NodeKind::Component(_))))
    }

    /// Ctrl+Alt+B: detaches the selected instances.
    pub fn detach_selection(&mut self) {
        let insts = self.selected_instances();
        let mut tx = Tx::new();
        let mut done = Vec::new();
        for i in insts {
            let cmd = detach_instance(&mut self.doc, i);
            if self.push_cmd(&mut tx, cmd) {
                done.push(i);
            }
        }
        if done.is_empty() {
            return;
        }
        self.run_tx(tx);
        self.selection = done;
    }

    /// Context menu "Combine as variants".
    pub fn combine_selection_as_variants(&mut self) {
        let tops = self.top_selection();
        if tops.is_empty() {
            return;
        }
        let mut tx = Tx::new();
        let mut comps = Vec::new();
        for id in tops {
            let is_comp = matches!(self.doc.get(id).map(|n| &n.kind), Some(NodeKind::Component(_)));
            if !is_comp {
                let cmd = create_component(&mut self.doc, id);
                self.push_cmd(&mut tx, cmd);
            }
            if let Some(c) = self.component_for(id) {
                comps.push(c);
            }
        }
        if comps.is_empty() {
            tx.cancel(&mut self.doc);
            return;
        }
        let cmd = combine_as_variants(&mut self.doc, &comps);
        if !self.push_cmd(&mut tx, cmd) {
            tx.cancel(&mut self.doc);
            return;
        }
        let set = comps.first().and_then(|c| self.doc.get(*c)).and_then(|n| n.parent);
        self.run_tx(tx);
        if let Some(set) = set {
            self.selection = vec![set];
        }
        self.show_toast("Combined as variants", false);
    }

    /// Selects the main component of an instance and brings it into view.
    pub fn go_to_main(&mut self, id: NodeId) {
        let inst = if matches!(self.doc.get(id).map(|n| &n.kind), Some(NodeKind::Instance { .. })) { Some(id) } else { instance_root_of(&self.doc, id) };
        match inst.and_then(|i| self.main_of(i)) {
            Some(comp) => self.go_to_main_component(comp),
            None => self.show_toast("Main component not found", true),
        }
    }

    /// Selects a main component, switching page if needed, and zooms to it.
    pub fn go_to_main_component(&mut self, comp: NodeId) {
        // Copies of library components live on the hidden library page.
        if is_library_node(&self.doc, comp) {
            self.go_to_library_main(comp);
            return;
        }
        if let Some(page) = self.doc.page_of(comp) {
            if page != self.page {
                self.switch_page(page);
            }
        }
        self.selection = vec![comp];
        self.fit_selection();
    }

    /// Adds an instance of `comp` centred on page point `at`; returns it.
    pub fn insert_instance(&mut self, comp: NodeId, at: Vec2) -> Option<NodeId> {
        let size = self.doc.get(comp)?.size;
        let target = Vec2::new(at.x - size.x / 2.0, at.y - size.y / 2.0);
        let mut parent = container_at(&self.doc, self.page, at, &[]);
        let mut tx = Tx::new();
        for attempt in 0..2 {
            let inv = self.doc.world_transform(parent).invert()?;
            let local = inv.apply(target);
            let cmd = create_instance(&mut self.doc, comp, parent, local);
            if is_noop(&cmd) {
                // Inside the component itself (or its descendants): fall back to the page.
                if attempt == 0 {
                    parent = self.page;
                    continue;
                }
                return None;
            }
            let id = match &cmd {
                Command::Insert { nodes, .. } => nodes.first().map(|n| n.id),
                _ => None,
            };
            if !self.push_cmd(&mut tx, cmd) {
                return None;
            }
            layout::relayout_around(&mut self.doc, &mut tx.ed, parent);
            self.run_tx(tx);
            if let Some(id) = id {
                self.selection = vec![id];
            }
            return id;
        }
        None
    }

    /// Sets (or with `None` resets) a component property on an instance.
    pub fn set_instance_prop(&mut self, inst: NodeId, name: &str, value: Option<PropValue>) {
        let mut tx = Tx::new();
        let switching = matches!(value, Some(PropValue::Variant(_) | PropValue::Instance(_)))
            && self.doc.get(inst).is_some_and(|n| n.component.values.get(name) != value.as_ref());
        let cmd = set_instance_prop(&mut self.doc, inst, name, value);
        if switching && is_noop(&cmd) {
            self.show_toast("Cannot switch without losing custom slot content. Your instance is unchanged.", true);
            return;
        }
        if self.push_cmd(&mut tx, cmd) {
            self.refit_texts(&mut tx, inst);
            self.run_tx(tx);
        }
    }

    /// Swaps an instance to another component.
    pub fn swap_instance(&mut self, inst: NodeId, comp: NodeId) {
        let mut tx = Tx::new();
        let cmd = swap_instance(&mut self.doc, inst, comp);
        if is_noop(&cmd) && self.doc.get(inst).and_then(instance_component) != Some(comp) {
            self.show_toast("Cannot swap. Check for incompatible slots or a circular reference.", true);
            return;
        }
        if self.push_cmd(&mut tx, cmd) {
            self.run_tx(tx);
        }
    }

    /// "Reset all changes" on the selected instances.
    pub fn reset_selection(&mut self) {
        let insts = self.selected_instances();
        let mut tx = Tx::new();
        let mut any = false;
        for i in insts {
            let cmd = reset_instance(&mut self.doc, i);
            any |= self.push_cmd(&mut tx, cmd);
        }
        if any {
            let roots = self.selected_instances();
            for r in roots {
                self.refit_texts(&mut tx, r);
            }
            self.run_tx(tx);
        }
    }

    /// Resets specific overrides of one layer inside an instance.
    pub fn reset_node_overrides(&mut self, node: NodeId, fields: &[OverrideField]) {
        let mut tx = Tx::new();
        let cmd = reset_overrides(&mut self.doc, node, fields);
        if self.push_cmd(&mut tx, cmd) {
            self.run_tx(tx);
        }
    }

    /// Owner of the property definitions shown for `comp`: its set, else itself.
    pub fn prop_owner(&self, comp: NodeId) -> NodeId {
        self.doc.get(comp).and_then(|n| n.parent).filter(|p| matches!(self.doc.get(*p).map(|n| &n.kind), Some(NodeKind::ComponentSet(_)))).unwrap_or(comp)
    }

    fn comp_edit(&mut self, f: impl FnOnce(&mut Document) -> Command) {
        let mut tx = Tx::new();
        let cmd = f(&mut self.doc);
        if self.push_cmd(&mut tx, cmd) {
            self.run_tx(tx);
        }
    }

    pub fn rename_prop_def(&mut self, owner: NodeId, old: &str, new: &str) {
        let (old, new) = (old.to_string(), new.trim().to_string());
        self.comp_edit(|d| rename_prop(d, owner, &old, &new));
    }

    /// Adds a variant copied from `from` to its component set and selects it (Figma "+").
    pub fn add_variant_from(&mut self, from: NodeId) {
        // A lone main component: one click makes the set around it and the new variant
        // (component spec 02A), in one undo step.
        if set_of_variant(&self.doc, from).is_none() {
            if !matches!(self.doc.get(from).map(|n| &n.kind), Some(NodeKind::Component(_))) || self.doc.get(from).is_some_and(is_linked) {
                return;
            }
            let mut tx = Tx::new();
            let cmd = combine_as_variants(&mut self.doc, &[from]);
            if !self.push_cmd(&mut tx, cmd) {
                tx.cancel(&mut self.doc);
                return;
            }
            let cmd = add_variant(&mut self.doc, from);
            self.push_cmd(&mut tx, cmd);
            let set = set_of_variant(&self.doc, from);
            self.run_tx(tx);
            if let Some(new) = set.and_then(|s| self.doc.get(s)).and_then(|n| n.children.last().copied()).filter(|n| *n != from) {
                self.select_only(new);
            }
            return;
        }
        let Some(set) = set_of_variant(&self.doc, from) else { return };
        let before = self.doc.get(set).map(|n| n.children.len()).unwrap_or(0);
        self.comp_edit(|d| add_variant(d, from));
        if let Some(new) = self.doc.get(set).filter(|n| n.children.len() > before).and_then(|n| n.children.last().copied()) {
            self.select_only(new);
        }
    }

    /// The variant "Add variant" copies for the selection: a selected variant, or the last
    /// variant of a selected set.
    pub fn add_variant_source(&self) -> Option<NodeId> {
        let [one] = self.selection.as_slice() else { return None };
        let n = self.doc.get(*one)?;
        match n.kind {
            NodeKind::ComponentSet(_) => n.children.iter().rev().copied().find(|c| set_of_variant(&self.doc, *c).is_some()),
            NodeKind::Component(_) if !is_linked(n) => Some(*one),
            _ => None,
        }
    }

    /// "Add variant" from the context menu or the panel.
    pub fn add_variant_to_selection(&mut self) {
        if let Some(from) = self.add_variant_source() {
            self.add_variant_from(from);
        }
    }

    /// Edits the value of variant property `prop` on the selected variant.
    pub fn set_variant_value_of(&mut self, variant: NodeId, prop: &str, value: &str) {
        let (prop, value) = (prop.to_string(), value.to_string());
        self.comp_edit(|d| set_variant_value(d, variant, &prop, &value));
    }

    /// Selected frame of a main component that can be turned into (or back from) a slot.
    pub fn slot_target(&self) -> Option<(NodeId, bool)> {
        match self.selection.as_slice() {
            [id] if can_be_slot(&self.doc, *id) => self.doc.get(*id).map(|n| (*id, n.component.slot)),
            _ => None,
        }
    }

    /// "Convert to slot" / "Remove slot" on the selected nested frame of a main component.
    pub fn toggle_slot(&mut self) {
        let Some((id, on)) = self.slot_target() else { return };
        if on {
            self.comp_edit(|d| remove_slot(d, id));
            self.show_toast("Slot removed", false);
        } else {
            self.convert_to_slot(id, None);
        }
    }

    /// Convert to slot (spec 02E), bound to existing slot property `prop` or a new one.
    /// A new slot property opens its settings, as in Figma.
    pub fn convert_to_slot(&mut self, frame: NodeId, prop: Option<&str>) {
        let Some(comp) = enclosing_component(&self.doc, frame) else { return };
        let owner = props_owner(&self.doc, comp);
        let before: Vec<String> = self.doc.get(owner).map(|o| o.component.props.iter().map(|p| p.name.clone()).collect()).unwrap_or_default();
        let prop = prop.map(String::from);
        self.comp_edit(|d| convert_to_slot(d, frame, prop.as_deref()));
        let new = self.doc.get(owner).and_then(|o| o.component.props.iter().find(|p| !before.contains(&p.name)).map(|p| p.name.clone()));
        if self.doc.get(frame).is_some_and(|n| n.component.slot) {
            self.show_toast("Converted to slot", false);
        }
        if let Some(name) = new {
            self.ui.comp_dialog = crate::panels::comp_dialogs::Dialog::edit_prop(&self.doc, owner, &name);
        }
    }

    /// Wrap in new slot (spec 02E): wraps the selected layers of a main component in a new
    /// frame that becomes a slot; the layers stay as its default content.
    pub fn wrap_in_new_slot(&mut self) {
        let ids = self.same_parent_tops();
        let Some(first) = ids.first().copied() else { return };
        let Some(parent) = self.doc.get(first).and_then(|n| n.parent) else { return };
        if enclosing_component(&self.doc, parent).is_none() || self.doc.get(first).is_some_and(is_linked) {
            return;
        }
        let mut tx = Tx::new();
        let Some(frame) = self.wrap_in_container(&mut tx, &ids, true) else {
            tx.cancel(&mut self.doc);
            return;
        };
        if let Some(n) = tx.ed.node(&mut self.doc, frame) {
            n.name = "Slot".into();
            n.fills.clear();
        }
        self.run_tx(tx);
        self.selection = vec![frame];
        self.convert_to_slot(frame, None);
    }

    /// True when the selection can be wrapped in a new slot: layers inside a main component.
    pub fn can_wrap_in_slot(&self) -> bool {
        let ids = self.same_parent_tops();
        !ids.is_empty()
            && ids.len() == self.top_selection().len()
            && ids.iter().all(|id| self.doc.get(*id).is_some_and(|n| !is_linked(n) && !matches!(n.kind, NodeKind::Component(_) | NodeKind::ComponentSet(_))))
            && ids.first().and_then(|i| self.doc.get(*i)).and_then(|n| n.parent).is_some_and(|p| enclosing_component(&self.doc, p).is_some())
    }

    /// The slot copy (in an instance) the selection is or is inside.
    pub fn selected_slot(&self) -> Option<NodeId> {
        let [one] = self.selection.as_slice() else { return None };
        let n = self.doc.get(*one)?;
        if n.component.slot && is_linked(n) && !is_top_instance(n) {
            return Some(*one);
        }
        slot_of(&self.doc, *one)
    }

    /// More actions → Delete contents: empties a slot in this instance (an explicit action).
    pub fn clear_slot(&mut self, slot: NodeId) {
        let kids = self.doc.get(slot).map(|n| n.children.clone()).unwrap_or_default();
        if kids.is_empty() {
            return;
        }
        let mut tx = Tx::new();
        for k in kids {
            let _ = tx.cmd(&mut self.doc, Command::Remove { id: k });
        }
        layout::relayout_around(&mut self.doc, &mut tx.ed, slot);
        if let Some(n) = tx.ed.node(&mut self.doc, slot) {
            n.component.overrides.insert(OverrideField::SlotContent);
        }
        tx.trusted = true;
        self.run_tx(tx);
        self.selection = vec![slot];
        self.show_toast("Slot contents deleted", false);
    }

    /// More actions → Reset slot: restores the main component's default slot content.
    pub fn reset_slot(&mut self, slot: NodeId) {
        self.comp_edit(|d| reset_overrides(d, slot, &[OverrideField::SlotContent]));
        if self.doc.get(slot).is_some() {
            self.selection = vec![slot];
        }
        self.show_toast("Slot reset", false);
    }

    /// Instance menu → Push changes to main component.
    pub fn push_changes_to_main(&mut self, inst: NodeId) {
        let before = self.hist.undo_len();
        self.comp_edit(|d| push_overrides_to_main(d, inst));
        if self.hist.undo_len() != before {
            self.show_toast("Changes pushed to main component", false);
        }
    }

    /// Select matching layers (Figma): every layer on this page with the same name and type
    /// as the selected one.
    pub fn select_matching_layers(&mut self) {
        let Some(first) = self.selection.first().and_then(|id| self.doc.get(*id)).cloned() else { return };
        let kind = std::mem::discriminant(&first.kind);
        let mut out = Vec::new();
        self.doc.walk(self.page, |n, _| {
            if n.name == first.name && std::mem::discriminant(&n.kind) == kind {
                out.push(n.id);
            }
        });
        if !out.is_empty() {
            self.selection = out;
        }
    }

    /// Component configuration "Simplify all instances".
    pub fn set_simplify_instances(&mut self, comp: NodeId, on: bool) {
        self.comp_edit(|d| set_simplify_instances(d, comp, on));
    }

    /// Component configuration: description and documentation link.
    pub fn set_component_info(&mut self, comp: NodeId, description: &str, link: &str) {
        let (d, l) = (description.to_string(), link.to_string());
        self.comp_edit(|doc| set_component_info(doc, comp, &d, &l));
    }

    /// Drag-reorder of a property row.
    pub fn move_prop_def(&mut self, owner: NodeId, name: &str, to: usize) {
        let name = name.to_string();
        self.comp_edit(|d| move_prop(d, owner, &name, to));
    }

    /// "Edit variant property": rename, rename values and reorder them.
    pub fn edit_variant_prop(&mut self, set: NodeId, old: &str, new_name: &str, renames: &[(String, String)], order: &[String]) -> bool {
        let before = self.hist_len();
        let (o, n) = (old.to_string(), new_name.to_string());
        self.comp_edit(|d| edit_variant_prop(d, set, &o, &n, renames, order));
        let ok = self.hist_len() != before;
        if !ok && (o != n || !renames.is_empty()) {
            self.show_toast("Each variant needs a unique combination of values", true);
        }
        ok
    }

    fn hist_len(&self) -> usize {
        self.hist.undo_len()
    }

    /// Updates a property's default value and settings (kind stays the same).
    pub fn update_prop_def(&mut self, owner: NodeId, name: &str, kind: PropKind, default: PropValue) {
        let name = name.to_string();
        self.comp_edit(|d| update_prop_def(d, owner, &name, kind, default));
    }

    /// Creates a property from the "Create component property" dialog, then binds `bind`
    /// (a layer field) to it. A Variant property on a lone component makes a set first.
    pub fn create_prop(&mut self, owner: NodeId, name: &str, kind: PropKind, default: PropValue, bind: Option<(NodeId, OverrideField)>) -> Option<String> {
        let name = name.trim().to_string();
        if name.is_empty() {
            return None;
        }
        if let PropKind::Variant { options } = &kind {
            return self.create_variant_prop(owner, &name, options.first().cloned().unwrap_or_else(|| "Default".into()));
        }
        let taken = self.doc.get(owner).is_some_and(|o| o.component.props.iter().any(|p| p.name == name));
        if taken {
            self.show_toast("A property with this name already exists", true);
            return None;
        }
        let mut tx = Tx::new();
        let cmd = add_prop(&mut self.doc, owner, ComponentPropDef { name: name.clone(), kind, default });
        if !self.push_cmd(&mut tx, cmd) {
            tx.cancel(&mut self.doc);
            return None;
        }
        if let Some((node, field)) = bind {
            let cmd = if field == OverrideField::SlotContent {
                convert_to_slot(&mut self.doc, node, Some(&name))
            } else {
                bind_prop(&mut self.doc, node, field, Some(&name))
            };
            self.push_cmd(&mut tx, cmd);
        }
        self.run_tx(tx);
        Some(name)
    }

    /// Variant property: on a set, every variant gets `value` for it; a lone component first
    /// becomes a one-variant set (Figma "Variant" on a main component).
    fn create_variant_prop(&mut self, owner: NodeId, name: &str, value: String) -> Option<String> {
        if name.contains(['=', ',']) || value.contains(['=', ',']) {
            self.show_toast("Names can't contain = or ,", true);
            return None;
        }
        let set = match self.doc.get(owner).map(|n| &n.kind) {
            Some(NodeKind::ComponentSet(_)) => owner,
            Some(NodeKind::Component(_)) => {
                self.selection = vec![owner];
                self.combine_selection_as_variants();
                let set = set_of_variant(&self.doc, owner)?;
                // Combine named the property "Property 1"; give it the requested name.
                let first =
                    self.doc.get(set).and_then(|s| s.component.props.iter().find(|p| matches!(p.kind, PropKind::Variant { .. })).map(|p| p.name.clone()));
                if let Some(first) = first {
                    let opts = self.doc.get(set).and_then(|s| s.component.props.iter().find(|p| p.name == first)).and_then(|p| match &p.kind {
                        PropKind::Variant { options } => Some(options.clone()),
                        _ => None,
                    });
                    let renames: Vec<(String, String)> = opts.iter().flatten().map(|o| (o.clone(), value.clone())).collect();
                    let order = vec![value.clone()];
                    self.edit_variant_prop(set, &first, name, &renames, &order);
                }
                return Some(name.to_string());
            }
            _ => return None,
        };
        if self.doc.get(set).is_some_and(|s| s.component.props.iter().any(|p| p.name == name)) {
            self.show_toast("A property with this name already exists", true);
            return None;
        }
        let mut tx = Tx::new();
        for v in components_of(&self.doc, set) {
            let cmd = set_variant_value(&mut self.doc, v, name, &value);
            self.push_cmd(&mut tx, cmd);
        }
        self.run_tx(tx);
        Some(name.to_string())
    }

    /// Exposes the properties of nested instances `ids` of `owner` on its instances.
    pub fn set_exposed(&mut self, owner: NodeId, ids: &[NodeId]) {
        let ids = ids.to_vec();
        self.comp_edit(|d| set_exposed(d, owner, &ids));
    }

    /// Multi-edit variants (Q): only meaningful while the selection is in a component set.
    pub fn multi_edit_available(&self) -> bool {
        self.selection.iter().any(|id| {
            let mut cur = Some(*id);
            while let Some(c) = cur {
                let Some(n) = self.doc.get(c) else { return false };
                if matches!(n.kind, NodeKind::ComponentSet(_)) || set_of_variant(&self.doc, c).is_some() {
                    return true;
                }
                cur = n.parent;
            }
            false
        })
    }

    pub fn toggle_multi_edit(&mut self) {
        if !self.ui.multi_edit && !self.multi_edit_available() {
            return;
        }
        self.ui.multi_edit = !self.ui.multi_edit;
    }

    /// Ctrl+Alt+Shift+K: go to the main component, remembering where to return.
    pub fn go_to_main_with_return(&mut self) {
        let Some(id) = self.selection.first().copied() else { return };
        let inst = if matches!(self.doc.get(id).map(|n| &n.kind), Some(NodeKind::Instance { .. })) { Some(id) } else { instance_root_of(&self.doc, id) };
        if inst.and_then(|i| self.main_of(i)).is_none() {
            self.show_toast("Main component not found", true);
            return;
        }
        let back = crate::app::ReturnTo {
            file_id: self.lib_file.as_ref().map(|f| f.id.clone()),
            path: self.file_path.clone(),
            session: self.document_session.clone(),
            page: self.page,
            selection: self.selection.clone(),
            view: self.view,
        };
        self.go_to_main(id);
        if self.document_session != back.session || self.selection != back.selection || self.page != back.page {
            self.ui.return_to = Some(back);
        }
    }

    /// "Return to instance": back to the page, selection and view "Go to main" left.
    pub fn return_to_instance(&mut self) {
        let Some(r) = self.ui.return_to.clone() else { return };
        if r.session != self.document_session {
            if self.has_unsaved_work() {
                self.show_toast("Save your changes and finish sharing before returning.", true);
                return;
            }
            if self.lib_file.is_some() {
                if let Err(error) = self.write_library_file(true) {
                    self.show_toast(error, true);
                    return;
                }
            }
            if let Some(id) = &r.file_id {
                self.open_library_file(id);
                if self.lib_file.as_ref().map(|f| &f.id) != Some(id) {
                    return;
                }
            } else if let Some(path) = &r.path {
                self.open_path(path.clone());
                if self.file_path.as_ref() != Some(path) {
                    return;
                }
            } else {
                self.show_toast("The original file is unavailable.", true);
                return;
            }
        }
        self.ui.return_to = None;
        if self.doc.get(r.page).is_none() || !r.selection.iter().any(|id| self.doc.get(*id).is_some()) {
            self.show_toast("The original instance is no longer available.", true);
            return;
        }
        if self.doc.get(r.page).is_some() && r.page != self.page {
            self.switch_page(r.page);
        }
        self.selection = r.selection.into_iter().filter(|id| self.doc.get(*id).is_some()).collect();
        self.view = r.view;
    }

    /// Inserts `comp` at the centre of the view (Quick insert / component details).
    pub fn insert_at_view_center(&mut self, comp: NodeId) -> Option<NodeId> {
        let c = self.canvas_rect.center();
        let at = Vec2::new(
            self.view.offset.x + (c.x - self.canvas_rect.left()) / self.view.zoom,
            self.view.offset.y + (c.y - self.canvas_rect.top()) / self.view.zoom,
        );
        let id = self.insert_instance(comp, at)?;
        self.selection = vec![id];
        Some(id)
    }

    pub fn delete_prop_def(&mut self, owner: NodeId, name: &str) {
        let name = name.to_string();
        self.comp_edit(|d| delete_prop(d, owner, &name));
    }

    /// Binds a layer's visibility / characters / instance to a property (or unbinds with `None`).
    pub fn bind_prop(&mut self, node: NodeId, field: OverrideField, prop: Option<&str>) {
        let prop = prop.map(String::from);
        self.comp_edit(|d| bind_prop(d, node, field, prop.as_deref()));
    }

    /// Components for the Assets panel, in page order.
    pub fn local_components(&self) -> Vec<AssetEntry> {
        let mut out = Vec::new();
        for pid in &self.doc.pages {
            let Some(page) = self.doc.get(*pid) else { continue };
            let mut found = Vec::new();
            self.doc.walk(*pid, |n, _| {
                if matches!(n.kind, NodeKind::Component(_)) {
                    found.push(n.id);
                }
            });
            for c in found {
                let Some(n) = self.doc.get(c) else { continue };
                let set = n.parent.and_then(|p| self.doc.get(p)).filter(|p| matches!(p.kind, NodeKind::ComponentSet(_)));
                // A set is listed once, through its first variant.
                if let Some(set) = set {
                    if set.children.iter().copied().find(|k| matches!(self.doc.get(*k).map(|x| &x.kind), Some(NodeKind::Component(_)))) != Some(c) {
                        continue;
                    }
                }
                let container = set
                    .map(|s| s.parent)
                    .unwrap_or(n.parent)
                    .and_then(|p| self.doc.get(p))
                    .filter(|p| !matches!(p.kind, NodeKind::Page { .. }))
                    .map(|p| p.name.clone())
                    .unwrap_or_default();
                let label = set.map(|s| s.name.clone()).unwrap_or_else(|| n.name.clone());
                out.push(AssetEntry { page: page.name.clone(), container, name: label, id: c, variants: set.map(|s| s.children.len()).unwrap_or(0) });
            }
        }
        out
    }
}
