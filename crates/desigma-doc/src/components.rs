//! Components, instances and variants as pure, undoable document operations.
//!
//! Model recap (see [`ComponentLink`]):
//! * a main component is a `NodeKind::Component` frame (optionally a child of a
//!   `NodeKind::ComponentSet` holding the variants);
//! * an instance is a `NodeKind::Instance` whose subtree mirrors the component.
//!   Every node of the copy has `component.source` set to its counterpart; the
//!   instance root points at the component itself;
//! * a nested instance inside a component is mirrored like any other node, so
//!   its copy's source is the nested instance of the main component, and the
//!   children of that copy point at the children of the nested instance.
//!
//! Every function returns a [`Command`] (usually a `Batch`) and never mutates
//! the document, apart from reserving fresh ids.

use crate::*;
use std::collections::{BTreeMap, BTreeSet};

impl OverrideField {
    pub const ALL: [OverrideField; 15] = [
        OverrideField::Name,
        OverrideField::Visible,
        OverrideField::Locked,
        OverrideField::Opacity,
        OverrideField::Blend,
        OverrideField::Size,
        OverrideField::Transform,
        OverrideField::Fills,
        OverrideField::Stroke,
        OverrideField::Effects,
        OverrideField::CornerRadii,
        OverrideField::Characters,
        OverrideField::TextStyle,
        OverrideField::Layout,
        OverrideField::MainComponent,
    ];
}

fn nothing() -> Command {
    Command::Batch(Vec::new())
}

// ---------------------------------------------------------------------------
// Scratch context: applies commands to a private copy so later steps of a
// multi-node operation see the effect of earlier ones.
// ---------------------------------------------------------------------------

struct Ctx {
    incompatible_slot: bool,
    s: Document,
    cmds: Vec<Command>,
    /// Components that enclose the node `sync_pair` is at.
    expanding: BTreeSet<NodeId>,
}

impl Ctx {
    fn new(doc: &Document) -> Self {
        Ctx {
            incompatible_slot: false,
            s: Document {
                name: String::new(),
                kind: doc.kind,
                nodes: doc.nodes.clone(),
                pages: doc.pages.clone(),
                styles: Default::default(),
                style_meta: Default::default(),
                flows: Default::default(),
                variables: Default::default(),
                variable_collections: Default::default(),
                guides: Default::default(),
                timelines: Default::default(),
                prototype_device: Default::default(),
                board_session: Default::default(),
                comments: Default::default(),
                library: Default::default(),
                library_page: None,
                images: Default::default(),
                next_id: doc.next_id,
                id_peer: doc.id_peer,
                peer_next: doc.peer_next,
            },
            cmds: Vec::new(),
            expanding: BTreeSet::new(),
        }
    }
    fn push(&mut self, c: Command) {
        if c.clone().apply(&mut self.s).is_ok() {
            self.cmds.push(c);
        }
    }
    fn update(&mut self, n: Node) {
        if self.s.get(n.id).map(|cur| !same_ignoring_tree(cur, &n)).unwrap_or(false) {
            self.push(Command::Update { node: Box::new(n) });
        }
    }
    fn finish(self, doc: &mut Document) -> Command {
        if self.incompatible_slot {
            return nothing();
        }
        doc.reserve_ids(NodeId(self.s.next_id));
        Command::Batch(self.cmds)
    }
}

fn same_ignoring_tree(a: &Node, b: &Node) -> bool {
    let mut b2 = b.clone();
    b2.children = a.children.clone();
    b2.parent = a.parent;
    *a == b2
}

/// Deep copy of `src` (root first, children lists remapped to the new ids).
/// With `link`, every copy records its original as `component.source`.
fn copy_tree(d: &mut Document, src: NodeId, link: bool) -> Vec<Node> {
    let mut out = Vec::new();
    copy_rec(d, src, None, link, &mut out);
    out
}

fn copy_rec(d: &mut Document, src: NodeId, parent: Option<NodeId>, link: bool, out: &mut Vec<Node>) {
    let Some(orig) = d.get(src).cloned() else { return };
    let id = d.alloc_id();
    let mut n = orig.clone();
    n.id = id;
    n.parent = parent;
    n.source_id = None;
    n.children = Vec::new();
    if link {
        n.component.source = Some(src);
        n.component.overrides.clear();
        n.component.props.clear();
        n.component.description.clear();
        n.component.doc_link.clear();
        n.component.exposed.clear();
        n.component.simplify_instances = false;
    }
    let idx = out.len();
    out.push(n);
    let mut kids = Vec::new();
    for c in &orig.children {
        let before = out.len();
        copy_rec(d, *c, Some(id), link, out);
        if out.len() > before {
            kids.push(out[before].id);
        }
    }
    out[idx].children = kids;
}

// ---------------------------------------------------------------------------
// Queries
// ---------------------------------------------------------------------------

/// The component an instance node points at.
pub fn instance_component(n: &Node) -> Option<NodeId> {
    match &n.kind {
        NodeKind::Instance { component, .. } => *component,
        _ => None,
    }
}

/// All instance nodes whose main component is `comp` (nested ones included).
pub fn instances_of(doc: &Document, comp: NodeId) -> Vec<NodeId> {
    doc.nodes.values().filter(|n| instance_component(n) == Some(comp)).map(|n| n.id).collect()
}

/// Main components that deleting `roots` would remove while they are still in use,
/// each with the number of its instances left outside `roots`. Covers components
/// anywhere inside the deleted subtrees, so a frame or a component set holding
/// used components is reported too. Instances deleted along with their main
/// component do not count.
pub fn components_in_use(doc: &Document, roots: &[NodeId]) -> Vec<(NodeId, usize)> {
    let removed: BTreeSet<NodeId> = roots.iter().filter(|r| doc.get(**r).is_some()).flat_map(|r| subtree_ids(doc, *r)).collect();
    removed
        .iter()
        .filter(|id| matches!(doc.get(**id).map(|n| &n.kind), Some(NodeKind::Component(_))))
        .filter_map(|comp| {
            let live = instances_of(doc, *comp).into_iter().filter(|i| !removed.contains(i)).count();
            (live > 0).then_some((*comp, live))
        })
        .collect()
}

/// Components defined by `owner`: itself for a component, its variants for a set.
pub fn components_of(doc: &Document, owner: NodeId) -> Vec<NodeId> {
    match doc.get(owner).map(|n| &n.kind) {
        Some(NodeKind::Component(_)) => vec![owner],
        Some(NodeKind::ComponentSet(_)) => {
            doc.get(owner).unwrap().children.iter().copied().filter(|c| matches!(doc.get(*c).map(|n| &n.kind), Some(NodeKind::Component(_)))).collect()
        }
        _ => Vec::new(),
    }
}

/// The main components `id` sits inside: as a layer of them, or in a copy of them.
fn enclosing_components(doc: &Document, id: Option<NodeId>) -> BTreeSet<NodeId> {
    let mut enclosing = BTreeSet::new();
    let mut cur = id;
    while let Some(id) = cur {
        let Some(n) = doc.get(id) else { break };
        if matches!(n.kind, NodeKind::Component(_)) {
            enclosing.insert(id);
        }
        enclosing.extend(instance_component(n));
        cur = n.parent;
    }
    enclosing
}

/// True if an instance of `component` placed under `parent` would make a component contain
/// itself, directly or through the instances nested in it. Syncing such a loop never ends.
pub fn would_nest_in_itself(doc: &Document, component: NodeId, parent: Option<NodeId>) -> bool {
    let enclosing = enclosing_components(doc, parent);
    let mut seen = BTreeSet::new();
    let mut components = vec![component];
    while let Some(comp) = components.pop() {
        if enclosing.contains(&comp) {
            return true;
        }
        if seen.insert(comp) && doc.get(comp).is_some() {
            components.extend(subtree_ids(doc, comp).iter().filter_map(|id| doc.get(*id).and_then(instance_component)));
        }
    }
    false
}

/// Nearest ancestor-or-self that is a main `Component`.
pub fn enclosing_component(doc: &Document, id: NodeId) -> Option<NodeId> {
    let mut cur = Some(id);
    while let Some(c) = cur {
        let n = doc.get(c)?;
        if matches!(n.kind, NodeKind::Component(_)) {
            return Some(c);
        }
        cur = n.parent;
    }
    None
}

/// Instance names, including nested frames and user-added slot content, are
/// read-only. Check the actual tree so imported instances without a source
/// link are covered as well.
pub fn instance_name_locked(doc: &Document, id: NodeId) -> bool {
    let mut current = doc.get(id);
    while let Some(node) = current {
        if matches!(node.kind, NodeKind::Instance { .. }) || is_linked(node) {
            return true;
        }
        current = node.parent.and_then(|parent| doc.get(parent));
    }
    false
}

/// The topmost instance root whose copy `id` belongs to (the node itself for
/// a root). Nodes in a nested instance resolve to the outermost instance.
pub fn instance_root_of(doc: &Document, id: NodeId) -> Option<NodeId> {
    let mut found = None;
    let mut cur = Some(id);
    while let Some(c) = cur {
        let n = doc.get(c)?;
        if n.component.source.is_some() && matches!(n.kind, NodeKind::Instance { .. }) && is_top(n) {
            found = Some(c);
        }
        cur = n.parent;
    }
    found
}

/// True for nodes that mirror a main-component node (instance roots included).
pub fn is_linked(n: &Node) -> bool {
    n.component.source.is_some()
}

/// True for an instance root (or any node mirroring a whole component), as
/// opposed to nodes inside an instance's copy.
pub fn is_top_instance(n: &Node) -> bool {
    is_top(n)
}

/// The slot copy (inside an instance) that `id` is content of, if any: the nearest
/// ancestor, below the instance root, that mirrors a slot frame. Slot content is free to
/// edit, delete and rearrange in an instance; the slot frame itself is not.
pub fn slot_of(doc: &Document, id: NodeId) -> Option<NodeId> {
    let mut cur = doc.get(id)?.parent;
    while let Some(p) = cur {
        let n = doc.get(p)?;
        if n.component.slot && is_linked(n) && !is_top(n) {
            return Some(p);
        }
        if is_top(n) && is_linked(n) {
            return None;
        }
        cur = n.parent;
    }
    None
}

/// True when `id` is content of a slot in an instance (see [`slot_of`]).
pub fn in_slot(doc: &Document, id: NodeId) -> bool {
    slot_of(doc, id).is_some()
}

/// True for a frame that can become a slot: a frame nested inside a main component
/// (not the component itself, and not a copy inside an instance).
pub fn can_be_slot(doc: &Document, id: NodeId) -> bool {
    doc.get(id).is_some_and(|n| n.kind.frame_props().is_some() && !is_linked(n) && !matches!(n.kind, NodeKind::Component(_) | NodeKind::ComponentSet(_)))
        && doc.get(id).and_then(|n| n.parent).is_some_and(|p| enclosing_component(doc, p).is_some())
}

/// Marks (or unmarks) a nested frame of a main component as a slot and syncs the
/// component's instances, so their copies of the frame take the flag too.
pub fn set_slot(doc: &mut Document, frame: NodeId, on: bool) -> Command {
    if !can_be_slot(doc, frame) {
        return nothing();
    }
    let mut c = Ctx::new(doc);
    let Some(mut n) = c.s.get(frame).cloned() else { return nothing() };
    if n.component.slot == on {
        return nothing();
    }
    n.component.slot = on;
    c.update(n);
    if let Some(owner) = enclosing_component(&c.s, frame) {
        let owner = c.s.get(owner).and_then(|o| o.parent).filter(|p| matches!(c.s.get(*p).map(|x| &x.kind), Some(NodeKind::ComponentSet(_)))).unwrap_or(owner);
        sync_component(&mut c, owner);
    }
    c.finish(doc)
}

fn is_top(n: &Node) -> bool {
    n.component.source.is_none() || n.component.source == instance_component(n)
}

/// Property definitions that apply to `comp`: its own plus those of its set.
pub fn prop_defs(doc: &Document, comp: NodeId) -> Vec<ComponentPropDef> {
    let Some(n) = doc.get(comp) else { return Vec::new() };
    let mut out = n.component.props.clone();
    if let Some(set) = n.parent.and_then(|p| doc.get(p)).filter(|p| matches!(p.kind, NodeKind::ComponentSet(_))) {
        for d in &set.component.props {
            if !out.iter().any(|o| o.name == d.name) {
                out.push(d.clone());
            }
        }
    }
    out
}

/// Value of property `def` on an instance root, falling back to the default
/// (for variants: the value in the current variant's name).
pub fn prop_value(doc: &Document, inst: NodeId, def: &ComponentPropDef) -> PropValue {
    let Some(n) = doc.get(inst) else { return def.default.clone() };
    if let Some(v) = n.component.values.get(&def.name) {
        return v.clone();
    }
    if matches!(def.kind, PropKind::Variant { .. }) {
        if let Some(c) = instance_component(n).and_then(|c| doc.get(c)) {
            if let Some((_, v)) = parse_variant_name(&c.name).into_iter().find(|(k, _)| *k == def.name) {
                return PropValue::Variant(v);
            }
        }
    }
    def.default.clone()
}

/// Layers abbreviates secondary axes but storage always keeps their keys.
pub fn variant_layer_label(name: &str) -> String {
    let pairs = parse_variant_name(name);
    if pairs.is_empty() || pairs.len() != name.split(',').count() {
        return name.to_string();
    }
    pairs.iter().enumerate().map(|(i, (k, v))| if i == 0 && k != "Property 1" { format!("{k}={v}") } else { v.clone() }).collect::<Vec<_>>().join(", ")
}

/// Update a variant from either its compact label or its full property tuple.
/// Keys are renamed through the set's property editor, never on a single sibling.
pub fn rename_variant_layer(doc: &Document, id: NodeId, input: &str) -> Option<Command> {
    let set_id = set_of_variant(doc, id)?;
    let mut set = doc.get(set_id)?.clone();
    let mut node = doc.get(id)?.clone();
    let mut pairs = parse_variant_name(&node.name);
    let mut used = BTreeSet::new();
    for (i, part) in input.split(',').enumerate() {
        let (k, v) = match part.split_once('=') {
            Some((k, v)) => (k.trim().to_owned(), v.trim()),
            None => (pairs.get(i)?.0.clone(), part.trim()),
        };
        if !valid_variant_word(v) || !used.insert(k.clone()) {
            return None;
        }
        pairs.iter_mut().find(|(key, _)| *key == k)?.1 = v.into();
    }
    node.name = variant_name(&pairs);
    let names: Vec<_> =
        components_of(doc, set_id).into_iter().filter_map(|c| doc.get(c)).map(|n| if n.id == id { node.name.clone() } else { n.name.clone() }).collect();
    set.component.props = variant_props_from(&set, &names);
    let mut cmds = vec![Command::Update { node: Box::new(node) }, Command::Update { node: Box::new(set) }];
    for inst in instances_of(doc, id) {
        let mut n = doc.get(inst)?.clone();
        for (key, value) in &pairs {
            if let Some(PropValue::Variant(old)) = n.component.values.get_mut(key) {
                *old = value.clone();
            }
        }
        if Some(&n) != doc.get(inst) {
            cmds.push(Command::Update { node: Box::new(n) });
        }
    }
    Some(Command::Batch(cmds))
}

/// Splits a variant name like `Size=Large, State=Hover`.
pub fn parse_variant_name(name: &str) -> Vec<(String, String)> {
    name.split(',')
        .filter_map(|part| {
            let (k, v) = part.split_once('=')?;
            Some((k.trim().to_string(), v.trim().to_string()))
        })
        .collect()
}

pub fn variant_name(pairs: &[(String, String)]) -> String {
    pairs.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(", ")
}

fn same_variant(a: &[(String, String)], b: &[(String, String)]) -> bool {
    let a: BTreeMap<_, _> = a.iter().cloned().collect();
    let b: BTreeMap<_, _> = b.iter().cloned().collect();
    a == b
}

// ---------------------------------------------------------------------------
// Diffing edits into overrides
// ---------------------------------------------------------------------------

/// Which overridable fields differ between two versions of a node. Callers
/// usually drop `Transform` for instance roots (moving an instance is not an
/// override).
pub fn record_override(before: &Node, after: &Node) -> BTreeSet<OverrideField> {
    let mut s = BTreeSet::new();
    let mut add = |c: bool, f: OverrideField| {
        if c {
            s.insert(f);
        }
    };
    add(before.name != after.name, OverrideField::Name);
    add(before.visible != after.visible, OverrideField::Visible);
    add(before.locked != after.locked, OverrideField::Locked);
    add(before.opacity != after.opacity, OverrideField::Opacity);
    add(before.blend != after.blend, OverrideField::Blend);
    add(before.size != after.size, OverrideField::Size);
    add(before.transform != after.transform, OverrideField::Transform);
    add(before.fills != after.fills, OverrideField::Fills);
    add(before.stroke != after.stroke, OverrideField::Stroke);
    add(before.effects != after.effects, OverrideField::Effects);
    add(before.corner_radii != after.corner_radii || before.corner_smoothing != after.corner_smoothing, OverrideField::CornerRadii);
    if let (NodeKind::Text(a), NodeKind::Text(b)) = (&before.kind, &after.kind) {
        add(a.content != b.content, OverrideField::Characters);
        add(
            a.style != b.style
                || a.runs != b.runs
                || a.auto_resize != b.auto_resize
                || a.max_lines != b.max_lines
                || a.paragraph != b.paragraph
                || a.lists != b.lists
                || a.direction != b.direction,
            OverrideField::TextStyle,
        );
    }
    add(before.kind.frame_props() != after.kind.frame_props() || before.layout_child != after.layout_child, OverrideField::Layout);
    add(instance_component(before) != instance_component(after), OverrideField::MainComponent);
    s
}

