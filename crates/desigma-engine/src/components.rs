use desigma_doc::*;
use std::collections::BTreeMap;
fn is_noop(c: &Command) -> bool {
    matches!(c, Command::Batch(v) if v.is_empty())
}

fn ids_of(doc: &Document, cmd: &Command, out: &mut Vec<NodeId>) {
    match cmd {
        Command::Insert { parent, nodes, .. } => {
            out.push(*parent);
            out.extend(nodes.iter().map(|n| n.id));
        }
        Command::Remove { id } => {
            out.push(*id);
            out.extend(doc.get(*id).and_then(|n| n.parent));
        }
        Command::Reparent { id, parent, .. } => {
            out.push(*id);
            out.push(*parent);
            out.extend(doc.get(*id).and_then(|n| n.parent));
        }
        Command::Update { node } => {
            out.push(node.id);
            out.extend(doc.get(node.id).and_then(|n| n.parent));
        }
        Command::SetNodeMotion { node, .. } => {
            out.push(*node);
            out.extend(doc.get(*node).and_then(|n| n.parent));
        }
        Command::Batch(v) => v.iter().for_each(|c| ids_of(doc, c, out)),
        Command::InsertPage { .. }
        | Command::RemovePage { .. }
        | Command::SetFlows { .. }
        | Command::SetVariables { .. }
        | Command::SetGuides { .. }
        | Command::SetPrototypeDevice { .. }
        | Command::SetBoardSession { .. }
        | Command::SetComments { .. }
        | Command::SetLibraryState { .. }
        | Command::SetTimeline { .. }
        | Command::SetStyles { .. } => {}
    }
}

/// The component (or set) whose instances must follow an edit to `id`.
fn owner_of(doc: &Document, id: NodeId) -> Option<NodeId> {
    match doc.get(id)?.kind {
        NodeKind::ComponentSet(_) => Some(id),
        _ => enclosing_component(doc, id),
    }
}

/// Flags the fields a user edit changed on nodes that mirror a main component,
/// so later syncs keep them. `before` holds the pre-edit state of touched nodes.
pub fn record_overrides(doc: &Document, before: &BTreeMap<NodeId, Node>, cmds: &mut [Command]) {
    for c in cmds.iter_mut() {
        let Command::Update { node } = c else { continue };
        let Some(old) = before.get(&node.id) else { continue };
        if !is_linked(node) || old.component.source != node.component.source {
            continue;
        }
        let ov = user_overrides(doc, before, old, node);
        node.component.overrides.extend(ov);
    }
}

/// The fields a user edit changed on a mirrored node, minus changes that come from
/// moving or resizing its instance or from auto layout rather than from the user.
fn user_overrides(doc: &Document, before: &BTreeMap<NodeId, Node>, old: &Node, node: &Node) -> std::collections::BTreeSet<OverrideField> {
    let mut ov = record_override(old, node);
    if is_top_instance(node) {
        // Moving, hiding or locking an instance is not an override of its main.
        for f in [OverrideField::Transform, OverrideField::Visible, OverrideField::Locked] {
            ov.remove(&f);
        }
    } else {
        // Constraint relayout after resizing the instance is not a user override.
        if let Some(root) = instance_root_of(doc, node.id) {
            if before.get(&root).zip(doc.get(root)).is_some_and(|(a, b)| a.size != b.size) {
                ov.remove(&OverrideField::Size);
                ov.remove(&OverrideField::Transform);
            }
        }
        // Positions and fitted sizes inside auto layout come from the layout pass.
        let parent_al = node.parent.and_then(|p| doc.get(p)).and_then(|p| p.kind.frame_props()).is_some_and(|f| f.auto_layout.is_some());
        if parent_al {
            ov.remove(&OverrideField::Transform);
            let derived = node.layout_child.horizontal != Sizing::Fixed
                || node.layout_child.vertical != Sizing::Fixed
                || matches!(&node.kind, NodeKind::Text(t) if t.auto_resize != TextAutoResize::None);
            if derived {
                ov.remove(&OverrideField::Size);
            }
        } else if matches!(&node.kind, NodeKind::Text(t) if t.auto_resize == TextAutoResize::WidthAndHeight) {
            ov.remove(&OverrideField::Size);
        }
    }
    ov
}

