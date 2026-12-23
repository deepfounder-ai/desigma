//! Edit sessions: mutate the document directly (for live previews while
//! dragging) while remembering the original state of every touched node, then
//! turn the net change into one undoable `Command::Batch`.

use desigma_doc::{Command, DocError, Document, History, Node, NodeId, OverrideField};
use std::collections::BTreeMap;

#[derive(Default)]
pub struct Edit {
    before: BTreeMap<NodeId, Node>,
}

impl Edit {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the original state of `id` (first touch wins).
    pub fn touch(&mut self, doc: &Document, id: NodeId) {
        if let std::collections::btree_map::Entry::Vacant(slot) = self.before.entry(id) {
            if let Some(n) = doc.get(id) {
                slot.insert(n.clone());
            }
        }
    }

    /// Ids of every node touched so far.
    pub fn touched(&self) -> Vec<NodeId> {
        self.before.keys().copied().collect()
    }

    /// Mutable access to a node, recording its original state.
    pub fn node<'a>(&mut self, doc: &'a mut Document, id: NodeId) -> Option<&'a mut Node> {
        self.touch(doc, id);
        doc.get_mut(id)
    }

    /// Puts every touched node back to its original state.
    pub fn revert(&self, doc: &mut Document) {
        for (id, n) in &self.before {
            if let Some(cur) = doc.get_mut(*id) {
                // Structure (parent/children) is owned by structural commands.
                let (parent, children) = (cur.parent, std::mem::take(&mut cur.children));
                *cur = n.clone();
                cur.parent = parent;
                cur.children = children;
            }
        }
    }

    /// Update commands for every touched node whose properties changed.
    fn updates(&self, doc: &Document) -> Vec<Command> {
        let mut out = Vec::new();
        for (id, old) in &self.before {
            if let Some(cur) = doc.get(*id) {
                let mut o = old.clone();
                o.parent = cur.parent;
                o.children = cur.children.clone();
                if *cur != o {
                    out.push(Command::Update { node: Box::new(cur.clone()) });
                }
            }
        }
        out
    }
}

/// A transaction: structural commands applied immediately plus an [`Edit`] for
/// property changes, committed as one undo step.
#[derive(Default)]
pub struct Tx {
    pub ed: Edit,
    cmds: Vec<Command>,
    inverses: Vec<Command>,
    /// Set by component operations (property values, swaps, resets, detach) that rebuild
    /// instance contents themselves: the instance locks below do not apply to them.
    pub trusted: bool,
    /// "Multi-edit variants" is on: edits to a variant's layers are repeated on the matching
    /// layers (same name path) of the other variants in its set.
    pub multi_edit: bool,
}

/// What a commit did, and which instance locks it applied.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Commit {
    /// A history step was recorded.
    pub changed: bool,
    /// Nodes whose edit to a property set by their main component was put back.
    pub locked_props: usize,
    /// The transaction tried to add, remove or reorder layers inside an instance (outside
    /// a slot) and was cancelled as a whole.
    pub locked_structure: bool,
}

/// Parents whose children a structural command changes (in `doc` after it applied, or in
/// the inverse for removed nodes).
fn changed_parents(c: &Command, out: &mut Vec<NodeId>) {
    match c {
        Command::Insert { parent, .. } | Command::Reparent { parent, .. } => out.push(*parent),
        Command::Batch(v) => v.iter().for_each(|c| changed_parents(c, out)),
        _ => {}
    }
}

impl Tx {
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies a structural command now and remembers it for the commit.
    pub fn cmd(&mut self, doc: &mut Document, c: Command) -> Result<(), DocError> {
        if matches!(&c, Command::Batch(items) if items.is_empty()) {
            return Ok(());
        }
        let inv = c.clone().apply(doc)?;
        self.cmds.push(c);
        self.inverses.push(inv);
        Ok(())
    }

    /// Restores the document to its state before the transaction began.
    pub fn cancel(mut self, doc: &mut Document) {
        self.ed.revert(doc);
        while let Some(inv) = self.inverses.pop() {
            let _ = inv.apply(doc);
        }
    }

    pub fn commit(self, doc: &mut Document, hist: &mut History) -> Result<bool, DocError> {
        self.commit_report(doc, hist).map(|c| c.changed)
    }