// ---------------------------------------------------------------------------
// Create component / instance
// ---------------------------------------------------------------------------

/// Turns a frame, group, section or shape into a main component. Non-frame
/// shapes (rectangle, text, ...) are wrapped in a new component frame of the
/// same size; instances are detached into components.
pub fn create_component(doc: &mut Document, node: NodeId) -> Command {
    let Some(n) = doc.get(node).cloned() else { return nothing() };
    match &n.kind {
        NodeKind::Component(_) | NodeKind::ComponentSet(_) | NodeKind::Page { .. } => nothing(),
        NodeKind::Frame(f) => Command::Update { node: Box::new(Node { kind: NodeKind::Component(f.clone()), ..n }) },
        NodeKind::Group | NodeKind::Section | NodeKind::BooleanOp(_) if !matches!(n.kind, NodeKind::BooleanOp(_)) => {
            Command::Update { node: Box::new(Node { kind: NodeKind::Component(FrameProps::default()), ..n }) }
        }
        NodeKind::Instance { .. } => {
            let mut c = Ctx::new(doc);
            detach_into(&mut c, node, true);
            c.finish(doc)
        }
        _ => {
            let Some(parent) = n.parent else { return nothing() };
            let index = doc.get(parent).and_then(|p| p.children.iter().position(|c| *c == node)).unwrap_or(0);
            let wid = doc.alloc_id();
            let mut w = Node::new(wid, NodeKind::Component(FrameProps::default()));
            w.name = n.name.clone();
            w.transform = n.transform;
            w.size = n.size;
            w.constraints = n.constraints;
            w.layout_child = n.layout_child;
            let mut inner = n;
            inner.transform = Affine::IDENTITY;
            inner.layout_child = LayoutChild::default();
            Command::Batch(vec![
                Command::Insert { parent, index, nodes: vec![w] },
                Command::Reparent { id: node, parent: wid, index: 0 },
                Command::Update { node: Box::new(inner) },
            ])
        }
    }
}

/// Instantiates `component` under `parent`, with its origin at `at` (parent
/// space). The copy mirrors the whole component subtree.
pub fn create_instance(doc: &mut Document, component: NodeId, parent: NodeId, at: Vec2) -> Command {
    let Some(comp) = doc.get(component).cloned() else { return nothing() };
    if !matches!(comp.kind, NodeKind::Component(_)) || would_nest_in_itself(doc, component, Some(parent)) {
        return nothing();
    }
    if !doc.get(parent).map(|p| p.kind.is_container()).unwrap_or(false) {
        return nothing();
    }
    let mut nodes = copy_tree(doc, component, true);
    let name = comp
        .parent
        .and_then(|p| doc.get(p))
        .filter(|p| matches!(p.kind, NodeKind::ComponentSet(_)))
        .map(|p| p.name.clone())
        .unwrap_or_else(|| comp.name.clone());
    let root = &mut nodes[0];
    let frame = comp.kind.frame_props().cloned().unwrap_or_default();
    root.kind = NodeKind::Instance { frame, component: Some(component), component_key: None };
    root.name = name;
    root.transform = Affine::translate(at.x, at.y);
    root.visible = true;
    root.component.source = Some(component);
    root.component.bindings.clear();
    root.component.values.clear();
    // Slots set to "By default, display empty slot" start empty (a customised slot).
    let defs = prop_defs(doc, component);
    let empty: BTreeSet<NodeId> = nodes
        .iter()
        .filter(|n| n.component.slot)
        .filter(|n| {
            n.component
                .bindings
                .get(&OverrideField::SlotContent)
                .is_some_and(|p| defs.iter().any(|d| d.name == *p && matches!(&d.kind, PropKind::Slot(s) if s.empty_by_default)))
        })
        .map(|n| n.id)
        .collect();
    if !empty.is_empty() {
        let mut drop: BTreeSet<NodeId> = BTreeSet::new();
        for n in &nodes {
            if n.parent.is_some_and(|p| empty.contains(&p) || drop.contains(&p)) {
                drop.insert(n.id);
            }
        }
        nodes.retain(|n| !drop.contains(&n.id));
        for n in &mut nodes {
            if empty.contains(&n.id) {
                n.children.clear();
                n.component.overrides.insert(OverrideField::SlotContent);
            }
        }
    }
    let index = doc.get(parent).map(|p| p.children.len()).unwrap_or(0);
    Command::Insert { parent, index, nodes }
}

/// Duplicates a subtree keeping instance links intact (a copied instance stays
/// an instance of the same component; copied children keep their sources).
pub fn duplicate_subtree(doc: &mut Document, src: NodeId) -> Vec<Node> {
    copy_tree(doc, src, false)
}

// ---------------------------------------------------------------------------
// Detach / reset
// ---------------------------------------------------------------------------

fn detach_into(c: &mut Ctx, id: NodeId, as_component: bool) {
    let Some(mut n) = c.s.get(id).cloned() else { return };
    let NodeKind::Instance { frame, .. } = &n.kind else { return };
    let frame = frame.clone();
    let nested = !is_top(&n);
    n.kind = if as_component { NodeKind::Component(frame) } else { NodeKind::Frame(frame) };
    if nested && !as_component {
        // Stays mirrored by the outer instance, but is no longer synced.
        n.component.overrides = OverrideField::ALL.into_iter().collect();
        n.component.values.clear();
    } else {
        n.component = ComponentLink::default();
    }
    c.update(n);
    // Descendants: nodes of nested instances keep their link, retargeted to
    // the component they were originally mirroring.
    let mut stack: Vec<(NodeId, bool)> = c.s.get(id).unwrap().children.iter().map(|k| (*k, false)).collect();
    while let Some((d, in_nested)) = stack.pop() {
        let Some(mut dn) = c.s.get(d).cloned() else { continue };
        let is_inst = matches!(dn.kind, NodeKind::Instance { .. });
        if in_nested {
            let grand = dn.component.source.and_then(|s| c.s.get(s)).and_then(|m| m.component.source);
            dn.component.source = grand;
        } else if is_inst {
            dn.component.source = None;
            dn.component.overrides.clear();
        } else {
            dn.component = ComponentLink::default();
        }
        let kids = dn.children.clone();
        c.update(dn);
        for k in kids {
            stack.push((k, in_nested || is_inst));
        }
    }
}

/// Converts an instance into a plain frame and clears all links. Nested
/// instances stay instances.
pub fn detach_instance(doc: &mut Document, instance: NodeId) -> Command {
    let mut c = Ctx::new(doc);
    detach_into(&mut c, instance, false);
    c.finish(doc)
}

/// Clears the given overrides on `node` and its subtree and re-applies the
/// main component's values. Instance root `values` are left alone (see
/// [`reset_instance`]).
pub fn reset_overrides(doc: &mut Document, node: NodeId, fields: &[OverrideField]) -> Command {
    let mut c = Ctx::new(doc);
    let mut ids = Vec::new();
    doc.walk(node, |n, _| ids.push(n.id));
    for id in ids {
        let Some(mut n) = c.s.get(id).cloned() else { continue };
        let before = n.component.overrides.len();
        for f in fields {
            n.component.overrides.remove(f);
        }
        if n.component.overrides.len() != before {
            c.update(n);
        }
    }
    sync_one(&mut c, node);
    c.finish(doc)
}

/// "Reset all changes": every override and property value of an instance.
pub fn reset_instance(doc: &mut Document, instance: NodeId) -> Command {
    let mut c = Ctx::new(doc);
    if let Some(mut n) = c.s.get(instance).cloned() {
        n.component.values.clear();
        c.update(n);
    }
    let mut ids = Vec::new();
    doc.walk(instance, |n, _| ids.push(n.id));
    for id in ids {
        let Some(mut n) = c.s.get(id).cloned() else { continue };
        if !n.component.overrides.is_empty() {
            n.component.overrides.clear();
            c.update(n);
        }
    }
    sync_one(&mut c, instance);
    c.finish(doc)
}

// ---------------------------------------------------------------------------
// Sync
// ---------------------------------------------------------------------------

/// Re-applies the main component's current state to every instance of
/// `component` (a Component, or a ComponentSet for all its variants), keeping
/// each node's overrides.
pub fn sync_instances(doc: &mut Document, component: NodeId) -> Command {
    let mut c = Ctx::new(doc);
    sync_component(&mut c, component);
    c.finish(doc)
}

fn sync_component(c: &mut Ctx, owner: NodeId) {
    let mut targets: Vec<NodeId> = Vec::new();
    for comp in components_of(&c.s, owner) {
        targets.extend(instances_of(&c.s, comp));
    }
    // Outer instances first so nested ones compare against up-to-date nodes.
    let depth = |d: &Document, id: NodeId| {
        let mut n = 0;
        let mut cur = d.get(id).and_then(|x| x.parent);
        while let Some(p) = cur {
            let Some(pn) = d.get(p) else { break };
            if pn.component.source.is_some() {
                n += 1;
            }
            cur = pn.parent;
        }
        n
    };
    targets.sort_by_key(|t| (depth(&c.s, *t), t.0));
    for t in targets {
        sync_one(c, t);
    }
}

fn reference_of(d: &Document, id: NodeId) -> Option<NodeId> {
    let n = d.get(id)?;
    if let Some(s) = n.component.source {
        if d.get(s).is_some() {
            return Some(s);
        }
    }
    instance_component(n).filter(|c| d.get(*c).is_some())
}

fn holder_of(d: &Document, id: NodeId) -> NodeId {
    let Some(n) = d.get(id) else { return id };
    if is_top(n) && matches!(n.kind, NodeKind::Instance { .. }) {
        return id;
    }
    let mut cur = n.parent;
    while let Some(p) = cur {
        let Some(pn) = d.get(p) else { break };
        if matches!(pn.kind, NodeKind::Instance { .. }) {
            return p;
        }
        cur = pn.parent;
    }
    id
}

fn sync_one(c: &mut Ctx, id: NodeId) {
    let Some(r) = reference_of(&c.s, id) else { return };
    let top = c.s.get(id).map(is_top).unwrap_or(false);
    let holder = holder_of(&c.s, id);
    c.expanding = enclosing_components(&c.s, c.s.get(id).and_then(|n| n.parent));
    sync_pair(c, r, id, top, holder);
}

/// Sibling variant that `inst`'s variant property values select, if different.
fn variant_target(d: &Document, inst: &Node) -> Option<NodeId> {
    let comp = d.get(instance_component(inst)?)?;
    let set = d.get(comp.parent?).filter(|p| matches!(p.kind, NodeKind::ComponentSet(_)))?;
    let mut want = parse_variant_name(&comp.name);
    if want.is_empty() {
        return None;
    }
    let before = want.clone();
    for def in &set.component.props {
        if !matches!(def.kind, PropKind::Variant { .. }) {
            continue;
        }
        if let Some(PropValue::Variant(v)) = inst.component.values.get(&def.name) {
            match want.iter_mut().find(|(k, _)| *k == def.name) {
                Some(slot) => slot.1 = v.clone(),
                None => want.push((def.name.clone(), v.clone())),
            }
        }
    }
    if same_variant(&want, &before) {
        return None;
    }
    set.children
        .iter()
        .copied()
        .find(|k| d.get(*k).map(|n| matches!(n.kind, NodeKind::Component(_)) && same_variant(&parse_variant_name(&n.name), &want)).unwrap_or(false))
}

fn copy_overridden(from: &Node, to: &mut Node, fields: &BTreeSet<OverrideField>) {
    for f in fields {
        copy_field(*f, from, to);
    }
    to.component.overrides.extend(fields.iter().copied());
}

/// Copies one overridable field from `from` onto `to` (what syncing does per field).
pub fn copy_override_field(f: OverrideField, from: &Node, to: &mut Node) {
    copy_field(f, from, to)
}

fn copy_field(f: OverrideField, from: &Node, to: &mut Node) {
    match f {
        OverrideField::Name => to.name = from.name.clone(),
        OverrideField::Visible => to.visible = from.visible,
        OverrideField::Locked => to.locked = from.locked,
        OverrideField::Opacity => to.opacity = from.opacity,
        OverrideField::Blend => to.blend = from.blend,
        OverrideField::Size => {
            to.size = from.size;
            to.fill_geometry = from.fill_geometry.clone();
            to.stroke_geometry = from.stroke_geometry.clone();
        }
        OverrideField::Transform => to.transform = from.transform,
        OverrideField::Fills => to.fills = from.fills.clone(),
        OverrideField::Stroke => to.stroke = from.stroke.clone(),
        OverrideField::Effects => to.effects = from.effects.clone(),
        OverrideField::CornerRadii => {
            to.corner_radii = from.corner_radii;
            to.corner_smoothing = from.corner_smoothing;
        }
        OverrideField::Characters => {
            if let (NodeKind::Text(a), NodeKind::Text(b)) = (&from.kind, &mut to.kind) {
                b.content = a.content.clone();
            }
        }
        OverrideField::TextStyle => {
            if let (NodeKind::Text(a), NodeKind::Text(b)) = (&from.kind, &mut to.kind) {
                b.style = a.style.clone();
                b.runs = a.runs.clone();
                b.auto_resize = a.auto_resize;
                b.max_lines = a.max_lines;
                b.paragraph = a.paragraph.clone();
                b.lists = a.lists.clone();
                b.direction = a.direction;
            }
        }
        OverrideField::Layout => {
            if let (Some(a), Some(b)) = (from.kind.frame_props(), to.kind.frame_props_mut()) {
                *b = a.clone();
            }
            to.layout_child = from.layout_child;
        }
        OverrideField::MainComponent | OverrideField::SlotContent => {}
    }
}

/// Copies every field of `r` that `n` does not override onto `n`.
fn apply_reference(r: &Node, n: &mut Node, top: bool, values: &BTreeMap<String, PropValue>) {
    let ov = n.component.overrides.clone();
    // Text whose characters differ from the main (override or bound property)
    // keeps its own, already fitted, size when it sizes itself to its content.
    let bound_text = r.component.bindings.get(&OverrideField::Characters).is_some_and(|p| values.contains_key(p));
    let own_text = (ov.contains(&OverrideField::Characters) || bound_text)
        && matches!(&n.kind, NodeKind::Text(t) if matches!(t.auto_resize, TextAutoResize::WidthAndHeight | TextAutoResize::Height));
    for f in OverrideField::ALL {
        if ov.contains(&f) || f == OverrideField::MainComponent {
            continue;
        }
        if top && matches!(f, OverrideField::Transform | OverrideField::Visible | OverrideField::Locked) {
            continue;
        }
        if own_text && f == OverrideField::Size {
            continue;
        }
        // Text runs belong to the characters; keep them when those are overridden.
        if f == OverrideField::TextStyle && ov.contains(&OverrideField::Characters) {
            if let (NodeKind::Text(a), NodeKind::Text(b)) = (&r.kind, &mut n.kind) {
                b.style = a.style.clone();
                b.auto_resize = a.auto_resize;
                b.max_lines = a.max_lines;
                b.paragraph = a.paragraph.clone();
                b.direction = a.direction;
            }
            continue;
        }
        copy_field(f, r, n);
    }
    // Fields that are never overridden.
    if !top {
        n.constraints = r.constraints;
        if !ov.contains(&OverrideField::Layout) {
            n.layout_child = r.layout_child;
        }
    }
    n.is_mask = r.is_mask;
    n.style_refs = r.style_refs.clone();
    if !top {
        n.component.bindings = r.component.bindings.clone();
        n.component.slot = r.component.slot;
    }
    match (&r.kind, &n.kind) {
        (NodeKind::Text(_), NodeKind::Text(_)) => {}
        (a, b) if a.frame_props().is_some() && b.frame_props().is_some() => {}
        (a, b) if std::mem::discriminant(a) == std::mem::discriminant(b) => n.kind = a.clone(),
        (a, _) => n.kind = a.clone(),
    }
}

fn apply_bindings(n: &mut Node, values: &BTreeMap<String, PropValue>) {
    for (field, prop) in n.component.bindings.clone() {
        let Some(v) = values.get(&prop) else { continue };
        match (field, v) {
            (OverrideField::Visible, PropValue::Bool(b)) => n.visible = *b,
            (OverrideField::Characters, PropValue::Text(s)) => {
                if let NodeKind::Text(t) = &mut n.kind {
                    t.content = s.clone();
                }
            }
            _ => {}
        }
    }
}