/// Whether a placed instance may change `f` itself (component spec 03 and 04): the text of a
/// text layer, which component a nested instance shows (icon swap) and the lock
/// toggle; the instance as a whole may also be resized. Everything else (fills, strokes,
/// effects, radius, typography, spacing and layout) is set by its main component.
pub fn instance_may_change(f: OverrideField, top: bool) -> bool {
    match f {
        OverrideField::Characters | OverrideField::MainComponent | OverrideField::Locked => true,
        OverrideField::Size => top,
        _ => false,
    }
}

/// Puts back every field an edit changed that [`instance_may_change`] does not allow, on
/// nodes that mirror a main component, so ordinary instances keep their source design.
/// Slot content (see [`in_slot`]) is free. Returns how many nodes had a change refused.
pub fn lock_instance_edits(doc: &Document, before: &BTreeMap<NodeId, Node>, cmds: &mut [Command]) -> usize {
    let mut refused = 0;
    for c in cmds.iter_mut() {
        let Command::Update { node } = c else { continue };
        let Some(old) = before.get(&node.id) else { continue };
        if !is_linked(node) || old.component.source != node.component.source || in_slot(doc, node.id) {
            continue;
        }
        let top = is_top_instance(node);
        let ov = user_overrides(doc, before, old, node);
        let typed = ov.contains(&OverrideField::Characters);
        let mut hit = false;
        for f in ov {
            if instance_may_change(f, top) {
                continue;
            }
            match f {
                // Typing moves text runs and can refit the box: keep those, restore the style.
                OverrideField::TextStyle if typed => {
                    if let (NodeKind::Text(a), NodeKind::Text(b)) = (&old.kind, &mut node.kind) {
                        if a.style != b.style
                            || a.auto_resize != b.auto_resize
                            || a.max_lines != b.max_lines
                            || a.paragraph != b.paragraph
                            || a.direction != b.direction
                        {
                            b.style = a.style.clone();
                            b.auto_resize = a.auto_resize;
                            b.max_lines = a.max_lines;
                            b.paragraph = a.paragraph.clone();
                            b.direction = a.direction;
                            hit = true;
                        }
                    }
                }
                OverrideField::Size if typed => {}
                _ => {
                    copy_override_field(f, old, node);
                    hit = true;
                }
            }
        }
        if hit {
            refused += 1;
        }
    }
    refused
}

/// True when adding, removing or reordering children of `parent` would change the structure of
/// an instance: `parent` mirrors a main-component node and is neither a slot nor inside one.
pub fn structure_locked(doc: &Document, parent: NodeId) -> bool {
    doc.get(parent).is_some_and(|p| is_linked(p) && !p.component.slot) && !in_slot(doc, parent)
}

/// The slot copy whose content changes when children of `parent` change: `parent` itself when
/// it is a slot in an instance, else the slot it sits in.
pub fn slot_for_parent(doc: &Document, parent: NodeId) -> Option<NodeId> {
    match doc.get(parent) {
        Some(p) if p.component.slot && is_linked(p) && !is_top_instance(p) => Some(parent),
        Some(_) => slot_of(doc, parent),
        None => None,
    }
}

/// Records overrides for every `Update` in `cmd`, batches included.
fn record_overrides_deep(doc: &Document, before: &BTreeMap<NodeId, Node>, cmd: &mut Command) {
    match cmd {
        Command::Batch(items) => items.iter_mut().for_each(|c| record_overrides_deep(doc, before, c)),
        one => record_overrides(doc, before, std::slice::from_mut(one)),
    }
}

/// Prepares one command the way the editor commits an edit: a change to a
/// mirrored node becomes an override on it (against `before`, the pre-edit
/// state of the nodes the command touches) and a change to a main component
/// re-syncs its instances, all in the same undo step. Hosts that call
/// [`desigma_doc::History::exec`] directly would lose both.
pub fn prepare(doc: &mut Document, cmd: Command) -> Command {
    let mut ids = Vec::new();
    ids_of(doc, &cmd, &mut ids);
    let before: BTreeMap<NodeId, Node> = ids.iter().filter_map(|id| doc.get(*id).map(|n| (*id, n.clone()))).collect();
    let mut cmd = cmd;
    record_overrides_deep(doc, &before, &mut cmd);
    with_sync(doc, cmd)
}