    /// Commits like [`Tx::commit`] and reports the instance locks it applied: edits to
    /// properties that the main component sets are put back, and adding, removing or
    /// reordering layers inside an instance (outside its slots) cancels the transaction.
    /// Changes inside a slot mark that slot's content as changed for this instance.
    pub fn commit_report(mut self, doc: &mut Document, hist: &mut History) -> Result<Commit, DocError> {
        let mut report = Commit::default();
        // connectors follow the nodes they join (and a moved connector its free ends)
        crate::connect::reroute_touched(doc, &mut self.ed);
        let mut parents = Vec::new();
        if !self.trusted {
            self.cmds.iter().chain(self.inverses.iter()).for_each(|c| changed_parents(c, &mut parents));
            parents.sort();
            parents.dedup();
            if parents.iter().any(|p| crate::components::structure_locked(doc, *p)) {
                report.locked_structure = true;
                self.cancel(doc);
                return Ok(report);
            }
        }
        let mut updates = self.ed.updates(doc);
        if !self.trusted {
            report.locked_props = crate::components::lock_instance_edits(doc, &self.ed.before, &mut updates);
            // Slot content changed in an instance: keep it through later syncs.
            let mut slots: Vec<NodeId> = parents.iter().filter_map(|p| crate::components::slot_for_parent(doc, *p)).collect();
            slots.sort();
            slots.dedup();
            for slot in slots {
                if doc.get(slot).is_some_and(|n| n.component.overrides.contains(&OverrideField::SlotContent)) {
                    continue;
                }
                match updates.iter_mut().find_map(|u| match u {
                    Command::Update { node } if node.id == slot => Some(node),
                    _ => None,
                }) {
                    Some(node) => {
                        node.component.overrides.insert(OverrideField::SlotContent);
                    }
                    None => {
                        if let Some(n) = doc.get(slot) {
                            let mut n = n.clone();
                            n.component.overrides.insert(OverrideField::SlotContent);
                            updates.push(Command::Update { node: Box::new(n) });
                        }
                    }
                }
            }
        }
        if self.multi_edit {
            crate::components::multi_edit_updates(doc, &self.ed.before, &mut updates);
        }
        crate::components::record_overrides(doc, &self.ed.before, &mut updates);
        self.ed.revert(doc);
        while let Some(inv) = self.inverses.pop() {
            inv.apply(doc)?;
        }
        let mut all = std::mem::take(&mut self.cmds);
        all.extend(updates);
        // A refused edit can leave updates that change nothing.
        all.retain(|c| match c {
            Command::Update { node } => doc.get(node.id).is_none_or(|cur| cur != node.as_ref()),
            _ => true,
        });
        if all.is_empty() {
            return Ok(report);
        }
        let cmd = if all.len() == 1 { all.pop().unwrap() } else { Command::Batch(all) };
        // Edits to a main component also update its instances, in the same undo step.
        let mut trial = doc.clone();
        let cmd = crate::components::with_sync(&mut trial, cmd);
        hist.exec(&mut trial, cmd)?;
        *doc = trial;
        report.changed = true;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use desigma_doc::{Rect, Vec2};

    #[test]
    fn tx_structural_plus_props_undo_together() {
        let mut d = Document::new("t");
        let page = d.add_page("p");
        let a = d.alloc_id();
        d.insert(page, Node::rectangle(a, Rect::new(0.0, 0.0, 10.0, 10.0))).unwrap();
        let mut h = History::default();
        let mut tx = Tx::new();
        let nid = d.alloc_id();
        tx.cmd(&mut d, Command::Insert { parent: page, index: 1, nodes: vec![Node::rectangle(nid, Rect::new(0.0, 0.0, 5.0, 5.0))] }).unwrap();
        tx.ed.node(&mut d, nid).unwrap().size = Vec2::new(50.0, 50.0);
        tx.ed.node(&mut d, a).unwrap().opacity = 0.1;
        assert!(tx.commit(&mut d, &mut h).unwrap());
        assert_eq!(d.get(nid).unwrap().size.x, 50.0);
        assert_eq!(d.get(a).unwrap().opacity, 0.1);
        h.undo(&mut d).unwrap();
        assert!(d.get(nid).is_none());
        assert_eq!(d.get(a).unwrap().opacity, 1.0);
        assert!(!h.can_undo());
        h.redo(&mut d).unwrap();
        assert_eq!(d.get(nid).unwrap().size.x, 50.0);
    }

    #[test]
    fn multi_edit_repeats_an_edit_on_matching_layers_of_sibling_variants() {
        let mut d = Document::new("t");
        let page = d.add_page("p");
        let mut variants = Vec::new();
        for (i, name) in ["State=Default", "State=Hover"].iter().enumerate() {
            let f = d.alloc_id();
            let mut fr = Node::frame(f, Rect::new(0.0, i as f32 * 60.0, 100.0, 40.0));
            fr.name = (*name).into();
            d.insert(page, fr).unwrap();
            let r = d.alloc_id();
            let mut bg = Node::rectangle(r, Rect::new(0.0, 0.0, 100.0, 40.0));
            bg.name = "bg".into();
            d.insert(f, bg).unwrap();
            let c = desigma_doc::create_component(&mut d, f);
            c.apply(&mut d).unwrap();
            variants.push(f);
        }
        let c = desigma_doc::combine_as_variants(&mut d, &variants);
        c.apply(&mut d).unwrap();
        let bg = |d: &Document, v: NodeId| d.get(v).unwrap().children[0];
        let mut h = History::default();
        // Off (the default): only the edited variant changes.
        let mut tx = Tx::new();
        let b0 = bg(&d, variants[0]);
        tx.ed.node(&mut d, b0).unwrap().opacity = 0.5;
        tx.commit(&mut d, &mut h).unwrap();
        assert_eq!(d.get(bg(&d, variants[1])).unwrap().opacity, 1.0);
        // On: the matching "bg" of the other variant follows, the variants stay in place.
        let mut tx = Tx::new();
        tx.multi_edit = true;
        tx.ed.node(&mut d, b0).unwrap().corner_radii = [8.0; 4];
        let y_before = d.get(variants[1]).unwrap().transform.translation().y;
        tx.commit(&mut d, &mut h).unwrap();
        assert_eq!(d.get(bg(&d, variants[1])).unwrap().corner_radii, [8.0; 4]);
        assert_eq!(d.get(variants[1]).unwrap().transform.translation().y, y_before);
        // One undo step for both.
        h.undo(&mut d).unwrap();
        assert_eq!(d.get(bg(&d, variants[1])).unwrap().corner_radii, [0.0; 4]);
    }

    #[test]
    fn tx_cancel_restores() {
        let mut d = Document::new("t");
        let page = d.add_page("p");
        let mut tx = Tx::new();
        let nid = d.alloc_id();
        tx.cmd(&mut d, Command::Insert { parent: page, index: 0, nodes: vec![Node::rectangle(nid, Rect::new(0.0, 0.0, 5.0, 5.0))] }).unwrap();
        tx.cancel(&mut d);
        assert!(d.get(nid).is_none());
        assert!(d.get(page).unwrap().children.is_empty());
    }

    #[test]
    fn commit_is_single_undo_step() {
        let mut d = Document::new("t");
        let page = d.add_page("p");
        let a = d.alloc_id();
        d.insert(page, Node::rectangle(a, Rect::new(0.0, 0.0, 10.0, 10.0))).unwrap();
        let b = d.alloc_id();
        d.insert(page, Node::rectangle(b, Rect::new(0.0, 0.0, 10.0, 10.0))).unwrap();
        let mut h = History::default();
        let mut e = Tx::new();
        e.ed.node(&mut d, a).unwrap().opacity = 0.5;
        e.ed.node(&mut d, b).unwrap().opacity = 0.25;
        assert!(e.commit(&mut d, &mut h).unwrap());
        assert_eq!(d.get(a).unwrap().opacity, 0.5);
        h.undo(&mut d).unwrap();
        assert_eq!(d.get(a).unwrap().opacity, 1.0);
        assert_eq!(d.get(b).unwrap().opacity, 1.0);
        assert!(!h.can_undo());
    }

    #[test]
    fn noop_edit_records_nothing() {
        let mut d = Document::new("t");
        let page = d.add_page("p");
        let a = d.alloc_id();
        d.insert(page, Node::rectangle(a, Rect::new(0.0, 0.0, 10.0, 10.0))).unwrap();
        let mut h = History::default();
        let mut e = Tx::new();
        e.ed.node(&mut d, a);
        assert!(!e.commit(&mut d, &mut h).unwrap());
        assert!(!h.can_undo());
    }
}