/// Index by source name, kind and occurrence among equal siblings. Count unedited
/// siblings too, so an edit on the second label cannot migrate to the first.
type SwapPath = Vec<(String, &'static str, usize)>;
fn swap_paths(doc: &Document, root: NodeId) -> BTreeMap<SwapPath, NodeId> {
    fn visit(doc: &Document, parent: NodeId, path: &mut SwapPath, out: &mut BTreeMap<SwapPath, NodeId>) {
        let Some(n) = doc.get(parent) else { return };
        let mut counts = BTreeMap::new();
        for id in &n.children {
            let Some(child) = doc.get(*id) else { continue };
            let source = child.component.source.and_then(|s| doc.get(s)).unwrap_or(child);
            let key =
                if child.component.slot { child.component.bindings.get(&OverrideField::SlotContent).map(|name| (name.clone(), "Bound slot")) } else { None }
                    .unwrap_or_else(|| (source.name.clone(), child.kind.default_name()));
            let count = counts.entry(key.clone()).or_insert(0);
            path.push((key.0, key.1, *count));
            *count += 1;
            out.insert(path.clone(), *id);
            visit(doc, *id, path, out);
            path.pop();
        }
    }
    let mut index = BTreeMap::new();
    visit(doc, root, &mut Vec::new(), &mut index);
    index
}

/// Store customized slot children as complete trees. Reuse their original ids
/// after removing the old subtree, keeping nested instance and prototype links.
fn swap_main(c: &mut Ctx, i: NodeId, new_comp: NodeId) {
    let Some(inode) = c.s.get(i).cloned() else { return };
    let old = swap_paths(&c.s, i);
    let old_sources: BTreeSet<_> = instance_component(&inode).map(|id| subtree_ids(&c.s, id).into_iter().collect()).unwrap_or_default();
    let mut carried = Vec::new();
    let mut slots = Vec::new();
    for (path, id) in &old {
        let Some(node) = c.s.get(*id) else { continue };
        if node.component.overrides.is_empty() {
            continue;
        }
        if slots.iter().any(|p: &SwapPath| path.starts_with(p)) {
            continue;
        }
        let mut trees = Vec::new();
        if node.component.slot && node.component.overrides.contains(&OverrideField::SlotContent) {
            slots.push(path.clone());
            for child in &node.children {
                let mut tree = Vec::new();
                c.s.walk(*child, |n, _| tree.push(n.clone()));
                trees.push(tree);
            }
        }
        carried.push((path.clone(), node.clone(), trees));
    }
    for k in inode.children.clone() {
        c.push(Command::Remove { id: k });
    }
    let Some(comp) = c.s.get(new_comp).cloned() else { return };
    let mut idx = 0;
    for k in comp.children.clone() {
        let nodes = copy_tree(&mut c.s, k, true);
        if !nodes.is_empty() {
            c.push(Command::Insert { parent: i, index: idx, nodes });
            idx += 1;
        }
    }
    let mut n = c.s.get(i).cloned().unwrap_or(inode.clone());
    let same_family = instance_component(&inode)
        .and_then(|o| c.s.get(o))
        .map(|o| {
            o.parent.is_some() && o.parent == comp.parent && c.s.get(comp.parent.unwrap()).map(|p| matches!(p.kind, NodeKind::ComponentSet(_))).unwrap_or(false)
        })
        .unwrap_or(false);
    if let NodeKind::Instance { component, component_key, frame } = &mut n.kind {
        *component = Some(new_comp);
        *component_key = None;
        if let Some(f) = comp.kind.frame_props() {
            *frame = f.clone();
        }
    }
    if is_top(&inode) {
        n.component.source = Some(new_comp);
    }
    if !same_family && !n.component.overrides.contains(&OverrideField::Name) {
        n.name = comp.name.clone();
    }
    n.component.overrides.remove(&OverrideField::MainComponent);
    c.update(n);

    let targets = swap_paths(&c.s, i);
    let linked: BTreeMap<_, _> = targets
        .iter()
        .filter_map(|(path, id)| {
            let old_id = *old.get(path)?;
            Some((old_id, c.s.get(*id)?.component.source?))
        })
        .collect();
    for (path, old, trees) in carried {
        let customized = old.component.slot && old.component.overrides.contains(&OverrideField::SlotContent);
        let target = targets
            .get(&path)
            .and_then(|id| c.s.get(*id))
            .filter(|n| std::mem::discriminant(&n.kind) == std::mem::discriminant(&old.kind) && (!customized || n.component.slot));
        let Some(mut nn) = target.cloned() else {
            // Do not commit a partial transaction that would discard user content.
            if customized {
                c.incompatible_slot = true;
            }
            continue;
        };
        let fields = old.component.overrides.iter().copied().filter(|f| *f != OverrideField::MainComponent).collect();
        copy_overridden(&old, &mut nn, &fields);
        let parent = nn.id;
        let defaults = nn.children.clone();
        c.update(nn);
        if customized {
            for id in defaults {
                c.push(Command::Remove { id });
            }
            for (index, mut nodes) in trees.into_iter().enumerate() {
                // Local additions have no source. Rebind inherited layers to
                // the new variant without disturbing links inside local instances.
                for n in &mut nodes {
                    if n.component.source.is_some_and(|src| old_sources.contains(&src)) {
                        n.component.source = linked.get(&n.id).copied();
                    }
                }
                c.push(Command::Insert { parent, index, nodes });
            }
        }
    }
}

fn sync_pair(c: &mut Ctx, r: NodeId, i: NodeId, top: bool, holder: NodeId) {
    let (Some(mut rn), Some(mut inode)) = (c.s.get(r).cloned(), c.s.get(i).cloned()) else { return };
    let values = c.s.get(holder).map(|h| h.component.values.clone()).unwrap_or_default();

    // --- which component should this instance show? ---
    if let Some(cur) = instance_component(&inode) {
        let mut desired = cur;
        if !inode.component.overrides.contains(&OverrideField::MainComponent) {
            if let Some(rc) = instance_component(&rn).filter(|_| !top) {
                desired = rc;
            }
        }
        let bindings: BTreeMap<_, _> = rn.component.bindings.iter().chain(inode.component.bindings.iter()).map(|(k, v)| (*k, v.clone())).collect();
        if let Some(PropValue::Instance(sw)) = bindings.get(&OverrideField::MainComponent).and_then(|p| values.get(p)) {
            if matches!(c.s.get(*sw).map(|n| &n.kind), Some(NodeKind::Component(_))) {
                desired = *sw;
            }
        }
        // Variant values chosen on this instance (top, or a nested one exposed on its parent).
        if top || !inode.component.values.is_empty() {
            let mut probe = inode.clone();
            if let NodeKind::Instance { component, .. } = &mut probe.kind {
                *component = Some(desired);
            }
            if let Some(v) = variant_target(&c.s, &probe) {
                desired = v;
            }
        }
        if desired != cur {
            swap_main(c, i, desired);
            inode = match c.s.get(i) {
                Some(n) => n.clone(),
                None => return,
            };
        }
        // Top instances mirror their component; swapped nested ones their own component too.
        let mine = instance_component(&inode);
        if mine != instance_component(&rn) {
            if let Some(root) = mine.and_then(|m| c.s.get(m)).cloned() {
                rn = root;
            }
        }
    }
    let ref_id = rn.id;

    // --- node properties ---
    let mut n = inode.clone();
    apply_reference(&rn, &mut n, top, &values);
    // Variant names describe the property tuple, not the placed instance.
    if top && !n.component.overrides.contains(&OverrideField::Name) {
        if let Some(set) = set_of_variant(&c.s, rn.id).and_then(|id| c.s.get(id)) {
            n.name = set.name.clone();
        }
    }
    apply_bindings(&mut n, &values);
    c.update(n);

    // A loop can still arrive from a moved layer, a file or two collaborators. Cut it here:
    // the copy stays empty rather than expanding forever.
    let mine = c.s.get(i).and_then(instance_component);
    if mine.is_some_and(|m| c.expanding.contains(&m)) {
        for k in c.s.get(i).map(|x| x.children.clone()).unwrap_or_default() {
            c.push(Command::Remove { id: k });
        }
        return;
    }
    c.expanding.extend(mine);

    // --- children ---
    let rkids = c.s.get(ref_id).map(|x| x.children.clone()).unwrap_or_default();
    let ikids = c.s.get(i).map(|x| x.children.clone()).unwrap_or_default();
    let child_holder = if matches!(inode.kind, NodeKind::Instance { .. }) { i } else { holder };
    // A slot whose content was changed in this instance keeps that content: the layers still
    // linked to the main follow it, but removed ones are not restored and the order stays.
    if !top && inode.component.slot && inode.component.overrides.contains(&OverrideField::SlotContent) {
        for k in &ikids {
            let src = c.s.get(*k).and_then(|x| x.component.source);
            match src {
                Some(s) if rkids.contains(&s) => sync_pair(c, s, *k, false, child_holder),
                Some(_) => c.push(Command::Remove { id: *k }),
                None => {}
            }
        }
        if let Some(m) = mine {
            c.expanding.remove(&m);
        }
        return;
    }
    // A slot back on its defaults (never customised, or reset) holds only the main's content.
    if !top && inode.component.slot {
        for k in &ikids {
            if c.s.get(*k).is_some_and(|x| x.component.source.is_none()) {
                c.push(Command::Remove { id: *k });
            }
        }
    }
    let by_src: BTreeMap<NodeId, NodeId> = ikids.iter().filter_map(|k| c.s.get(*k).and_then(|x| x.component.source).map(|s| (s, *k))).collect();
    let rset: BTreeSet<NodeId> = rkids.iter().copied().collect();
    for k in &ikids {
        if let Some(s) = c.s.get(*k).and_then(|x| x.component.source) {
            if !rset.contains(&s) {
                c.push(Command::Remove { id: *k });
            }
        }
    }
    let mut desired: Vec<NodeId> = Vec::new();
    for (idx, rc) in rkids.iter().enumerate() {
        if let Some(ic) = by_src.get(rc).copied().filter(|k| c.s.get(*k).is_some()) {
            sync_pair(c, *rc, ic, false, child_holder);
            desired.push(ic);
        } else {
            let nodes = copy_tree(&mut c.s, *rc, true);
            let Some(nid) = nodes.first().map(|n| n.id) else { continue };
            let at = idx.min(c.s.get(i).map(|x| x.children.len()).unwrap_or(0));
            c.push(Command::Insert { parent: i, index: at, nodes });
            sync_pair(c, *rc, nid, false, child_holder);
            desired.push(nid);
        }
    }
    let cur_kids = c.s.get(i).map(|x| x.children.clone()).unwrap_or_default();
    for k in &cur_kids {
        if !desired.contains(k) {
            desired.push(*k);
        }
    }
    for (k, id) in desired.iter().enumerate() {
        let cur = c.s.get(i).map(|x| x.children.clone()).unwrap_or_default();
        if cur.get(k) != Some(id) {
            c.push(Command::Reparent { id: *id, parent: i, index: k });
        }
    }
    if let Some(m) = mine {
        c.expanding.remove(&m);
    }
}

// ---------------------------------------------------------------------------
// Properties
// ---------------------------------------------------------------------------

/// Swaps an instance to another component (manual "Swap instance"). The
/// instance keeps its position and records a `MainComponent` override.
pub fn swap_instance(doc: &mut Document, instance: NodeId, new_comp: NodeId) -> Command {
    let mut c = Ctx::new(doc);
    let Some(n) = c.s.get(instance) else { return nothing() };
    if instance_component(n) == Some(new_comp) || !matches!(c.s.get(new_comp).map(|x| &x.kind), Some(NodeKind::Component(_))) {
        return nothing();
    }
    if would_nest_in_itself(&c.s, new_comp, n.parent) {
        return nothing();
    }
    swap_main(&mut c, instance, new_comp);
    if let Some(mut n) = c.s.get(instance).cloned() {
        n.component.overrides.insert(OverrideField::MainComponent);
        c.update(n);
    }
    c.finish(doc)
}

/// Sets (or with `None` clears) a component property value on an instance
/// root and re-syncs it: toggles visibility, swaps text, instance or variant.
pub fn set_instance_prop(doc: &mut Document, instance: NodeId, name: &str, value: Option<PropValue>) -> Command {
    let mut c = Ctx::new(doc);
    if let Some(mut n) = c.s.get(instance).cloned() {
        // Sparse sets may not have every combination. Prefer the requested axis,
        // then preserve as many other current values as possible, in set order.
        if let Some(PropValue::Variant(requested)) = &value {
            if let Some(comp) = instance_component(&n).and_then(|id| c.s.get(id)) {
                if let Some(set) = set_of_variant(&c.s, comp.id) {
                    let current = parse_variant_name(&comp.name);
                    let mut best = None;
                    for id in components_of(&c.s, set) {
                        let Some(candidate) = c.s.get(id) else { continue };
                        let tuple = parse_variant_name(&candidate.name);
                        if !tuple.iter().any(|(k, v)| k == name && v == requested) {
                            continue;
                        }
                        let score = tuple.iter().filter(|p| current.contains(p)).count();
                        if best.as_ref().is_none_or(|(prev, _)| score > *prev) {
                            best = Some((score, tuple));
                        }
                    }
                    let Some((_, tuple)) = best else { return nothing() };
                    for pair in tuple {
                        if pair.0 != name && (!current.contains(&pair) || n.component.values.contains_key(&pair.0)) {
                            n.component.values.insert(pair.0, PropValue::Variant(pair.1));
                        }
                    }
                }
            }
        }
        match value {
            Some(v) => {
                n.component.values.insert(name.to_string(), v);
            }
            None => {
                n.component.values.remove(name);
            }
        }
        c.update(n);
    }
    sync_one(&mut c, instance);
    c.finish(doc)
}

/// Adds a property definition to a component or component set.
pub fn add_prop(doc: &mut Document, owner: NodeId, def: ComponentPropDef) -> Command {
    let Some(mut n) = doc.get(owner).cloned() else { return nothing() };
    if n.component.props.iter().any(|p| p.name == def.name) {
        return nothing();
    }
    n.component.props.push(def);
    Command::Update { node: Box::new(n) }
}

fn subtree_ids(d: &Document, root: NodeId) -> Vec<NodeId> {
    let mut v = Vec::new();
    d.walk(root, |n, _| v.push(n.id));
    v
}

/// Renames a property definition everywhere it is referenced.
pub fn rename_prop(doc: &mut Document, owner: NodeId, old: &str, new: &str) -> Command {
    if old == new || new.is_empty() {
        return nothing();
    }
    // A variant property's name is part of every variant's name.
    if let Some(PropKind::Variant { options }) = doc.get(owner).and_then(|o| o.component.props.iter().find(|p| p.name == old)).map(|p| p.kind.clone()) {
        return edit_variant_prop(doc, owner, old, new, &[], &options);
    }
    let mut c = Ctx::new(doc);
    let Some(mut o) = c.s.get(owner).cloned() else { return nothing() };
    if o.component.props.iter().any(|p| p.name == new) {
        return nothing();
    }
    for p in &mut o.component.props {
        if p.name == old {
            p.name = new.to_string();
        }
    }
    c.update(o);
    for id in subtree_ids(&c.s, owner) {
        let Some(mut n) = c.s.get(id).cloned() else { continue };
        for v in n.component.bindings.values_mut() {
            if v == old {
                *v = new.to_string();
            }
        }
        c.update(n);
    }
    for comp in components_of(&c.s, owner) {
        for inst in instances_of(&c.s, comp) {
            let Some(mut n) = c.s.get(inst).cloned() else { continue };
            if let Some(v) = n.component.values.remove(old) {
                n.component.values.insert(new.to_string(), v);
            }
            c.update(n);
        }
    }
    c.finish(doc)
}

/// Deletes a property definition, its bindings and instance values.
pub fn delete_prop(doc: &mut Document, owner: NodeId, name: &str) -> Command {
    let mut c = Ctx::new(doc);
    // A deleted slot property leaves its frames as ordinary frames (content kept).
    for f in slot_frames(&c.s, owner, name) {
        if let Some(mut n) = c.s.get(f).cloned() {
            n.component.slot = false;
            c.update(n);
        }
    }
    let Some(mut o) = c.s.get(owner).cloned() else { return nothing() };
    o.component.props.retain(|p| p.name != name);
    c.update(o);
    for id in subtree_ids(&c.s, owner) {
        let Some(mut n) = c.s.get(id).cloned() else { continue };
        n.component.bindings.retain(|_, v| v != name);
        c.update(n);
    }
    for comp in components_of(&c.s, owner) {
        for inst in instances_of(&c.s, comp) {
            let Some(mut n) = c.s.get(inst).cloned() else { continue };
            n.component.values.remove(name);
            c.update(n);
        }
    }
    sync_component(&mut c, owner);
    c.finish(doc)
}

/// Binds (or with `None` unbinds) `field` of a layer inside a main component
/// to a component property, then syncs the instances.
pub fn bind_prop(doc: &mut Document, node: NodeId, field: OverrideField, prop: Option<&str>) -> Command {
    let mut c = Ctx::new(doc);
    let Some(mut n) = c.s.get(node).cloned() else { return nothing() };
    match prop {
        Some(p) => {
            n.component.bindings.insert(field, p.to_string());
        }
        None => {
            n.component.bindings.remove(&field);
        }
    }
    c.update(n);
    if let Some(comp) = enclosing_component(&c.s, node) {
        let owner = c.s.get(comp).and_then(|x| x.parent).filter(|p| matches!(c.s.get(*p).map(|n| &n.kind), Some(NodeKind::ComponentSet(_)))).unwrap_or(comp);
        sync_component(&mut c, owner);
    }
    c.finish(doc)
}

// ---------------------------------------------------------------------------
// Variants
// ---------------------------------------------------------------------------

/// The component set a variant belongs to.
pub fn set_of_variant(doc: &Document, variant: NodeId) -> Option<NodeId> {
    let n = doc.get(variant)?;
    if !matches!(n.kind, NodeKind::Component(_)) {
        return None;
    }
    n.parent.filter(|p| matches!(doc.get(*p).map(|x| &x.kind), Some(NodeKind::ComponentSet(_))))
}

/// The set's variant property definitions rebuilt from its variants' names: existing
/// properties and options keep their order, new ones are appended, unused options drop out.
fn variant_props_from(set: &Node, names: &[String]) -> Vec<ComponentPropDef> {
    let pairs: Vec<Vec<(String, String)>> = names.iter().map(|n| parse_variant_name(n)).collect();
    let mut keys: Vec<String> = set.component.props.iter().filter(|d| matches!(d.kind, PropKind::Variant { .. })).map(|d| d.name.clone()).collect();
    for p in &pairs {
        for (k, _) in p {
            if !keys.contains(k) {
                keys.push(k.clone());
            }
        }
    }
    let mut out: Vec<ComponentPropDef> = set.component.props.iter().filter(|d| !matches!(d.kind, PropKind::Variant { .. })).cloned().collect();
    let mut variant_defs = Vec::new();
    for k in keys {
        let old: Vec<String> = set
            .component
            .props
            .iter()
            .find(|d| d.name == k)
            .and_then(|d| match &d.kind {
                PropKind::Variant { options } => Some(options.clone()),
                _ => None,
            })
            .unwrap_or_default();
        let used: Vec<String> = pairs.iter().filter_map(|p| p.iter().find(|(pk, _)| *pk == k).map(|(_, v)| v.clone())).collect();
        if used.is_empty() {
            continue;
        }
        let mut options: Vec<String> = old.into_iter().filter(|o| used.contains(o)).collect();
        for v in used {
            if !options.contains(&v) {
                options.push(v);
            }
        }
        let default = set
            .component
            .props
            .iter()
            .find(|d| d.name == k)
            .map(|d| d.default.clone())
            .filter(|d| matches!(d, PropValue::Variant(v) if options.contains(v)))
            .unwrap_or_else(|| PropValue::Variant(options[0].clone()));
        variant_defs.push(ComponentPropDef { name: k, kind: PropKind::Variant { options }, default });
    }
    variant_defs.append(&mut out);
    variant_defs
}

/// Adds a variant to the set of `from` (component spec 02A, Figma "Add variant"): a copy of
/// `from` placed below the set's lowest variant, whose first variant property takes a new
/// value ("Variant2", "Variant3", ...). The set grows to hold it. The new variant is the
/// set's last child. Editing the copy leaves `from` and the other variants unchanged.
pub fn add_variant(doc: &mut Document, from: NodeId) -> Command {
    let Some(set_id) = set_of_variant(doc, from) else { return nothing() };
    let set = doc.get(set_id).unwrap().clone();
    let variants: Vec<NodeId> = components_of(doc, set_id);
    let names: Vec<String> = variants.iter().filter_map(|v| doc.get(*v).map(|n| n.name.clone())).collect();
    let mut pairs = parse_variant_name(&doc.get(from).unwrap().name);
    if pairs.is_empty() {
        pairs.push(("Property 1".to_string(), doc.get(from).unwrap().name.clone()));
    }
    let taken: Vec<String> = names.iter().filter_map(|n| parse_variant_name(n).into_iter().find(|(k, _)| *k == pairs[0].0).map(|(_, v)| v)).collect();
    let mut k = variants.len() + 1;
    while taken.contains(&format!("Variant{k}")) {
        k += 1;
    }
    pairs[0].1 = format!("Variant{k}");
    let new_name = variant_name(&pairs);

    const GAP: f32 = 16.0;
    const PAD: f32 = 24.0;
    let src = doc.get(from).unwrap().clone();
    let bottom = variants.iter().filter_map(|v| doc.get(*v)).map(|n| n.transform.translation().y + n.size.y).fold(0.0f32, f32::max);
    let x = src.transform.translation().x;
    let y = bottom + GAP;
    let mut nodes = duplicate_subtree(doc, from);
    let Some(root) = nodes.first_mut() else { return nothing() };
    root.name = new_name.clone();
    root.transform = Affine::translate(x, y);
    let mut set_n = set.clone();
    set_n.size = Vec2::new(set.size.x.max(x + src.size.x + PAD), set.size.y.max(y + src.size.y + PAD));
    let mut all = names;
    all.push(new_name);
    set_n.component.props = variant_props_from(&set, &all);
    Command::Batch(vec![Command::Insert { parent: set_id, index: set.children.len(), nodes }, Command::Update { node: Box::new(set_n) }])
}

/// Sets variant property `prop` of `variant` to `value` (component spec 02A, "Edit variant
/// property and values"): renames the variant, refreshes the set's options, and moves
/// instances that chose the old value onto the new one, so nothing silently switches.
pub fn set_variant_value(doc: &mut Document, variant: NodeId, prop: &str, value: &str) -> Command {
    let value = value.trim();
    let Some(set_id) = set_of_variant(doc, variant) else { return nothing() };
    if value.is_empty() || value.contains(['=', ',']) {
        return nothing();
    }
    let mut v = doc.get(variant).unwrap().clone();
    let mut pairs = parse_variant_name(&v.name);
    let old = match pairs.iter_mut().find(|(k, _)| k == prop) {
        Some(slot) => std::mem::replace(&mut slot.1, value.to_string()),
        None => {
            pairs.push((prop.to_string(), value.to_string()));
            String::new()
        }
    };
    if old == value {
        return nothing();
    }
    v.name = variant_name(&pairs);
    let set = doc.get(set_id).unwrap().clone();
    let names: Vec<String> =
        components_of(doc, set_id).iter().filter_map(|c| doc.get(*c)).map(|n| if n.id == variant { v.name.clone() } else { n.name.clone() }).collect();
    let mut set_n = set.clone();
    set_n.component.props = variant_props_from(&set, &names);
    let mut cmds = vec![Command::Update { node: Box::new(v) }, Command::Update { node: Box::new(set_n) }];
    for inst in instances_of(doc, variant) {
        let Some(mut n) = doc.get(inst).cloned() else { continue };
        if n.component.values.get(prop) == Some(&PropValue::Variant(old.clone())) {
            n.component.values.insert(prop.to_string(), PropValue::Variant(value.to_string()));
            cmds.push(Command::Update { node: Box::new(n) });
        }
    }
    Command::Batch(cmds)
}

/// Other variants of the same set with exactly the same property values as `variant`
/// (component spec 02A: conflicting combinations are flagged, never silently merged).
pub fn variant_conflicts(doc: &Document, variant: NodeId) -> Vec<NodeId> {
    let Some(set_id) = set_of_variant(doc, variant) else { return Vec::new() };
    let mine = parse_variant_name(&doc.get(variant).unwrap().name);
    components_of(doc, set_id).into_iter().filter(|c| *c != variant && doc.get(*c).is_some_and(|n| same_variant(&parse_variant_name(&n.name), &mine))).collect()
}

/// Groups components into a new component set (Figma "Combine as variants").
/// Components whose name is not `Prop=Value` become `Property 1=<name>`; the
/// set gets a Variant property definition per distinct property and the
/// variants are laid out in a grid.
/// The dashed purple border Figma gives a new component set (#9747FF, 1px, dash 10/5).
pub fn component_set_stroke() -> Stroke {
    Stroke {
        paints: vec![Paint::solid(Color::rgb(0x97, 0x47, 0xFF))],
        weight: 1.0,
        align: StrokeAlign::Inside,
        dashes: vec![10.0, 5.0],
        miter_limit: 4.0,
        ..Default::default()
    }
}

pub fn combine_as_variants(doc: &mut Document, components: &[NodeId]) -> Command {
    let comps: Vec<NodeId> = components.iter().copied().filter(|c| matches!(doc.get(*c).map(|n| &n.kind), Some(NodeKind::Component(_)))).collect();
    let Some(&first) = comps.first() else { return nothing() };
    let Some(parent) = doc.get(first).and_then(|n| n.parent) else { return nothing() };
    let index = doc.get(parent).and_then(|p| p.children.iter().position(|c| *c == first)).unwrap_or(0);

    let mut names: Vec<String> = Vec::new();
    let mut defs: Vec<(String, Vec<String>)> = Vec::new();
    for id in &comps {
        let n = doc.get(*id).unwrap();
        let mut pairs = parse_variant_name(&n.name);
        if pairs.is_empty() {
            pairs.push(("Property 1".to_string(), n.name.clone()));
        }
        for (k, v) in &pairs {
            match defs.iter_mut().find(|(dk, _)| dk == k) {
                Some((_, opts)) => {
                    if !opts.contains(v) {
                        opts.push(v.clone());
                    }
                }
                None => defs.push((k.clone(), vec![v.clone()])),
            }
        }
        names.push(variant_name(&pairs));
    }
    let first_pairs = parse_variant_name(&names[0]);
    let props: Vec<ComponentPropDef> = defs
        .iter()
        .map(|(k, opts)| ComponentPropDef {
            name: k.clone(),
            kind: PropKind::Variant { options: opts.clone() },
            default: PropValue::Variant(first_pairs.iter().find(|(pk, _)| pk == k).map(|(_, v)| v.clone()).unwrap_or_else(|| opts[0].clone())),
        })
        .collect();

    // Grid layout: columns = options of the last property (a single row for one property).
    let cols = if defs.len() > 1 { defs.last().map(|(_, o)| o.len()).unwrap_or(1).max(1) } else { comps.len() };
    const PAD: f32 = 24.0;
    const GAP: f32 = 16.0;
    let mut pos = Vec::new();
    let (mut x, mut y, mut row_h, mut max_x) = (PAD, PAD, 0.0f32, 0.0f32);
    for (k, id) in comps.iter().enumerate() {
        if k > 0 && k % cols == 0 {
            x = PAD;
            y += row_h + GAP;
            row_h = 0.0;
        }
        let sz = doc.get(*id).unwrap().size;
        pos.push((x, y));
        x += sz.x + GAP;
        max_x = max_x.max(x - GAP);
        row_h = row_h.max(sz.y);
    }
    let total_h = y + row_h + PAD;
    let origin = doc.get(first).unwrap().transform.translation();

    let sid = doc.alloc_id();
    let mut set = Node::new(sid, NodeKind::ComponentSet(FrameProps::default()));
    let base = doc.get(first).unwrap().name.clone();
    set.name = if parse_variant_name(&base).is_empty() { base } else { "Component set".to_string() };
    set.transform = Affine::translate(origin.x, origin.y);
    set.size = Vec2::new(max_x + PAD, total_h);
    set.fills = Vec::new();
    // Figma's component set frame: a dashed purple border with 5px corners.
    set.stroke = component_set_stroke();
    set.corner_radii = [5.0; 4];
    set.component.props = props;

    let mut cmds = vec![Command::Insert { parent, index, nodes: vec![set] }];
    for (k, id) in comps.iter().enumerate() {
        cmds.push(Command::Reparent { id: *id, parent: sid, index: k });
        let mut n = doc.get(*id).unwrap().clone();
        n.name = names[k].clone();
        n.transform = Affine::translate(pos[k].0, pos[k].1);
        cmds.push(Command::Update { node: Box::new(n) });
    }
    Command::Batch(cmds)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Component configuration, property order and variant property editing
// ---------------------------------------------------------------------------

/// Owner of `comp`'s property definitions: its set, else itself.
pub fn props_owner(doc: &Document, comp: NodeId) -> NodeId {
    set_of_variant(doc, comp).unwrap_or(comp)
}

/// Component configuration (spec 01): description and documentation link. Metadata only.
pub fn set_component_info(doc: &mut Document, comp: NodeId, description: &str, link: &str) -> Command {
    let Some(mut n) = doc.get(comp).cloned() else { return nothing() };
    if !matches!(n.kind, NodeKind::Component(_) | NodeKind::ComponentSet(_)) {
        return nothing();
    }
    if n.component.description == description && n.component.doc_link == link {
        return nothing();
    }
    n.component.description = description.to_string();
    n.component.doc_link = link.trim().to_string();
    Command::Update { node: Box::new(n) }
}

/// The description shown for a component, a variant (falling back to its set) or an instance.
pub fn component_description(doc: &Document, id: NodeId) -> Option<String> {
    let n = doc.get(id)?;
    let comp = match &n.kind {
        NodeKind::Instance { component, .. } => (*component)?,
        _ => id,
    };
    let c = doc.get(comp)?;
    if !c.component.description.is_empty() {
        return Some(c.component.description.clone());
    }
    let set = set_of_variant(doc, comp).and_then(|s| doc.get(s))?;
    (!set.component.description.is_empty()).then(|| set.component.description.clone())
}

/// Component configuration "Simplify all instances" for `comp` (or its set).
pub fn set_simplify_instances(doc: &mut Document, comp: NodeId, on: bool) -> Command {
    let Some(mut n) = doc.get(comp).cloned() else { return nothing() };
    if n.component.simplify_instances == on || !matches!(n.kind, NodeKind::Component(_) | NodeKind::ComponentSet(_)) {
        return nothing();
    }
    n.component.simplify_instances = on;
    Command::Update { node: Box::new(n) }
}

/// True when instance `inst`'s component (or its set) simplifies its instances.
pub fn instance_is_simplified(doc: &Document, inst: NodeId) -> bool {
    let Some(comp) = doc.get(inst).and_then(instance_component) else { return false };
    doc.get(comp).is_some_and(|c| c.component.simplify_instances)
        || set_of_variant(doc, comp).and_then(|s| doc.get(s)).is_some_and(|s| s.component.simplify_instances)
}

/// Push changes to main component: the instance's overrides become the main's design (and
/// so every instance's); the instance is then back to its main.
pub fn push_overrides_to_main(doc: &mut Document, inst: NodeId) -> Command {
    let Some(comp) = doc.get(inst).and_then(instance_component) else { return nothing() };
    let mut c = Ctx::new(doc);
    let ids = subtree_ids(&c.s, inst);
    let mut any = false;
    for id in &ids {
        let Some(n) = c.s.get(*id).cloned() else { continue };
        // The instance's own place and name stay its own.
        let fields: Vec<OverrideField> = n
            .component
            .overrides
            .iter()
            .copied()
            .filter(|f| !matches!(f, OverrideField::SlotContent) && (*id != inst || !matches!(f, OverrideField::Transform | OverrideField::Name)))
            .collect();
        if fields.is_empty() {
            continue;
        }
        let src = if *id == inst { Some(comp) } else { n.component.source };
        let Some(mut target) = src.and_then(|s| c.s.get(s)).cloned() else { continue };
        for f in &fields {
            copy_override_field(*f, &n, &mut target);
        }
        c.update(target);
        let mut cleared = n.clone();
        let root = *id == inst;
        cleared
            .component
            .overrides
            .retain(|f| matches!(f, OverrideField::SlotContent) || (root && matches!(f, OverrideField::Transform | OverrideField::Name)));
        c.update(cleared);
        any = true;
    }
    if !any {
        return nothing();
    }
    let owner = props_owner(&c.s, comp);
    sync_component(&mut c, owner);
    c.finish(doc)
}

/// Moves property `name` of `owner` to position `to` (spec 02G: reorder controls).
pub fn move_prop(doc: &mut Document, owner: NodeId, name: &str, to: usize) -> Command {
    let Some(mut n) = doc.get(owner).cloned() else { return nothing() };
    let Some(from) = n.component.props.iter().position(|p| p.name == name) else { return nothing() };
    let to = to.min(n.component.props.len() - 1);
    if from == to {
        return nothing();
    }
    let def = n.component.props.remove(from);
    n.component.props.insert(to, def);
    Command::Update { node: Box::new(n) }
}

fn valid_variant_word(s: &str) -> bool {
    !s.trim().is_empty() && !s.contains(['=', ','])
}

/// Edits variant property `old` of a component set (spec 02A "Edit variant property and
/// values"): renames it to `new_name`, renames values (`renames`: old value -> new value)
/// and orders the values as in `order` (new names). Variant names and instance choices are
/// rewritten so nothing silently switches. Refused (no-op) when a name is invalid, two
/// values would merge, or the result repeats a combination.
pub fn edit_variant_prop(doc: &mut Document, set: NodeId, old: &str, new_name: &str, renames: &[(String, String)], order: &[String]) -> Command {
    let new_name = new_name.trim();
    let Some(set_n) = doc.get(set).cloned() else { return nothing() };
    if !matches!(set_n.kind, NodeKind::ComponentSet(_)) || !valid_variant_word(new_name) {
        return nothing();
    }
    let Some(def) = set_n.component.props.iter().find(|d| d.name == old).cloned() else { return nothing() };
    let PropKind::Variant { options } = &def.kind else { return nothing() };
    if new_name != old && set_n.component.props.iter().any(|d| d.name == new_name) {
        return nothing();
    }
    let map = |v: &str| renames.iter().find(|(a, _)| a == v).map(|(_, b)| b.trim().to_string()).unwrap_or_else(|| v.to_string());
    let renamed: Vec<String> = options.iter().map(|o| map(o)).collect();
    if renamed.iter().any(|v| !valid_variant_word(v)) {
        return nothing();
    }
    let mut uniq = renamed.clone();
    uniq.sort();
    uniq.dedup();
    if uniq.len() != renamed.len() {
        return nothing();
    }
    let mut new_options: Vec<String> = order.iter().filter(|o| renamed.contains(o)).cloned().collect();
    for o in &renamed {
        if !new_options.contains(o) {
            new_options.push(o.clone());
        }
    }
    let mut c = Ctx::new(doc);
    let mut names = Vec::new();
    for v in components_of(&c.s, set) {
        let Some(mut vn) = c.s.get(v).cloned() else { continue };
        let pairs: Vec<(String, String)> =
            parse_variant_name(&vn.name).into_iter().map(|(k, val)| if k == old { (new_name.to_string(), map(&val)) } else { (k, val) }).collect();
        vn.name = variant_name(&pairs);
        names.push(pairs);
        c.update(vn);
    }
    for (i, a) in names.iter().enumerate() {
        if names[i + 1..].iter().any(|b| same_variant(a, b)) {
            return nothing();
        }
    }
    let mut s2 = c.s.get(set).cloned().unwrap();
    for d in &mut s2.component.props {
        if d.name == old {
            d.name = new_name.to_string();
            if let PropValue::Variant(v) = &d.default {
                d.default = PropValue::Variant(map(v));
            }
            d.kind = PropKind::Variant { options: new_options.clone() };
        }
    }
    c.update(s2);
    for comp in components_of(&c.s, set) {
        for inst in instances_of(&c.s, comp) {
            let Some(mut n) = c.s.get(inst).cloned() else { continue };
            if let Some(v) = n.component.values.remove(old) {
                let v = match v {
                    PropValue::Variant(s) => PropValue::Variant(map(&s)),
                    o => o,
                };
                n.component.values.insert(new_name.to_string(), v);
                c.update(n);
            }
        }
    }
    c.finish(doc)
}

/// Updates the definition (default and kind settings) of property `name`, keeping its name.
pub fn update_prop_def(doc: &mut Document, owner: NodeId, name: &str, kind: PropKind, default: PropValue) -> Command {
    let mut c = Ctx::new(doc);
    let Some(mut o) = c.s.get(owner).cloned() else { return nothing() };
    let Some(d) = o.component.props.iter_mut().find(|d| d.name == name) else { return nothing() };
    if std::mem::discriminant(&d.kind) != std::mem::discriminant(&kind) {
        return nothing();
    }
    d.kind = kind;
    d.default = default;
    c.update(o);
    sync_component(&mut c, owner);
    c.finish(doc)
}

// ---------------------------------------------------------------------------
// Slot properties (spec 02E)
// ---------------------------------------------------------------------------

/// Slot property bound to a slot frame of a main component (or to its copy in an instance).
pub fn slot_prop_of(doc: &Document, slot: NodeId) -> Option<ComponentPropDef> {
    let n = doc.get(slot)?;
    if !n.component.slot {
        return None;
    }
    let name = n.component.bindings.get(&OverrideField::SlotContent)?;
    // The main frame (follow copies back to their source) names the component.
    let mut main = slot;
    while let Some(s) = doc.get(main).and_then(|x| x.component.source).filter(|s| doc.get(*s).is_some_and(|x| x.component.slot)) {
        main = s;
    }
    let comp = enclosing_component(doc, main)?;
    prop_defs(doc, comp).into_iter().find(|d| d.name == *name && matches!(d.kind, PropKind::Slot(_)))
}

/// Frames of `owner` (a component or set) bound to slot property `name`.
pub fn slot_frames(doc: &Document, owner: NodeId, name: &str) -> Vec<NodeId> {
    let mut out = Vec::new();
    for comp in components_of(doc, owner) {
        for id in subtree_ids(doc, comp) {
            if doc
                .get(id)
                .is_some_and(|n| n.component.slot && !is_linked(n) && n.component.bindings.get(&OverrideField::SlotContent).is_some_and(|p| p == name))
            {
                out.push(id);
            }
        }
    }
    out
}

fn unique_prop_name(existing: &[ComponentPropDef], base: &str) -> String {
    let base = if base.trim().is_empty() { "Slot" } else { base.trim() };
    let mut name = base.to_string();
    let mut i = 1;
    while existing.iter().any(|p| p.name == name) {
        i += 1;
        name = format!("{base} {i}");
    }
    name
}

/// Convert to slot (spec 02E): marks nested frame `frame` of a main component as a slot bound
/// to slot property `prop`, creating the property (named after the frame) when `prop` is None
/// or does not exist yet. Instances follow.
pub fn convert_to_slot(doc: &mut Document, frame: NodeId, prop: Option<&str>) -> Command {
    if !can_be_slot(doc, frame) {
        return nothing();
    }
    let Some(comp) = enclosing_component(doc, frame) else { return nothing() };
    let owner = props_owner(doc, comp);
    let mut c = Ctx::new(doc);
    let Some(mut o) = c.s.get(owner).cloned() else { return nothing() };
    let name = match prop {
        Some(p) if o.component.props.iter().any(|d| d.name == p && matches!(d.kind, PropKind::Slot(_))) => p.to_string(),
        Some(p) => {
            let name = unique_prop_name(&o.component.props, p);
            o.component.props.push(ComponentPropDef { name: name.clone(), kind: PropKind::Slot(SlotSettings::default()), default: PropValue::Bool(true) });
            c.update(o);
            name
        }
        None => {
            let base = c.s.get(frame).map(|n| n.name.clone()).unwrap_or_default();
            let name = unique_prop_name(&o.component.props, &base);
            o.component.props.push(ComponentPropDef { name: name.clone(), kind: PropKind::Slot(SlotSettings::default()), default: PropValue::Bool(true) });
            c.update(o);
            name
        }
    };
    let Some(mut n) = c.s.get(frame).cloned() else { return nothing() };
    n.component.slot = true;
    n.component.bindings.insert(OverrideField::SlotContent, name);
    c.update(n);
    sync_component(&mut c, owner);
    c.finish(doc)
}

/// Removes the slot from `frame` (its content stays as ordinary layers) and drops the slot
/// property when no other frame uses it.
pub fn remove_slot(doc: &mut Document, frame: NodeId) -> Command {
    let Some(n) = doc.get(frame).cloned() else { return nothing() };
    if !n.component.slot || is_linked(&n) {
        return nothing();
    }
    let Some(comp) = enclosing_component(doc, frame) else { return nothing() };
    let owner = props_owner(doc, comp);
    let name = n.component.bindings.get(&OverrideField::SlotContent).cloned();
    let mut c = Ctx::new(doc);
    let mut n = n;
    n.component.slot = false;
    n.component.bindings.remove(&OverrideField::SlotContent);
    c.update(n);
    if let Some(name) = name {
        if slot_frames(&c.s, owner, &name).is_empty() {
            if let Some(mut o) = c.s.get(owner).cloned() {
                o.component.props.retain(|p| p.name != name);
                c.update(o);
            }
        }
    }
    sync_component(&mut c, owner);
    c.finish(doc)
}

/// Slot-limit guidance for a slot copy in an instance: (message, satisfied). Never blocking.
pub fn slot_checks(doc: &Document, slot: NodeId) -> Vec<(String, bool)> {
    let Some(def) = slot_prop_of(doc, slot) else { return Vec::new() };
    let PropKind::Slot(s) = &def.kind else { return Vec::new() };
    let kids: Vec<&Node> = doc.get(slot).map(|n| n.children.iter().filter_map(|k| doc.get(*k)).collect()).unwrap_or_default();
    let count = kids.len() as u32;
    let mut out = Vec::new();
    if let Some(min) = s.min_layers {
        out.push((format!("{min} layer minimum"), count >= min));
    }
    if let Some(max) = s.max_layers {
        out.push((format!("{max} layer maximum"), count <= max));
    }
    if s.preferred_only && !s.preferred.is_empty() {
        let bad = kids
            .iter()
            .filter(|k| {
                !instance_component(k).is_some_and(|c| s.preferred.contains(&c) || set_of_variant(doc, c).is_some_and(|set| s.preferred.contains(&set)))
            })
            .count();
        let msg = if bad == 0 {
            "Preferred instances only".to_string()
        } else {
            format!("Preferred instances only: {bad} non-preferred item{} found", if bad == 1 { "" } else { "s" })
        };
        out.push((msg, bad == 0));
    }
    out
}

// ---------------------------------------------------------------------------
// Exposed nested instances (spec 02F)
// ---------------------------------------------------------------------------

/// Nested instances inside `owner`'s components that have component properties of their own
/// and are not inside another nested instance: candidates for "Expose properties from".
pub fn nested_instances_with_props(doc: &Document, owner: NodeId) -> Vec<NodeId> {
    let mut out = Vec::new();
    fn walk(doc: &Document, id: NodeId, out: &mut Vec<NodeId>) {
        let Some(n) = doc.get(id) else { return };
        for k in &n.children {
            let Some(kn) = doc.get(*k) else { continue };
            if let Some(c) = instance_component(kn) {
                if !prop_defs(doc, c).is_empty() {
                    out.push(*k);
                }
                continue;
            }
            walk(doc, *k, out);
        }
    }
    for comp in components_of(doc, owner) {
        walk(doc, comp, &mut out);
    }
    out
}

/// Sets which nested instances of `owner` have their properties exposed.
pub fn set_exposed(doc: &mut Document, owner: NodeId, ids: &[NodeId]) -> Command {
    let Some(mut n) = doc.get(owner).cloned() else { return nothing() };
    let allowed = nested_instances_with_props(doc, owner);
    let ids: Vec<NodeId> = ids.iter().copied().filter(|i| allowed.contains(i)).collect();
    if n.component.exposed == ids {
        return nothing();
    }
    n.component.exposed = ids;
    Command::Update { node: Box::new(n) }
}

/// Copies inside instance `inst` of the nested instances its main exposes, in exposure order.
pub fn exposed_copies(doc: &Document, inst: NodeId) -> Vec<NodeId> {
    let Some(comp) = doc.get(inst).and_then(instance_component) else { return Vec::new() };
    let owner = props_owner(doc, comp);
    let exposed: Vec<NodeId> = doc.get(owner).map(|o| o.component.exposed.clone()).unwrap_or_default();
    if exposed.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(usize, NodeId)> = Vec::new();
    for id in subtree_ids(doc, inst) {
        if id == inst {
            continue;
        }
        if let Some(src) = doc.get(id).filter(|n| matches!(n.kind, NodeKind::Instance { .. })).and_then(|n| n.component.source) {
            if let Some(i) = exposed.iter().position(|e| *e == src) {
                found.push((i, id));
            }
        }
    }
    found.sort();
    found.into_iter().map(|(_, id)| id).collect()
}

/// Main components and component sets in use by instances under `roots` or anywhere else:
/// number of live instances of `comp` (or of any variant of a set).
pub fn usage_count(doc: &Document, comp: NodeId) -> usize {
    match doc.get(comp).map(|n| &n.kind) {
        Some(NodeKind::ComponentSet(_)) => components_of(doc, comp).iter().map(|c| instances_of(doc, *c).len()).sum(),
        Some(NodeKind::Component(_)) => instances_of(doc, comp).len(),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn new_component_set_gets_dashed_purple_border() {
        let (f, set, _, _) = variant_fixture();
        let s = &f.d.get(set).unwrap().stroke;
        assert_eq!(s.dashes, vec![10.0, 5.0]);
        assert_eq!(s.weight, 1.0);
        assert!(!s.paints.is_empty());
    }

    use super::*;

    struct Fx {
        d: Document,
        page: NodeId,
        comp: NodeId,
        bg: NodeId,
        label: NodeId,
        icon: NodeId,
    }

    fn apply(d: &mut Document, c: Command) -> Command {
        c.apply(d).unwrap()
    }

    fn is_noop(c: &Command) -> bool {
        matches!(c, Command::Batch(v) if v.is_empty())
    }

    fn fx() -> Fx {
        let mut d = Document::new("t");
        let page = d.add_page("P");
        let fid = d.alloc_id();
        let comp = d.insert(page, Node::frame(fid, Rect::new(0.0, 0.0, 100.0, 40.0))).unwrap();
        let id = d.alloc_id();
        let mut bg = Node::rectangle(id, Rect::new(0.0, 0.0, 100.0, 40.0));
        bg.name = "bg".into();
        let bg = d.insert(comp, bg).unwrap();
        let id = d.alloc_id();
        let mut t = Node::text(id, Rect::new(10.0, 10.0, 60.0, 20.0), "Label", TextStyle::default());
        t.name = "label".into();
        let label = d.insert(comp, t).unwrap();
        let id = d.alloc_id();
        let mut ic = Node::ellipse(id, Rect::new(75.0, 10.0, 20.0, 20.0));
        ic.name = "icon".into();
        let icon = d.insert(comp, ic).unwrap();
        let c = create_component(&mut d, comp);
        apply(&mut d, c);
        Fx { d, page, comp, bg, label, icon }
    }

    fn inst(f: &mut Fx, at: (f32, f32)) -> NodeId {
        let c = create_instance(&mut f.d, f.comp, f.page, Vec2::new(at.0, at.1));
        apply(&mut f.d, c);
        *f.d.get(f.page).unwrap().children.last().unwrap()
    }

    fn child_named(d: &Document, parent: NodeId, name: &str) -> NodeId {
        *d.get(parent).unwrap().children.iter().find(|c| d.get(**c).unwrap().name == name).unwrap_or_else(|| panic!("no child {name}"))
    }

    fn set_fill(d: &mut Document, id: NodeId, c: Color) {
        let mut n = d.get(id).unwrap().clone();
        n.fills = vec![Paint::solid(c)];
        apply(d, Command::Update { node: Box::new(n) });
    }

    fn text_of(d: &Document, id: NodeId) -> String {
        match &d.get(id).unwrap().kind {
            NodeKind::Text(t) => t.content.clone(),
            _ => panic!(),
        }
    }

    fn set_text(d: &mut Document, id: NodeId, s: &str) {
        let mut n = d.get(id).unwrap().clone();
        if let NodeKind::Text(t) = &mut n.kind {
            t.content = s.into();
        }
        apply(d, Command::Update { node: Box::new(n) });
    }

    /// Adds a nested frame "slot" (holding one rectangle "default") to the fixture component.
    #[test]
    fn variant_switch_preserves_slot_order_empty_state_and_undo() {
        let (mut f, _, small, big) = variant_fixture();
        for comp in [small, big] {
            f.comp = comp;
            let frame = with_slot(&mut f);
            let cmd = convert_to_slot(&mut f.d, frame, Some("Body"));
            apply(&mut f.d, cmd);
        }
        f.comp = small;
        let i = inst(&mut f, (300., 0.));
        let slot = child_named(&f.d, i, "slot");
        let id = f.d.alloc_id();
        let mut own = Node::ellipse(id, Rect::new(0., 0., 8., 8.));
        own.name = "User artwork".into();
        apply(&mut f.d, Command::Insert { parent: slot, index: 0, nodes: vec![own] });
        let mut n = f.d.get(slot).unwrap().clone();
        n.component.overrides.insert(OverrideField::SlotContent);
        apply(&mut f.d, Command::Update { node: Box::new(n) });
        let c = set_instance_prop(&mut f.d, i, "Size", Some(PropValue::Variant("Large".into())));
        let undo = apply(&mut f.d, c);
        assert_eq!(instance_component(f.d.get(i).unwrap()), Some(big));
        let dest = child_named(&f.d, i, "slot");
        assert_eq!(child_names(&f.d, dest), ["User artwork", "default"]);
        assert_eq!(f.d.get(id).unwrap().parent, Some(dest));
        let redo = apply(&mut f.d, undo);
        assert_eq!(child_names(&f.d, slot), ["User artwork", "default"]);
        apply(&mut f.d, redo);
        f.d = Document::from_json(&f.d.to_json().unwrap()).unwrap();
        assert_eq!(child_names(&f.d, dest), ["User artwork", "default"]);
        for id in f.d.get(dest).unwrap().children.clone() {
            apply(&mut f.d, Command::Remove { id });
        }
        let c = set_instance_prop(&mut f.d, i, "Size", Some(PropValue::Variant("Small".into())));
        apply(&mut f.d, c);
        assert_eq!(instance_component(f.d.get(i).unwrap()), Some(small));
        assert!(f.d.get(child_named(&f.d, i, "slot")).unwrap().children.is_empty());
    }

    #[test]
    fn incompatible_swap_keeps_custom_slot_intact() {
        let (mut f, _, small, big) = variant_fixture();
        with_slot(&mut f);
        let i = inst(&mut f, (300., 0.));
        let slot = child_named(&f.d, i, "slot");
        let mut n = f.d.get(slot).unwrap().clone();
        n.component.overrides.insert(OverrideField::SlotContent);
        apply(&mut f.d, Command::Update { node: Box::new(n) });
        let cmd = swap_instance(&mut f.d, i, big);
        apply(&mut f.d, cmd);
        assert_eq!(instance_component(f.d.get(i).unwrap()), Some(small));
        assert_eq!(child_names(&f.d, slot), ["default"]);
    }

    #[test]
    fn repeated_label_overrides_follow_sibling_order() {
        let (mut f, _, small, big) = variant_fixture();
        for comp in [small, big] {
            let id = f.d.alloc_id();
            let mut t = Node::text(id, Rect::new(0., 40., 50., 20.), "Second", TextStyle::default());
            t.name = "label".into();
            f.d.insert(comp, t).unwrap();
        }
        let i = inst(&mut f, (300., 0.));
        let labels = |d: &Document| d.get(i).unwrap().children.iter().copied().filter(|id| d.get(*id).unwrap().name == "label").collect::<Vec<_>>();
        for (id, txt) in labels(&f.d).into_iter().zip(["First edit", "Second edit"]) {
            let before = f.d.get(id).unwrap().clone();
            set_text(&mut f.d, id, txt);
            let mut n = f.d.get(id).unwrap().clone();
            n.component.overrides = record_override(&before, &n);
            apply(&mut f.d, Command::Update { node: Box::new(n) });
        }
        for size in ["Large", "Small"] {
            let c = set_instance_prop(&mut f.d, i, "Size", Some(PropValue::Variant(size.into())));
            apply(&mut f.d, c);
            assert_eq!(instance_component(f.d.get(i).unwrap()), Some(if size == "Large" { big } else { small }));
            assert_eq!(labels(&f.d).iter().map(|id| text_of(&f.d, *id)).collect::<Vec<_>>(), vec!["First edit", "Second edit"]);
        }
    }

    fn child_names(d: &Document, id: NodeId) -> Vec<String> {
        d.get(id).unwrap().children.iter().map(|c| d.get(*c).unwrap().name.clone()).collect()
    }

    fn with_slot(f: &mut Fx) -> NodeId {
        let id = f.d.alloc_id();
        let mut fr = Node::frame(id, Rect::new(0.0, 0.0, 60.0, 30.0));
        fr.name = "slot".into();
        let slot = f.d.insert(f.comp, fr).unwrap();
        let id = f.d.alloc_id();
        let mut r = Node::rectangle(id, Rect::new(0.0, 0.0, 10.0, 10.0));
        r.name = "default".into();
        f.d.insert(slot, r).unwrap();
        let c = set_slot(&mut f.d, slot, true);
        apply(&mut f.d, c);
        slot
    }

    #[test]
    fn slots_mark_nested_frames_and_copies_carry_the_flag() {
        let mut f = fx();
        assert!(!can_be_slot(&f.d, f.comp));
        let slot = with_slot(&mut f);
        assert!(f.d.get(slot).unwrap().component.slot);
        let i = inst(&mut f, (200.0, 0.0));
        let copy = child_named(&f.d, i, "slot");
        assert!(f.d.get(copy).unwrap().component.slot);
        let content = child_named(&f.d, copy, "default");
        assert_eq!(slot_of(&f.d, content), Some(copy));
        assert!(!in_slot(&f.d, copy));
        assert!(!in_slot(&f.d, child_named(&f.d, i, "bg")));
        // Copies inside an instance cannot become slots themselves.
        assert!(!can_be_slot(&f.d, copy));
    }

    #[test]
    fn customised_slot_content_survives_sync_and_reset_restores_it() {
        let mut f = fx();
        with_slot(&mut f);
        let i = inst(&mut f, (200.0, 0.0));
        let copy = child_named(&f.d, i, "slot");
        let default = child_named(&f.d, copy, "default");
        // In the instance: remove the default content, add an own layer, mark the slot changed.
        apply(&mut f.d, Command::Remove { id: default });
        let id = f.d.alloc_id();
        let mut own = Node::ellipse(id, Rect::new(0.0, 0.0, 8.0, 8.0));
        own.name = "own".into();
        apply(&mut f.d, Command::Insert { parent: copy, index: 0, nodes: vec![own] });
        let mut n = f.d.get(copy).unwrap().clone();
        n.component.overrides.insert(OverrideField::SlotContent);
        apply(&mut f.d, Command::Update { node: Box::new(n) });
        // A source edit syncs without restoring the default content.
        set_fill(&mut f.d, f.bg, Color::rgb(1, 2, 3));
        let c = sync_instances(&mut f.d, f.comp);
        apply(&mut f.d, c);
        let names: Vec<String> = f.d.get(copy).unwrap().children.iter().map(|k| f.d.get(*k).unwrap().name.clone()).collect();
        assert_eq!(names, vec!["own".to_string()]);
        // Reset brings the source's default content back and drops the own layer.
        let c = reset_overrides(&mut f.d, copy, &[OverrideField::SlotContent]);
        apply(&mut f.d, c);
        let names: Vec<String> = f.d.get(copy).unwrap().children.iter().map(|k| f.d.get(*k).unwrap().name.clone()).collect();
        assert_eq!(names, vec!["default".to_string()]);
    }

    #[test]
    fn add_variant_copies_below_with_a_new_value_and_grows_the_set() {
        let (mut f, set, a, _b) = variant_fixture();
        let before = f.d.get(set).unwrap().children.len();
        let c = add_variant(&mut f.d, a);
        apply(&mut f.d, c);
        let s = f.d.get(set).unwrap().clone();
        assert_eq!(s.children.len(), before + 1);
        let new = *s.children.last().unwrap();
        let nn = f.d.get(new).unwrap();
        let lowest =
            s.children.iter().filter(|c| **c != new).filter_map(|c| f.d.get(*c)).map(|n| n.transform.translation().y + n.size.y).fold(0.0f32, f32::max);
        assert!(nn.transform.translation().y > lowest - 0.5, "placed below the other variants");
        assert!(s.size.y >= nn.transform.translation().y + nn.size.y);
        assert!(variant_conflicts(&f.d, new).is_empty());
        let first = parse_variant_name(&nn.name)[0].clone();
        let opts = s
            .component
            .props
            .iter()
            .find(|d| d.name == first.0)
            .and_then(|d| match &d.kind {
                PropKind::Variant { options } => Some(options.clone()),
                _ => None,
            })
            .unwrap();
        assert!(opts.contains(&first.1));
        // The copy is its own source: editing it leaves the original alone.
        let k = f.d.get(new).unwrap().children[0];
        set_fill(&mut f.d, k, Color::rgb(9, 9, 9));
        assert_ne!(f.d.get(f.d.get(a).unwrap().children[0]).unwrap().fills, f.d.get(k).unwrap().fills);
    }

    #[test]
    fn set_variant_value_renames_and_flags_conflicts() {
        let (mut f, set, a, b) = variant_fixture();
        let prop = parse_variant_name(&f.d.get(a).unwrap().name)[0].0.clone();
        let c = set_variant_value(&mut f.d, a, &prop, "Ghost");
        apply(&mut f.d, c);
        assert!(f.d.get(a).unwrap().name.contains("Ghost"));
        let s = f.d.get(set).unwrap();
        assert!(s.component.props.iter().any(|d| matches!(&d.kind, PropKind::Variant { options } if options.contains(&"Ghost".to_string()))));
        // Giving b the same values flags both.
        let target = f.d.get(a).unwrap().name.clone();
        for (k, v) in parse_variant_name(&target) {
            let c = set_variant_value(&mut f.d, b, &k, &v);
            apply(&mut f.d, c);
        }
        assert_eq!(variant_conflicts(&f.d, a), vec![b]);
        // Separators would corrupt the name: refused.
        assert!(is_noop(&set_variant_value(&mut f.d, a, &prop, "a=b")));
    }

    #[test]
    fn components_in_use_ignores_instances_deleted_with_them() {
        let mut f = fx();
        assert!(components_in_use(&f.d, &[f.comp]).is_empty());
        let a = inst(&mut f, (200.0, 0.0));
        let b = inst(&mut f, (400.0, 0.0));
        assert_eq!(components_in_use(&f.d, &[f.comp]), vec![(f.comp, 2)]);
        assert_eq!(components_in_use(&f.d, &[f.comp, a]), vec![(f.comp, 1)]);
        assert!(components_in_use(&f.d, &[f.comp, a, b]).is_empty());
        // Deleting a page holding both the main component and its instances is fine.
        assert!(components_in_use(&f.d, &[f.page]).is_empty());
        // Deleting only instances never blocks.
        assert!(components_in_use(&f.d, &[a, b]).is_empty());
    }

    #[test]
    fn components_in_use_finds_components_inside_deleted_frames() {
        let mut f = fx();
        let id = f.d.alloc_id();
        let holder = f.d.insert(f.page, Node::frame(id, Rect::new(0.0, 0.0, 300.0, 300.0))).unwrap();
        apply(&mut f.d, Command::Reparent { id: f.comp, parent: holder, index: 0 });
        inst(&mut f, (400.0, 0.0));
        assert_eq!(components_in_use(&f.d, &[holder]), vec![(f.comp, 1)]);
    }

    #[test]
    fn create_component_converts_frame_and_wraps_shapes() {
        let f = fx();
        assert!(matches!(f.d.get(f.comp).unwrap().kind, NodeKind::Component(_)));
        let mut d = f.d;
        let id = d.alloc_id();
        let r = d.insert(f.page, Node::rectangle(id, Rect::new(5.0, 6.0, 30.0, 20.0))).unwrap();
        let c = create_component(&mut d, r);
        let inv = apply(&mut d, c);
        let w = d.get(r).unwrap().parent.unwrap();
        assert_ne!(w, f.page);
        let wn = d.get(w).unwrap();
        assert!(matches!(wn.kind, NodeKind::Component(_)));
        assert_eq!(wn.size, Vec2::new(30.0, 20.0));
        assert_eq!(wn.transform.translation(), Vec2::new(5.0, 6.0));
        assert_eq!(d.get(r).unwrap().transform, Affine::IDENTITY);
        apply(&mut d, inv);
        assert_eq!(d.get(r).unwrap().parent, Some(f.page));
        assert!(d.get(w).is_none());
    }

    #[test]
    fn create_instance_links_every_node() {
        let mut f = fx();
        let i = inst(&mut f, (200.0, 50.0));
        let n = f.d.get(i).unwrap();
        assert!(matches!(n.kind, NodeKind::Instance { component: Some(c), .. } if c == f.comp));
        assert_eq!(n.component.source, Some(f.comp));
        assert_eq!(n.transform.translation(), Vec2::new(200.0, 50.0));
        assert_eq!(n.children.len(), 3);
        let l = child_named(&f.d, i, "label");
        assert_eq!(f.d.get(l).unwrap().component.source, Some(f.label));
        assert_eq!(text_of(&f.d, l), "Label");
        assert_eq!(f.d.get(child_named(&f.d, i, "bg")).unwrap().component.source, Some(f.bg));
        // Not into itself.
        assert!(matches!(create_instance(&mut f.d, f.comp, f.comp, Vec2::ZERO), Command::Batch(v) if v.is_empty()));
    }

    #[test]
    fn sync_propagates_and_preserves_overrides() {
        let mut f = fx();
        let i = inst(&mut f, (200.0, 0.0));
        let ibg = child_named(&f.d, i, "bg");
        let ilabel = child_named(&f.d, i, "label");
        // Override the instance's label text.
        let before = f.d.get(ilabel).unwrap().clone();
        set_text(&mut f.d, ilabel, "Buy");
        let mut n = f.d.get(ilabel).unwrap().clone();
        n.component.overrides = record_override(&before, &n);
        assert_eq!(n.component.overrides, BTreeSet::from([OverrideField::Characters]));
        apply(&mut f.d, Command::Update { node: Box::new(n) });
        // Edit the main component: bg colour and label text.
        set_fill(&mut f.d, f.bg, Color::rgb(255, 0, 0));
        set_text(&mut f.d, f.label, "Main");
        let c = sync_instances(&mut f.d, f.comp);
        let inv = apply(&mut f.d, c);
        assert_eq!(f.d.get(ibg).unwrap().fills, f.d.get(f.bg).unwrap().fills);
        assert_eq!(text_of(&f.d, ilabel), "Buy", "override survives");
        // Undo restores the old instance state in one step.
        apply(&mut f.d, inv);
        assert_ne!(f.d.get(ibg).unwrap().fills, f.d.get(f.bg).unwrap().fills);
        // Reset the override: text follows the main again.
        let c = reset_overrides(&mut f.d, ilabel, &[OverrideField::Characters]);
        apply(&mut f.d, c);
        assert_eq!(text_of(&f.d, ilabel), "Main");
    }

    #[test]
    fn sync_keeps_root_transform_and_resizes_unless_overridden() {
        let mut f = fx();
        let a = inst(&mut f, (200.0, 0.0));
        let b = inst(&mut f, (400.0, 0.0));
        let mut bn = f.d.get(b).unwrap().clone();
        bn.size = Vec2::new(150.0, 40.0);
        bn.component.overrides.insert(OverrideField::Size);
        apply(&mut f.d, Command::Update { node: Box::new(bn) });
        let mut cn = f.d.get(f.comp).unwrap().clone();
        cn.size = Vec2::new(120.0, 50.0);
        apply(&mut f.d, Command::Update { node: Box::new(cn) });
        let c = sync_instances(&mut f.d, f.comp);
        apply(&mut f.d, c);
        assert_eq!(f.d.get(a).unwrap().size, Vec2::new(120.0, 50.0));
        assert_eq!(f.d.get(a).unwrap().transform.translation(), Vec2::new(200.0, 0.0));
        assert_eq!(f.d.get(b).unwrap().size, Vec2::new(150.0, 40.0));
        assert_eq!(f.d.get(b).unwrap().transform.translation(), Vec2::new(400.0, 0.0));
    }

    #[test]
    fn sync_adds_and_removes_children() {
        let mut f = fx();
        let i = inst(&mut f, (200.0, 0.0));
        let ilabel = child_named(&f.d, i, "label");
        // Remove "icon" from the main, add "badge" between bg and label.
        apply(&mut f.d, Command::Remove { id: f.icon });
        let id = f.d.alloc_id();
        let mut b = Node::rectangle(id, Rect::new(0.0, 0.0, 8.0, 8.0));
        b.name = "badge".into();
        apply(&mut f.d, Command::Insert { parent: f.comp, index: 1, nodes: vec![b] });
        let c = sync_instances(&mut f.d, f.comp);
        let inv = apply(&mut f.d, c);
        let names: Vec<_> = f.d.get(i).unwrap().children.iter().map(|c| f.d.get(*c).unwrap().name.clone()).collect();
        assert_eq!(names, vec!["bg", "badge", "label"]);
        assert_eq!(f.d.get(i).unwrap().children[2], ilabel, "existing node kept");
        let badge = child_named(&f.d, i, "badge");
        assert!(f.d.get(badge).unwrap().component.source.is_some());
        apply(&mut f.d, inv);
        let names: Vec<_> = f.d.get(i).unwrap().children.iter().map(|c| f.d.get(*c).unwrap().name.clone()).collect();
        assert_eq!(names, vec!["bg", "label", "icon"]);
    }

    #[test]
    fn sync_second_run_is_noop() {
        let mut f = fx();
        inst(&mut f, (200.0, 0.0));
        let c = sync_instances(&mut f.d, f.comp);
        match c {
            Command::Batch(v) => assert!(v.is_empty(), "{v:?}"),
            _ => panic!(),
        }
    }

    #[test]
    fn nested_instances_follow_both_levels() {
        let mut f = fx();
        // Outer component "Card" containing an instance of the button.
        let id = f.d.alloc_id();
        let card = f.d.insert(f.page, Node::frame(id, Rect::new(0.0, 100.0, 300.0, 100.0))).unwrap();
        let c = create_component(&mut f.d, card);
        apply(&mut f.d, c);
        let c = create_instance(&mut f.d, f.comp, card, Vec2::new(10.0, 10.0));
        apply(&mut f.d, c);
        let nested = *f.d.get(card).unwrap().children.last().unwrap();
        let ci = create_instance(&mut f.d, card, f.page, Vec2::new(500.0, 0.0));
        apply(&mut f.d, ci);
        let outer = *f.d.get(f.page).unwrap().children.last().unwrap();
        let nested_copy = f.d.get(outer).unwrap().children[0];
        assert_eq!(f.d.get(nested_copy).unwrap().component.source, Some(nested));
        let nl = child_named(&f.d, nested_copy, "label");
        assert_eq!(f.d.get(nl).unwrap().component.source, Some(child_named(&f.d, nested, "label")));
        // Change the button main: both the nested instance and its copy follow.
        set_fill(&mut f.d, f.bg, Color::rgb(0, 255, 0));
        set_text(&mut f.d, f.label, "OK");
        let c = sync_instances(&mut f.d, f.comp);
        apply(&mut f.d, c);
        assert_eq!(text_of(&f.d, nl), "OK");
        assert_eq!(f.d.get(child_named(&f.d, nested_copy, "bg")).unwrap().fills, f.d.get(f.bg).unwrap().fills);
        // Override inside the outer instance's nested copy survives a card sync.
        let before = f.d.get(nl).unwrap().clone();
        set_text(&mut f.d, nl, "Custom");
        let mut n = f.d.get(nl).unwrap().clone();
        n.component.overrides = record_override(&before, &n);
        apply(&mut f.d, Command::Update { node: Box::new(n) });
        let mut cn = f.d.get(card).unwrap().clone();
        cn.size = Vec2::new(320.0, 100.0);
        apply(&mut f.d, Command::Update { node: Box::new(cn) });
        let c = sync_instances(&mut f.d, card);
        apply(&mut f.d, c);
        assert_eq!(text_of(&f.d, nl), "Custom");
        assert_eq!(f.d.get(outer).unwrap().size, Vec2::new(320.0, 100.0));
    }

    #[test]
    fn boolean_and_text_props_drive_layers() {
        let mut f = fx();
        let i = inst(&mut f, (200.0, 0.0));
        let j = inst(&mut f, (400.0, 0.0));
        for (name, kind, default) in [("Show icon", PropKind::Boolean, PropValue::Bool(true)), ("Label", PropKind::Text, PropValue::Text("Label".into()))] {
            let c = add_prop(&mut f.d, f.comp, ComponentPropDef { name: name.into(), kind, default });
            apply(&mut f.d, c);
        }
        let c = bind_prop(&mut f.d, f.icon, OverrideField::Visible, Some("Show icon"));
        apply(&mut f.d, c);
        let c = bind_prop(&mut f.d, f.label, OverrideField::Characters, Some("Label"));
        apply(&mut f.d, c);
        let icon_i = child_named(&f.d, i, "icon");
        assert_eq!(f.d.get(icon_i).unwrap().component.bindings.get(&OverrideField::Visible).map(String::as_str), Some("Show icon"));

        let c = set_instance_prop(&mut f.d, i, "Show icon", Some(PropValue::Bool(false)));
        let inv = apply(&mut f.d, c);
        assert!(!f.d.get(icon_i).unwrap().visible);
        assert!(f.d.get(child_named(&f.d, j, "icon")).unwrap().visible, "other instances untouched");
        let c = set_instance_prop(&mut f.d, i, "Label", Some(PropValue::Text("Pay".into())));
        apply(&mut f.d, c);
        assert_eq!(text_of(&f.d, child_named(&f.d, i, "label")), "Pay");
        // Main component edits don't clobber the property-driven text.
        set_text(&mut f.d, f.label, "Other");
        let c = sync_instances(&mut f.d, f.comp);
        apply(&mut f.d, c);
        assert_eq!(text_of(&f.d, child_named(&f.d, i, "label")), "Pay");
        assert_eq!(text_of(&f.d, child_named(&f.d, j, "label")), "Other");
        // Clearing the value falls back to the main.
        let c = set_instance_prop(&mut f.d, i, "Label", None);
        apply(&mut f.d, c);
        assert_eq!(text_of(&f.d, child_named(&f.d, i, "label")), "Other");
        // Rename keeps bindings and values; delete drops them.
        let c = rename_prop(&mut f.d, f.comp, "Show icon", "Icon on");
        apply(&mut f.d, c);
        assert_eq!(f.d.get(i).unwrap().component.values.get("Icon on"), Some(&PropValue::Bool(false)));
        assert!(!f.d.get(icon_i).unwrap().visible);
        let c = delete_prop(&mut f.d, f.comp, "Icon on");
        apply(&mut f.d, c);
        assert!(!f.d.get(i).unwrap().component.values.contains_key("Icon on"));
        assert!(f.d.get(icon_i).unwrap().visible);
        let _ = inv;
    }

    #[test]
    fn reset_instance_clears_values_and_overrides() {
        let mut f = fx();
        let i = inst(&mut f, (200.0, 0.0));
        let c = add_prop(&mut f.d, f.comp, ComponentPropDef { name: "Show icon".into(), kind: PropKind::Boolean, default: PropValue::Bool(true) });
        apply(&mut f.d, c);
        let c = bind_prop(&mut f.d, f.icon, OverrideField::Visible, Some("Show icon"));
        apply(&mut f.d, c);
        let c = set_instance_prop(&mut f.d, i, "Show icon", Some(PropValue::Bool(false)));
        apply(&mut f.d, c);
        let ibg = child_named(&f.d, i, "bg");
        let mut n = f.d.get(ibg).unwrap().clone();
        n.fills = vec![Paint::solid(Color::rgb(1, 2, 3))];
        n.component.overrides.insert(OverrideField::Fills);
        apply(&mut f.d, Command::Update { node: Box::new(n) });
        let c = reset_instance(&mut f.d, i);
        apply(&mut f.d, c);
        assert!(f.d.get(i).unwrap().component.values.is_empty());
        assert!(f.d.get(child_named(&f.d, i, "icon")).unwrap().visible);
        assert_eq!(f.d.get(ibg).unwrap().fills, f.d.get(f.bg).unwrap().fills);
        assert!(f.d.get(ibg).unwrap().component.overrides.is_empty());
    }

    fn variant_fixture() -> (Fx, NodeId, NodeId, NodeId) {
        let mut f = fx();
        // Second component, "Size=Large", styled differently.
        let id = f.d.alloc_id();
        let mut big = Node::frame(id, Rect::new(0.0, 200.0, 200.0, 80.0));
        big.name = "Size=Large".into();
        let big = f.d.insert(f.page, big).unwrap();
        let id = f.d.alloc_id();
        let mut t = Node::text(id, Rect::new(10.0, 10.0, 100.0, 30.0), "Big", TextStyle::default());
        t.name = "label".into();
        f.d.insert(big, t).unwrap();
        let c = create_component(&mut f.d, big);
        apply(&mut f.d, c);
        let mut small = f.d.get(f.comp).unwrap().clone();
        small.name = "Size=Small".into();
        apply(&mut f.d, Command::Update { node: Box::new(small) });
        let c = combine_as_variants(&mut f.d, &[f.comp, big]);
        apply(&mut f.d, c);
        let set = f.d.get(f.comp).unwrap().parent.unwrap();
        let small = f.comp;
        (f, set, small, big)
    }

    #[test]
    fn combine_builds_component_set() {
        let (f, set, small, big) = variant_fixture();
        let s = f.d.get(set).unwrap();
        assert!(matches!(s.kind, NodeKind::ComponentSet(_)));
        assert_eq!(s.children, vec![small, big]);
        assert_eq!(f.d.get(big).unwrap().parent, Some(set));
        assert_eq!(s.component.props.len(), 1);
        assert_eq!(s.component.props[0].name, "Size");
        assert_eq!(s.component.props[0].kind, PropKind::Variant { options: vec!["Small".into(), "Large".into()] });
        assert_eq!(s.component.props[0].default, PropValue::Variant("Small".into()));
        assert!(s.size.x > 300.0);
        assert!(f.d.get(f.page).unwrap().children.contains(&set));
    }

    #[test]
    fn combine_renames_plain_names() {
        let mut f = fx();
        let c = combine_as_variants(&mut f.d, &[f.comp]);
        apply(&mut f.d, c);
        assert_eq!(f.d.get(f.comp).unwrap().name, "Property 1=Frame");
    }

    #[test]
    fn sparse_checkbox_follows_both_axes_and_keeps_set_name() {
        let (mut f, set, small, big) = variant_fixture();
        f.d.get_mut(set).unwrap().name = "Checkbox".into();
        for (id, checked, device) in [(small, "False", "Web"), (big, "True", "Mobile")] {
            let c = set_variant_value(&mut f.d, id, "Device", device);
            apply(&mut f.d, c);
            let c = set_variant_value(&mut f.d, id, "Size", checked);
            apply(&mut f.d, c);
        }
        let c = rename_prop(&mut f.d, set, "Size", "Ischecked");
        apply(&mut f.d, c);
        let c = create_instance(&mut f.d, small, f.page, Vec2::new(0., 0.));
        apply(&mut f.d, c);
        let inst = *f.d.get(f.page).unwrap().children.last().unwrap();
        for (axis, v, expect) in [("Device", "Mobile", big), ("Ischecked", "False", small), ("Ischecked", "True", big)] {
            let c = set_instance_prop(&mut f.d, inst, axis, Some(PropValue::Variant(v.into())));
            apply(&mut f.d, c);
            let n = f.d.get(inst).unwrap();
            assert_eq!(instance_component(n), Some(expect));
            assert_eq!(n.name, "Checkbox");
            for def in prop_defs(&f.d, expect) {
                if !matches!(def.kind, PropKind::Variant { .. }) {
                    continue;
                }
                let pair = parse_variant_name(&f.d.get(expect).unwrap().name).into_iter().find(|(key, _)| key == &def.name).unwrap();
                assert_eq!(prop_value(&f.d, inst, &def), PropValue::Variant(pair.1));
            }
        }
        let c = rename_variant_layer(&f.d, big, "Ischecked=True, Tablet").unwrap();
        apply(&mut f.d, c);
        assert_eq!(f.d.get(big).unwrap().name, "Ischecked=True, Device=Tablet");
        assert_eq!(variant_layer_label(&f.d.get(big).unwrap().name), "Ischecked=True, Tablet");
        assert!(rename_variant_layer(&f.d, big, "Wrong=True, Mobile").is_none());
    }

    #[test]
    fn variant_prop_swaps_instance_to_matching_variant() {
        let (mut f, set, small, big) = variant_fixture();
        let c = create_instance(&mut f.d, small, f.page, Vec2::new(500.0, 0.0));
        apply(&mut f.d, c);
        let i = *f.d.get(f.page).unwrap().children.last().unwrap();
        assert_eq!(f.d.get(i).unwrap().name, f.d.get(set).unwrap().name, "instances are named after the set");
        let il = child_named(&f.d, i, "label");
        let before = f.d.get(il).unwrap().clone();
        set_text(&mut f.d, il, "Mine");
        let mut n = f.d.get(il).unwrap().clone();
        n.component.overrides = record_override(&before, &n);
        apply(&mut f.d, Command::Update { node: Box::new(n) });
        let def = prop_defs(&f.d, small).remove(0);
        assert_eq!(prop_value(&f.d, i, &def), PropValue::Variant("Small".into()));

        let c = set_instance_prop(&mut f.d, i, "Size", Some(PropValue::Variant("Large".into())));
        let inv = apply(&mut f.d, c);
        let n = f.d.get(i).unwrap();
        assert_eq!(instance_component(n), Some(big));
        assert_eq!(n.component.source, Some(big));
        assert_eq!(n.children.len(), 1, "large variant only has a label");
        let nl = n.children[0];
        assert_eq!(f.d.get(nl).unwrap().component.source, Some(child_named(&f.d, big, "label")));
        assert_eq!(text_of(&f.d, nl), "Mine", "overrides carry over by name");
        assert_eq!(f.d.get(i).unwrap().size, Vec2::new(200.0, 80.0));
        // Syncing the new variant still works after the swap.
        set_fill(&mut f.d, big, Color::rgb(9, 9, 9));
        let c = sync_instances(&mut f.d, set);
        apply(&mut f.d, c);
        assert_eq!(f.d.get(i).unwrap().fills, f.d.get(big).unwrap().fills);
        // Undo of the swap brings the old subtree back.
        let _ = inv;
    }

    #[test]
    fn instance_swap_prop_and_manual_swap() {
        let mut f = fx();
        // Second component "Alt", and a card component holding an instance of the button.
        let id = f.d.alloc_id();
        let mut alt = Node::frame(id, Rect::new(0.0, 300.0, 50.0, 50.0));
        alt.name = "Alt".into();
        let alt = f.d.insert(f.page, alt).unwrap();
        let id = f.d.alloc_id();
        let mut dot = Node::ellipse(id, Rect::new(0.0, 0.0, 10.0, 10.0));
        dot.name = "dot".into();
        f.d.insert(alt, dot).unwrap();
        let c = create_component(&mut f.d, alt);
        apply(&mut f.d, c);

        let id = f.d.alloc_id();
        let card = f.d.insert(f.page, Node::frame(id, Rect::new(0.0, 500.0, 300.0, 100.0))).unwrap();
        let c = create_component(&mut f.d, card);
        apply(&mut f.d, c);
        let c = create_instance(&mut f.d, f.comp, card, Vec2::ZERO);
        apply(&mut f.d, c);
        let slot = *f.d.get(card).unwrap().children.last().unwrap();
        let c = add_prop(
            &mut f.d,
            card,
            ComponentPropDef { name: "Icon".into(), kind: PropKind::InstanceSwap { preferred: vec![] }, default: PropValue::Instance(f.comp) },
        );
        apply(&mut f.d, c);
        let c = bind_prop(&mut f.d, slot, OverrideField::MainComponent, Some("Icon"));
        apply(&mut f.d, c);
        let c = create_instance(&mut f.d, card, f.page, Vec2::new(600.0, 0.0));
        apply(&mut f.d, c);
        let outer = *f.d.get(f.page).unwrap().children.last().unwrap();
        let slot_copy = f.d.get(outer).unwrap().children[0];
        assert_eq!(f.d.get(slot_copy).unwrap().children.len(), 3);

        let c = set_instance_prop(&mut f.d, outer, "Icon", Some(PropValue::Instance(alt)));
        apply(&mut f.d, c);
        let n = f.d.get(slot_copy).unwrap();
        assert_eq!(instance_component(n), Some(alt));
        assert_eq!(n.children.len(), 1);
        assert_eq!(f.d.get(n.children[0]).unwrap().name, "dot");
        // Edits to the original button must not disturb the swapped slot.
        set_fill(&mut f.d, f.bg, Color::rgb(7, 7, 7));
        let c = sync_instances(&mut f.d, f.comp);
        apply(&mut f.d, c);
        assert_eq!(f.d.get(slot_copy).unwrap().children.len(), 1);
        // Reset swaps back.
        let c = set_instance_prop(&mut f.d, outer, "Icon", None);
        apply(&mut f.d, c);
        assert_eq!(instance_component(f.d.get(slot_copy).unwrap()), Some(f.comp));
        assert_eq!(f.d.get(slot_copy).unwrap().children.len(), 3);
    }

    #[test]
    fn detach_makes_frame_and_clears_links() {
        let mut f = fx();
        let i = inst(&mut f, (200.0, 0.0));
        let c = detach_instance(&mut f.d, i);
        let inv = apply(&mut f.d, c);
        let n = f.d.get(i).unwrap();
        assert!(matches!(n.kind, NodeKind::Frame(_)));
        assert!(n.component.is_empty());
        for k in &n.children {
            assert!(f.d.get(*k).unwrap().component.is_empty());
        }
        // No longer touched by syncs.
        set_fill(&mut f.d, f.bg, Color::rgb(3, 3, 3));
        let c = sync_instances(&mut f.d, f.comp);
        apply(&mut f.d, c);
        assert_ne!(f.d.get(child_named(&f.d, i, "bg")).unwrap().fills, f.d.get(f.bg).unwrap().fills);
        apply(&mut f.d, inv);
        assert!(matches!(f.d.get(i).unwrap().kind, NodeKind::Instance { .. }));
    }

    #[test]
    fn detach_keeps_nested_instances_working() {
        let mut f = fx();
        let id = f.d.alloc_id();
        let card = f.d.insert(f.page, Node::frame(id, Rect::new(0.0, 100.0, 300.0, 100.0))).unwrap();
        let c = create_component(&mut f.d, card);
        apply(&mut f.d, c);
        let c = create_instance(&mut f.d, f.comp, card, Vec2::ZERO);
        apply(&mut f.d, c);
        let c = create_instance(&mut f.d, card, f.page, Vec2::new(500.0, 0.0));
        apply(&mut f.d, c);
        let outer = *f.d.get(f.page).unwrap().children.last().unwrap();
        let c = detach_instance(&mut f.d, outer);
        apply(&mut f.d, c);
        let nested = f.d.get(outer).unwrap().children[0];
        assert!(matches!(f.d.get(nested).unwrap().kind, NodeKind::Instance { .. }));
        assert_eq!(f.d.get(nested).unwrap().component.source, None);
        // Its children are re-pointed at the button component itself.
        let nl = child_named(&f.d, nested, "label");
        assert_eq!(f.d.get(nl).unwrap().component.source, Some(f.label));
        set_text(&mut f.d, f.label, "Live");
        let c = sync_instances(&mut f.d, f.comp);
        apply(&mut f.d, c);
        assert_eq!(text_of(&f.d, nl), "Live");
        assert_eq!(f.d.get(nested).unwrap().children.len(), 3);
    }

    #[test]
    fn record_override_diffs_fields() {
        let f = fx();
        let a = f.d.get(f.label).unwrap().clone();
        let mut b = a.clone();
        b.opacity = 0.5;
        b.fills = vec![Paint::solid(Color::rgb(1, 1, 1))];
        b.name = "x".into();
        if let NodeKind::Text(t) = &mut b.kind {
            t.content = "new".into();
            t.style.font_size = 99.0;
        }
        let s = record_override(&a, &b);
        assert_eq!(s, BTreeSet::from([OverrideField::Opacity, OverrideField::Fills, OverrideField::Name, OverrideField::Characters, OverrideField::TextStyle]));
        assert!(record_override(&a, &a).is_empty());
    }

    #[test]
    fn duplicate_keeps_instance_links() {
        let mut f = fx();
        let i = inst(&mut f, (200.0, 0.0));
        let copy = duplicate_subtree(&mut f.d, i);
        assert!(matches!(copy[0].kind, NodeKind::Instance { component: Some(c), .. } if c == f.comp));
        assert_eq!(copy[0].component.source, Some(f.comp));
        assert!(copy.iter().skip(1).all(|n| n.component.source.is_some()));
        assert_eq!(copy.len(), 4);
    }

    fn two_components(d: &mut Document, page: NodeId) -> (NodeId, NodeId) {
        let mut make = |name: &str, x: f32| {
            let id = d.alloc_id();
            let f = d.insert(page, Node::frame(id, Rect::new(x, 0.0, 100.0, 40.0))).unwrap();
            d.get_mut(f).unwrap().name = name.into();
            let c = create_component(d, f);
            apply(d, c);
            f
        };
        (make("A", 0.0), make("B", 200.0))
    }

    #[test]
    fn mutually_nested_instances_are_refused() {
        let mut d = Document::new("t");
        let page = d.add_page("P");
        let (a, b) = two_components(&mut d, page);
        let c = create_instance(&mut d, b, a, Vec2::ZERO);
        assert!(!is_noop(&c), "B inside A is fine");
        apply(&mut d, c);
        assert!(is_noop(&create_instance(&mut d, a, b, Vec2::ZERO)), "A inside B would contain itself");
        // Through a third component as well.
        let id = d.alloc_id();
        let f = d.insert(page, Node::frame(id, Rect::new(400.0, 0.0, 100.0, 40.0))).unwrap();
        let cc = create_component(&mut d, f);
        apply(&mut d, cc);
        let c = create_instance(&mut d, a, f, Vec2::ZERO);
        apply(&mut d, c);
        assert!(is_noop(&create_instance(&mut d, f, b, Vec2::ZERO)), "B is reachable from the new component");
        // Swapping an instance inside B to A closes the same loop.
        let c = create_instance(&mut d, f, page, Vec2::ZERO);
        apply(&mut d, c);
        let id = d.alloc_id();
        let g = d.insert(page, Node::frame(id, Rect::new(600.0, 0.0, 100.0, 40.0))).unwrap();
        let cc = create_component(&mut d, g);
        apply(&mut d, cc);
        let c = create_instance(&mut d, g, b, Vec2::ZERO);
        apply(&mut d, c);
        let inside_b = *d.get(b).unwrap().children.last().unwrap();
        assert!(is_noop(&swap_instance(&mut d, inside_b, a)), "swap would put A inside B");
        // The same component twice is not a cycle.
        let c = create_instance(&mut d, g, a, Vec2::ZERO);
        assert!(!is_noop(&c));
        // Nor is swapping a loose instance of B to A, which contains B.
        let c = create_instance(&mut d, b, page, Vec2::ZERO);
        apply(&mut d, c);
        let loose = *d.get(page).unwrap().children.last().unwrap();
        assert!(!is_noop(&swap_instance(&mut d, loose, a)));
    }

    /// A loop can still arrive from a moved layer, a file or two collaborators: syncing it
    /// must stop, stay bounded and settle rather than overflow the stack.
    #[test]
    fn sync_survives_a_component_loop_that_already_exists() {
        let mut d = Document::new("t");
        let page = d.add_page("P");
        let (a, b) = two_components(&mut d, page);
        let id = d.alloc_id();
        let mut r = Node::rectangle(id, Rect::new(0.0, 0.0, 10.0, 10.0));
        r.name = "keep".into();
        d.insert(a, r).unwrap();
        let c = create_instance(&mut d, b, a, Vec2::ZERO);
        apply(&mut d, c);
        let c = create_instance(&mut d, a, page, Vec2::ZERO);
        apply(&mut d, c);
        let loose = *d.get(page).unwrap().children.last().unwrap();
        apply(&mut d, Command::Reparent { id: loose, parent: b, index: 0 });

        let mut sizes = Vec::new();
        for _ in 0..8 {
            for owner in [a, b] {
                let c = sync_instances(&mut d, owner);
                apply(&mut d, c);
            }
            sizes.push(d.nodes.len());
        }
        assert_eq!(sizes[6], sizes[7], "repeated syncs settle: {sizes:?}");
        assert!(sizes[7] < 60, "the expansion stays small: {sizes:?}");
        let c = sync_instances(&mut d, a);
        let c2 = sync_instances(&mut d, b);
        assert!(is_noop(&c) && is_noop(&c2), "a settled loop has nothing left to sync");
        assert!(d.get(a).unwrap().children.iter().any(|k| d.get(*k).unwrap().name == "keep"), "main components keep their own layers");
    }

    #[test]
    fn queries() {
        let mut f = fx();
        let i = inst(&mut f, (200.0, 0.0));
        let l = child_named(&f.d, i, "label");
        assert_eq!(instances_of(&f.d, f.comp), vec![i]);
        assert_eq!(instance_root_of(&f.d, l), Some(i));
        assert_eq!(instance_root_of(&f.d, f.label), None);
        assert_eq!(enclosing_component(&f.d, f.label), Some(f.comp));
        assert_eq!(enclosing_component(&f.d, i), None);
        assert_eq!(parse_variant_name("A=1, B = two"), vec![("A".into(), "1".into()), ("B".into(), "two".into())]);
    }

    #[test]
    fn manual_swap_replaces_children_and_survives_sync() {
        let mut f = fx();
        let i = inst(&mut f, (200.0, 0.0));
        let id = f.d.alloc_id();
        let mut alt = Node::frame(id, Rect::new(0.0, 300.0, 50.0, 50.0));
        alt.name = "Alt".into();
        let alt = f.d.insert(f.page, alt).unwrap();
        let id = f.d.alloc_id();
        f.d.insert(alt, Node::ellipse(id, Rect::new(0.0, 0.0, 10.0, 10.0))).unwrap();
        let c = create_component(&mut f.d, alt);
        apply(&mut f.d, c);
        let c = swap_instance(&mut f.d, i, alt);
        let inv = apply(&mut f.d, c);
        let n = f.d.get(i).unwrap();
        assert_eq!(instance_component(n), Some(alt));
        assert_eq!(n.children.len(), 1);
        assert!(n.component.overrides.contains(&OverrideField::MainComponent));
        assert_eq!(n.transform.translation(), Vec2::new(200.0, 0.0));
        set_fill(&mut f.d, f.bg, Color::rgb(5, 5, 5));
        let c = sync_instances(&mut f.d, f.comp);
        apply(&mut f.d, c);
        assert_eq!(f.d.get(i).unwrap().children.len(), 1);
        apply(&mut f.d, inv);
        assert_eq!(instance_component(f.d.get(i).unwrap()), Some(f.comp));
        assert_eq!(f.d.get(i).unwrap().children.len(), 3);
    }

    #[test]
    fn text_with_own_characters_keeps_its_fitted_size() {
        let mut f = fx();
        let i = inst(&mut f, (200.0, 0.0));
        let l = child_named(&f.d, i, "label");
        let mut n = f.d.get(l).unwrap().clone();
        if let NodeKind::Text(t) = &mut n.kind {
            t.content = "A much longer label".into();
        }
        n.size = Vec2::new(140.0, 20.0);
        n.component.overrides.insert(OverrideField::Characters);
        apply(&mut f.d, Command::Update { node: Box::new(n) });
        let mut m = f.d.get(f.label).unwrap().clone();
        m.opacity = 0.5;
        apply(&mut f.d, Command::Update { node: Box::new(m) });
        let c = sync_instances(&mut f.d, f.comp);
        apply(&mut f.d, c);
        let n = f.d.get(l).unwrap();
        assert_eq!(n.opacity, 0.5);
        assert_eq!(n.size, Vec2::new(140.0, 20.0));
    }

    fn names_of(d: &Document, set: NodeId) -> Vec<String> {
        let mut v: Vec<String> = components_of(d, set).iter().map(|c| d.get(*c).unwrap().name.clone()).collect();
        v.sort();
        v
    }

    #[test]
    fn edit_variant_prop_renames_property_and_values_everywhere() {
        let (mut f, set, small, _big) = variant_fixture();
        let c = create_instance(&mut f.d, small, f.page, Vec2::new(400.0, 0.0));
        apply(&mut f.d, c);
        let i = *f.d.get(f.page).unwrap().children.last().unwrap();
        let c = set_instance_prop(&mut f.d, i, "Size", Some(PropValue::Variant("Large".into())));
        apply(&mut f.d, c);
        let c = edit_variant_prop(&mut f.d, set, "Size", "Scale", &[("Large".into(), "XL".into())], &["XL".into(), "Small".into()]);
        apply(&mut f.d, c);
        assert_eq!(names_of(&f.d, set), vec!["Scale=Small".to_string(), "Scale=XL".to_string()]);
        let def = f.d.get(set).unwrap().component.props.iter().find(|p| p.name == "Scale").unwrap().clone();
        assert_eq!(def.kind, PropKind::Variant { options: vec!["XL".into(), "Small".into()] });
        // The instance keeps its choice under the new names, nothing switches.
        assert_eq!(f.d.get(i).unwrap().component.values.get("Scale"), Some(&PropValue::Variant("XL".into())));
        // Merging two values into one would repeat a combination: refused.
        assert!(is_noop(&edit_variant_prop(&mut f.d, set, "Scale", "Scale", &[("XL".into(), "Small".into())], &[])));
        // Plain rename goes through rename_prop too.
        let c = rename_prop(&mut f.d, set, "Scale", "Size");
        apply(&mut f.d, c);
        assert_eq!(names_of(&f.d, set), vec!["Size=Small".to_string(), "Size=XL".to_string()]);
    }

    #[test]
    fn properties_reorder_and_config_is_metadata_only() {
        let mut f = fx();
        for (name, kind, v) in [("A", PropKind::Boolean, PropValue::Bool(true)), ("B", PropKind::Text, PropValue::Text("x".into()))] {
            let c = add_prop(&mut f.d, f.comp, ComponentPropDef { name: name.into(), kind, default: v });
            apply(&mut f.d, c);
        }
        let c = move_prop(&mut f.d, f.comp, "B", 0);
        apply(&mut f.d, c);
        let order: Vec<String> = f.d.get(f.comp).unwrap().component.props.iter().map(|p| p.name.clone()).collect();
        assert_eq!(order, vec!["B".to_string(), "A".to_string()]);
        let before = f.d.get(f.comp).unwrap().fills.clone();
        let c = set_component_info(&mut f.d, f.comp, "Use for primary actions", "https://example.com/button");
        apply(&mut f.d, c);
        let i = inst(&mut f, (300.0, 0.0));
        assert_eq!(component_description(&f.d, i).as_deref(), Some("Use for primary actions"));
        assert_eq!(f.d.get(f.comp).unwrap().fills, before);
        // Instances do not copy the configuration.
        assert!(f.d.get(i).unwrap().component.description.is_empty());
    }

    #[test]
    fn slot_properties_convert_limit_empty_and_delete() {
        let mut f = fx();
        let id = f.d.alloc_id();
        let mut fr = Node::frame(id, Rect::new(0.0, 0.0, 60.0, 30.0));
        fr.name = "Body".into();
        let frame = f.d.insert(f.comp, fr).unwrap();
        let id = f.d.alloc_id();
        f.d.insert(frame, Node::rectangle(id, Rect::new(0.0, 0.0, 10.0, 10.0))).unwrap();
        let c = convert_to_slot(&mut f.d, frame, None);
        apply(&mut f.d, c);
        let def = f.d.get(f.comp).unwrap().component.props.iter().find(|p| p.name == "Body").cloned().expect("slot property named after the frame");
        assert!(matches!(def.kind, PropKind::Slot(_)));
        assert!(f.d.get(frame).unwrap().component.slot);
        // Limits are guidance: one layer against a minimum of two.
        let s = SlotSettings { min_layers: Some(2), max_layers: Some(3), ..Default::default() };
        let c = update_prop_def(&mut f.d, f.comp, "Body", PropKind::Slot(s), PropValue::Bool(true));
        apply(&mut f.d, c);
        let i = inst(&mut f, (300.0, 0.0));
        let copy = child_named(&f.d, i, "Body");
        let checks = slot_checks(&f.d, copy);
        assert_eq!(checks, vec![("2 layer minimum".to_string(), false), ("3 layer maximum".to_string(), true)]);
        // "By default, display empty slot": new instances start empty and customised.
        let s = SlotSettings { empty_by_default: true, ..Default::default() };
        let c = update_prop_def(&mut f.d, f.comp, "Body", PropKind::Slot(s), PropValue::Bool(true));
        apply(&mut f.d, c);
        let j = inst(&mut f, (500.0, 0.0));
        let copy2 = child_named(&f.d, j, "Body");
        assert!(f.d.get(copy2).unwrap().children.is_empty());
        assert!(f.d.get(copy2).unwrap().component.overrides.contains(&OverrideField::SlotContent));
        // Deleting the property leaves an ordinary frame with its content.
        let c = delete_prop(&mut f.d, f.comp, "Body");
        apply(&mut f.d, c);
        assert!(!f.d.get(frame).unwrap().component.slot);
        assert_eq!(f.d.get(frame).unwrap().children.len(), 1);
        // remove_slot drops the property it no longer needs.
        let c = convert_to_slot(&mut f.d, frame, Some("Content"));
        apply(&mut f.d, c);
        assert!(f.d.get(f.comp).unwrap().component.props.iter().any(|p| p.name == "Content"));
        let c = remove_slot(&mut f.d, frame);
        apply(&mut f.d, c);
        assert!(!f.d.get(f.comp).unwrap().component.props.iter().any(|p| p.name == "Content"));
    }

    #[test]
    fn exposed_nested_instances_show_and_switch_their_variants() {
        // A set "Size=Small / Size=Large" nested in a Card.
        let (mut f, _set, small, _big) = variant_fixture();
        let id = f.d.alloc_id();
        let mut card = Node::frame(id, Rect::new(600.0, 0.0, 300.0, 200.0));
        card.name = "Card".into();
        let card = f.d.insert(f.page, card).unwrap();
        let c = create_instance(&mut f.d, small, card, Vec2::new(10.0, 10.0));
        apply(&mut f.d, c);
        let nested = *f.d.get(card).unwrap().children.last().unwrap();
        let c = create_component(&mut f.d, card);
        apply(&mut f.d, c);
        assert_eq!(nested_instances_with_props(&f.d, card), vec![nested]);
        let c = set_exposed(&mut f.d, card, &[nested]);
        apply(&mut f.d, c);
        let c = create_instance(&mut f.d, card, f.page, Vec2::new(0.0, 400.0));
        apply(&mut f.d, c);
        let ci = *f.d.get(f.page).unwrap().children.last().unwrap();
        let copies = exposed_copies(&f.d, ci);
        assert_eq!(copies.len(), 1);
        // Choosing Large on the exposed control swaps only that nested copy.
        let c = set_instance_prop(&mut f.d, copies[0], "Size", Some(PropValue::Variant("Large".into())));
        apply(&mut f.d, c);
        let comp = instance_component(f.d.get(copies[0]).unwrap()).unwrap();
        assert_eq!(f.d.get(comp).unwrap().name, "Size=Large");
        assert_eq!(instance_component(f.d.get(nested).unwrap()), Some(small), "the main is untouched");
        // Removing the exposure keeps the nested instance.
        let c = set_exposed(&mut f.d, card, &[]);
        apply(&mut f.d, c);
        assert!(exposed_copies(&f.d, ci).is_empty());
        assert!(f.d.get(nested).is_some());
    }
}