/// Wraps `cmd` so that editing a main component also re-syncs its instances in
/// the same undo step. Cascades through components nested in other components.
pub fn with_sync(doc: &mut Document, cmd: Command) -> Command {
    let mut ids = Vec::new();
    ids_of(doc, &cmd, &mut ids);
    let mut queue: Vec<NodeId> = ids.iter().filter_map(|i| owner_of(doc, *i)).collect();
    let Ok(inv) = cmd.clone().apply(doc) else { return cmd };
    queue.extend(ids.iter().filter_map(|i| owner_of(doc, *i)));
    queue.sort();
    queue.dedup();
    let mut syncs = Vec::new();
    let mut invs = Vec::new();
    let mut rounds = 0;
    while let Some(o) = queue.pop() {
        rounds += 1;
        if rounds > 16 {
            break;
        }
        let s = sync_instances(doc, o);
        if is_noop(&s) {
            continue;
        }
        let mut touched = Vec::new();
        ids_of(doc, &s, &mut touched);
        let Ok(i) = s.clone().apply(doc) else { continue };
        invs.push(i);
        syncs.push(s);
        for t in touched {
            if let Some(o2) = owner_of(doc, t) {
                if o2 != o && !queue.contains(&o2) {
                    queue.push(o2);
                }
            }
        }
    }
    for i in invs.into_iter().rev() {
        let _ = i.apply(doc);
    }
    let _ = inv.apply(doc);
    if syncs.is_empty() {
        cmd
    } else {
        Command::Batch(std::iter::once(cmd).chain(syncs).collect())
    }
}

/// "Multi-edit variants" (component spec 01): repeats each edit of a layer inside a variant
/// on the layer at the same name path in every other variant of the set. A variant's own
/// position and name stay its own. Edits outside component sets are left alone.
pub fn multi_edit_updates(doc: &Document, before: &BTreeMap<NodeId, Node>, cmds: &mut Vec<Command>) {
    fn variant_and_path(doc: &Document, id: NodeId) -> Option<(NodeId, Vec<String>)> {
        let mut path = Vec::new();
        let mut cur = id;
        loop {
            let n = doc.get(cur)?;
            if set_of_variant(doc, cur).is_some() {
                path.reverse();
                return Some((cur, path));
            }
            path.push(n.name.clone());
            cur = n.parent?;
        }
    }
    fn find_path(doc: &Document, root: NodeId, path: &[String]) -> Option<NodeId> {
        let mut cur = root;
        for name in path {
            cur = *doc.get(cur)?.children.iter().find(|k| doc.get(**k).is_some_and(|n| n.name == *name))?;
        }
        Some(cur)
    }
    let edits: Vec<Node> = cmds
        .iter()
        .filter_map(|c| match c {
            Command::Update { node } => Some(node.as_ref().clone()),
            _ => None,
        })
        .collect();
    for after in edits {
        let Some(old) = before.get(&after.id) else { continue };
        if is_linked(&after) {
            continue;
        }
        let Some((variant, path)) = variant_and_path(doc, after.id) else { continue };
        let Some(set) = set_of_variant(doc, variant) else { continue };
        let mut fields = record_override(old, &after);
        if path.is_empty() {
            fields.remove(&OverrideField::Transform);
            fields.remove(&OverrideField::Name);
        }
        fields.remove(&OverrideField::MainComponent);
        if fields.is_empty() {
            continue;
        }
        for other in components_of(doc, set) {
            if other == variant {
                continue;
            }
            let Some(target) = find_path(doc, other, &path) else { continue };
            let Some(cur) = doc.get(target) else { continue };
            if std::mem::discriminant(&cur.kind) != std::mem::discriminant(&after.kind) {
                continue;
            }
            let pos = cmds.iter().position(|c| matches!(c, Command::Update { node } if node.id == target));
            let mut t = match pos {
                Some(i) => match &cmds[i] {
                    Command::Update { node } => node.as_ref().clone(),
                    _ => unreachable!(),
                },
                None => cur.clone(),
            };
            for f in &fields {
                copy_override_field(*f, &after, &mut t);
            }
            match pos {
                Some(i) => cmds[i] = Command::Update { node: Box::new(t) },
                None => cmds.push(Command::Update { node: Box::new(t) }),
            }
        }
    }
}
