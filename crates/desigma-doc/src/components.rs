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
    s: Document,
    cmds: Vec<Command>,
    /// Components that enclose the node `sync_pair` is at.
    expanding: BTreeSet<NodeId>,
}

impl Ctx {
    fn new(doc: &Document) -> Self {
        Ctx {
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

/// The component set containing the variant `id`, if `id` is a variant.
pub fn variant_set(doc: &Document, id: NodeId) -> Option<NodeId> {
    let node = doc.get(id)?;
    if !matches!(node.kind, NodeKind::Component(_)) {
        return None;
    }
    node.parent.filter(|parent| matches!(doc.get(*parent).map(|p| &p.kind), Some(NodeKind::ComponentSet(_))))
}

/// Finds the variant in `set` whose property values match `values` exactly.
pub fn find_variant(doc: &Document, set: NodeId, values: &[(String, String)]) -> Option<NodeId> {
    components_of(doc, set).into_iter().find(|id| {
        doc.get(*id).is_some_and(|node| {
            let actual: BTreeMap<_, _> = parse_variant_name(&node.name).into_iter().collect();
            let wanted: BTreeMap<_, _> = values.iter().cloned().collect();
            actual == wanted
        })
    })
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

/// The variant component `instance` would show after setting variant property
/// `name` to `option`, keeping its other explicit variant values.
fn variant_for_value(doc: &Document, instance: NodeId, name: &str, option: &str) -> Option<NodeId> {
    let node = doc.get(instance)?;
    let component = doc.get(instance_component(node)?)?;
    let set = doc.get(component.parent?).filter(|p| matches!(p.kind, NodeKind::ComponentSet(_)))?;
    let mut want = parse_variant_name(&component.name);
    for def in &set.component.props {
        if matches!(def.kind, PropKind::Variant { .. }) {
            if let Some(PropValue::Variant(v)) = node.component.values.get(&def.name) {
                match want.iter_mut().find(|(k, _)| *k == def.name) {
                    Some(slot) => slot.1 = v.clone(),
                    None => want.push((def.name.clone(), v.clone())),
                }
            }
        }
    }
    match want.iter_mut().find(|(k, _)| k == name) {
        Some(slot) => slot.1 = option.to_string(),
        None => want.push((name.to_string(), option.to_string())),
    }
    set.children
        .iter()
        .copied()
        .find(|k| doc.get(*k).is_some_and(|n| matches!(n.kind, NodeKind::Component(_)) && same_variant(&parse_variant_name(&n.name), &want)))
}

fn copy_overridden(from: &Node, to: &mut Node, fields: &BTreeSet<OverrideField>) {
    for f in fields {
        copy_field(*f, from, to);
    }
    to.component.overrides.extend(fields.iter().copied());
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
        OverrideField::MainComponent => {}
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

/// Rebuilds the children of instance `i` from `new_comp`, carrying overrides
/// over to nodes with the same name path.
fn swap_main(c: &mut Ctx, i: NodeId, new_comp: NodeId) {
    let Some(inode) = c.s.get(i).cloned() else { return };
    // Snapshot overridden descendants by name path.
    let mut carried: Vec<(Vec<String>, Node)> = Vec::new();
    fn collect(d: &Document, id: NodeId, path: &mut Vec<String>, out: &mut Vec<(Vec<String>, Node)>) {
        let Some(n) = d.get(id) else { return };
        for k in &n.children {
            let Some(kn) = d.get(*k) else { continue };
            path.push(kn.name.clone());
            if !kn.component.overrides.is_empty() {
                out.push((path.clone(), kn.clone()));
            }
            collect(d, *k, path, out);
            path.pop();
        }
    }
    collect(&c.s, i, &mut Vec::new(), &mut carried);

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

    // Re-apply carried overrides by path.
    let mut by_path: BTreeMap<Vec<String>, NodeId> = BTreeMap::new();
    fn index(d: &Document, id: NodeId, path: &mut Vec<String>, out: &mut BTreeMap<Vec<String>, NodeId>) {
        let Some(n) = d.get(id) else { return };
        for k in &n.children {
            let Some(kn) = d.get(*k) else { continue };
            path.push(kn.name.clone());
            out.entry(path.clone()).or_insert(*k);
            index(d, *k, path, out);
            path.pop();
        }
    }
    index(&c.s, i, &mut Vec::new(), &mut by_path);
    for (path, old) in carried {
        let Some(&nid) = by_path.get(&path) else { continue };
        let Some(mut nn) = c.s.get(nid).cloned() else { continue };
        if std::mem::discriminant(&nn.kind) != std::mem::discriminant(&old.kind) {
            continue;
        }
        let fields: BTreeSet<_> = old.component.overrides.iter().copied().filter(|f| *f != OverrideField::MainComponent).collect();
        copy_overridden(&old, &mut nn, &fields);
        c.update(nn);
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
        if top {
            if let Some(v) = variant_target(&c.s, &inode) {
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
    // Refuse values that would put a component inside itself. Instances that
    // already carry the value keep it; only the new value is dropped.
    if let Some(PropValue::Instance(target)) = &value {
        if let Some(component) = doc.get(instance).and_then(instance_component) {
            if component == *target || bound_swap_would_nest(doc, component, name, *target) {
                return nothing();
            }
        }
    }
    if let Some(PropValue::Variant(option)) = &value {
        if let Some(target) = variant_for_value(doc, instance, name, option) {
            if would_nest_in_itself(doc, target, doc.get(instance).and_then(|n| n.parent)) {
                return nothing();
            }
        }
    }
    let mut c = Ctx::new(doc);
    if let Some(mut n) = c.s.get(instance).cloned() {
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
    // A main-component binding only makes sense on an instance root: applying
    // it swaps that node's subtree, which would destroy an ordinary layer.
    if let Some(p) = prop {
        if field == OverrideField::MainComponent && (!matches!(n.kind, NodeKind::Instance { .. }) || main_binding_error(&c.s, node, p).is_some()) {
            return nothing();
        }
    }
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
        if let Some(p) = prop {
            // The binding takes the property's default immediately; instances
            // without an explicit value mirror the main through the sync.
            if let Some(def) = prop_defs(&c.s, comp).into_iter().find(|def| def.name == p) {
                apply_property_default(&mut c, owner, p, &def.default);
            }
        }
        sync_component(&mut c, owner);
    }
    c.finish(doc)
}

// ---------------------------------------------------------------------------
// Variants
// ---------------------------------------------------------------------------

const VARIANT_PAD: f32 = 24.0;
const VARIANT_GAP: f32 = 16.0;

/// Grid positions and set size for the given variant sizes.
fn variant_grid(sizes: &[Vec2], cols: usize) -> (Vec<(f32, f32)>, Vec2) {
    let cols = cols.max(1);
    let (mut x, mut y, mut row_h, mut max_x) = (VARIANT_PAD, VARIANT_PAD, 0.0f32, 0.0f32);
    let mut positions = Vec::with_capacity(sizes.len());
    for (index, size) in sizes.iter().enumerate() {
        if index > 0 && index % cols == 0 {
            x = VARIANT_PAD;
            y += row_h + VARIANT_GAP;
            row_h = 0.0;
        }
        positions.push((x, y));
        x += size.x + VARIANT_GAP;
        max_x = max_x.max(x - VARIANT_GAP);
        row_h = row_h.max(size.y);
    }
    (positions, Vec2::new(max_x + VARIANT_PAD, y + row_h + VARIANT_PAD))
}

/// Groups components into a new component set (Figma "Combine as variants").
/// Components whose name is not `Prop=Value` become `Property 1=<name>`; the
/// set gets a Variant property definition per distinct property and the
/// variants are laid out in a grid.
pub fn combine_as_variants(doc: &mut Document, components: &[NodeId]) -> Command {
    combine_as_variants_with_name(doc, components, None)
}

/// Like [`combine_as_variants`], with an optional name for the new set.
pub fn combine_as_variants_with_name(doc: &mut Document, components: &[NodeId], name: Option<&str>) -> Command {
    // A component that already is a variant cannot become a variant of a new
    // set: that would nest a set inside itself.
    let comps: Vec<NodeId> = components
        .iter()
        .copied()
        .filter(|c| matches!(doc.get(*c).map(|n| &n.kind), Some(NodeKind::Component(_))))
        .filter(|c| variant_set(doc, *c).is_none())
        .collect();
    // Combining a component with its own ancestor cannot work: the set would
    // be inserted into the ancestor and then the ancestor moved into it.
    if comps.iter().enumerate().any(|(i, a)| comps.iter().skip(i + 1).any(|b| doc.is_ancestor(*a, *b) || doc.is_ancestor(*b, *a))) {
        return nothing();
    }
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
    let sizes: Vec<Vec2> = comps.iter().map(|id| doc.get(*id).unwrap().size).collect();
    let (pos, set_size) = variant_grid(&sizes, cols);
    let origin = doc.get(first).unwrap().transform.translation();

    let sid = doc.alloc_id();
    let mut set = Node::new(sid, NodeKind::ComponentSet(FrameProps::default()));
    let base = doc.get(first).unwrap().name.clone();
    set.name = name.map(str::to_string).unwrap_or_else(|| if parse_variant_name(&base).is_empty() { base } else { "Component set".to_string() });
    set.transform = Affine::translate(origin.x, origin.y);
    set.size = set_size;
    set.fills = Vec::new();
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

/// How `add_variant` obtains the new variant's content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddVariantMode {
    /// Duplicate the source component; the source and its instances stay put.
    Copy,
    /// Move a standalone main component into the set.
    Move,
}

fn component_error(message: impl Into<String>) -> DocError {
    DocError::InvalidComponent(message.into())
}

fn variant_defs(set: &Node) -> Vec<ComponentPropDef> {
    set.component.props.iter().filter(|def| matches!(def.kind, PropKind::Variant { .. })).cloned().collect()
}

/// Resolves a property map against the set's variant dimensions. The result is
/// ordered by the set definition, so the generated variant name is canonical.
fn resolve_variant_values(set: &Node, values: &[(String, String)]) -> Result<Vec<(String, String)>, DocError> {
    let defs = variant_defs(set);
    if defs.is_empty() {
        return Err(component_error("component set has no variant properties"));
    }
    let mut supplied = BTreeMap::new();
    for (name, value) in values {
        let name = name.trim();
        let value = value.trim();
        if name.is_empty() || value.is_empty() {
            return Err(component_error("variant property names and values must not be empty"));
        }
        if value.contains(',') || value.contains('=') {
            return Err(component_error(format!("variant value '{value}' cannot contain ',' or '='")));
        }
        if supplied.insert(name.to_string(), value.to_string()).is_some() {
            return Err(component_error(format!("variant property '{name}' appears more than once")));
        }
    }
    let mut ordered = Vec::with_capacity(defs.len());
    for def in defs {
        let Some(value) = supplied.remove(&def.name) else {
            return Err(component_error(format!("missing variant property '{}'", def.name)));
        };
        ordered.push((def.name, value));
    }
    if let Some(extra) = supplied.keys().next() {
        return Err(component_error(format!("unknown variant property '{extra}'")));
    }
    Ok(ordered)
}

fn ensure_variant_options(set: &mut Node, values: &[(String, String)]) -> bool {
    let mut changed = false;
    for (name, value) in values {
        if let Some(def) = set.component.props.iter_mut().find(|def| def.name == name.as_str()) {
            if let PropKind::Variant { options } = &mut def.kind {
                if !options.iter().any(|option| option == value) {
                    options.push(value.clone());
                    changed = true;
                }
            }
        }
    }
    changed
}

/// Lays the set's variants out as a grid, matching the one-shot combine rules.
/// The scratch document must already contain every variant and its final size.
fn layout_variant_set(c: &mut Ctx, set: NodeId) {
    let Some(set_node) = c.s.get(set).cloned() else { return };
    let defs = variant_defs(&set_node);
    let variants = components_of(&c.s, set);
    if variants.is_empty() {
        return;
    }
    let cols = if defs.len() > 1 {
        defs.last()
            .and_then(|def| match &def.kind {
                PropKind::Variant { options } => Some(options.len()),
                _ => None,
            })
            .unwrap_or(1)
            .max(1)
    } else {
        variants.len()
    };
    let sizes: Vec<Vec2> = variants.iter().filter_map(|id| c.s.get(*id).map(|node| node.size)).collect();
    let (positions, set_size) = variant_grid(&sizes, cols);
    for (id, (x, y)) in variants.iter().zip(positions) {
        let Some(mut node) = c.s.get(*id).cloned() else { continue };
        node.transform = Affine::translate(x, y);
        c.update(node);
    }
    if let Some(mut node) = c.s.get(set).cloned() {
        node.size = set_size;
        c.update(node);
    }
}

/// Adds a variant to an existing set. `values` must cover every variant
/// property the set currently exposes. The returned command also relayouts the
/// set and synchronizes its instances; the id is the new variant's, resolved
/// against the pre-command document.
pub fn add_variant(doc: &mut Document, set: NodeId, source: NodeId, mode: AddVariantMode, values: &[(String, String)]) -> Result<(Command, NodeId), DocError> {
    let set_node = doc.get(set).ok_or(DocError::NotFound(set))?;
    if !matches!(set_node.kind, NodeKind::ComponentSet(_)) {
        return Err(component_error("target is not a component set"));
    }
    let source_node = doc.get(source).ok_or(DocError::NotFound(source))?;
    if !matches!(source_node.kind, NodeKind::Component(_)) {
        return Err(component_error("source must be a main component"));
    }
    if source_node.component.source.is_some() {
        return Err(component_error("source must be a main component, not a mirrored layer"));
    }
    if mode == AddVariantMode::Move {
        if source_node.parent.is_none() {
            return Err(component_error("source has no parent"));
        }
        if variant_set(doc, source).is_some() {
            return Err(component_error("moving a variant out of its component set is not supported"));
        }
        if would_nest_in_itself(doc, source, Some(set)) {
            return Err(component_error("source contains the target component set"));
        }
    }
    let ordered = resolve_variant_values(set_node, values)?;
    let name = variant_name(&ordered);
    let new_values: Vec<(String, String)> = ordered.clone();
    if components_of(doc, set).into_iter().any(|component| same_variant(&parse_variant_name(&doc.get(component).unwrap().name), &new_values)) {
        return Err(component_error(format!("a variant with the values '{name}' already exists")));
    }

    let mut c = Ctx::new(doc);
    let new_id = match mode {
        AddVariantMode::Copy => {
            let mut nodes = copy_tree(&mut c.s, source, false);
            let Some(root) = nodes.first_mut() else { return Err(component_error("source component could not be copied")) };
            let id = root.id;
            root.name = name;
            root.component.source = None;
            root.component.overrides.clear();
            root.component.values.clear();
            let index = c.s.get(set).map(|node| node.children.len()).unwrap_or(0);
            c.push(Command::Insert { parent: set, index, nodes });
            id
        }
        AddVariantMode::Move => {
            let index = c.s.get(set).map(|node| node.children.len()).unwrap_or(0);
            c.push(Command::Reparent { id: source, parent: set, index });
            if let Some(mut node) = c.s.get(source).cloned() {
                node.name = name;
                c.update(node);
            }
            source
        }
    };
    if let Some(mut set_node) = c.s.get(set).cloned() {
        if ensure_variant_options(&mut set_node, &ordered) {
            c.update(set_node);
        }
    }
    layout_variant_set(&mut c, set);
    sync_component(&mut c, set);
    Ok((c.finish(doc), new_id))
}

/// Removes an unused variant. Instances and the last remaining variant block
/// the edit; afterwards options and defaults are pruned and the set is relaid
/// out.
pub fn remove_variant(doc: &mut Document, variant: NodeId) -> Result<Command, DocError> {
    let node = doc.get(variant).ok_or(DocError::NotFound(variant))?;
    let set = node.parent.ok_or_else(|| component_error("variant has no component set"))?;
    let set_node = doc.get(set).ok_or(DocError::NotFound(set))?;
    if !matches!(set_node.kind, NodeKind::ComponentSet(_)) {
        return Err(component_error("variant's parent is not a component set"));
    }
    let components = components_of(doc, set);
    if !components.contains(&variant) {
        return Err(component_error("node is not a variant of this component set"));
    }
    if components.len() <= 1 {
        return Err(component_error("a component set needs at least one variant"));
    }
    let instances = instances_of(doc, variant);
    if !instances.is_empty() {
        return Err(component_error(format!("variant has {} instance(s); swap or detach them first", instances.len())));
    }

    let mut c = Ctx::new(doc);
    c.push(Command::Remove { id: variant });
    let mut used: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for component in components_of(&c.s, set) {
        let Some(node) = c.s.get(component) else { continue };
        for (name, value) in parse_variant_name(&node.name) {
            used.entry(name).or_default().insert(value);
        }
    }
    let mut removed_props = Vec::new();
    if let Some(mut set_node) = c.s.get(set).cloned() {
        let mut kept = Vec::new();
        for mut def in std::mem::take(&mut set_node.component.props) {
            let prop_name = def.name.clone();
            if let PropKind::Variant { ref mut options } = def.kind {
                options.retain(|option| used.get(&prop_name).is_some_and(|values| values.contains(option)));
                if options.is_empty() {
                    removed_props.push(prop_name);
                    continue;
                }
                if !matches!(&def.default, PropValue::Variant(value) if options.contains(value)) {
                    def.default = PropValue::Variant(options[0].clone());
                }
            }
            kept.push(def);
        }
        set_node.component.props = kept;
        c.update(set_node);
    }
    if !removed_props.is_empty() {
        let instances: Vec<NodeId> = components_of(&c.s, set).into_iter().flat_map(|component| instances_of(&c.s, component)).collect();
        for instance in instances {
            let Some(mut node) = c.s.get(instance).cloned() else { continue };
            let mut changed = false;
            for name in &removed_props {
                changed |= node.component.values.remove(name).is_some();
            }
            if changed {
                c.update(node);
            }
        }
    }
    layout_variant_set(&mut c, set);
    sync_component(&mut c, set);
    Ok(c.finish(doc))
}

/// Renames a variant by replacing one or more of its property values. The
/// component name, set options, default, and instances that selected this
/// variant follow in the same undo step.
pub fn rename_variant(doc: &mut Document, variant: NodeId, values: &[(String, String)]) -> Result<Command, DocError> {
    let node = doc.get(variant).ok_or(DocError::NotFound(variant))?;
    if !matches!(node.kind, NodeKind::Component(_)) {
        return Err(component_error("target is not a main component"));
    }
    let set = node.parent.ok_or_else(|| component_error("variant has no component set"))?;
    let set_node = doc.get(set).ok_or(DocError::NotFound(set))?;
    if !matches!(set_node.kind, NodeKind::ComponentSet(_)) {
        return Err(component_error("variant's parent is not a component set"));
    }
    let ordered = resolve_variant_values(set_node, values)?;
    let old_pairs = parse_variant_name(&node.name);
    if old_pairs.is_empty() {
        return Err(component_error("variant name has no property values"));
    }
    let mut changes: Vec<(String, String, String)> = Vec::new();
    for (name, new_value) in &ordered {
        let Some((_, old_value)) = old_pairs.iter().find(|(key, _)| key == name) else {
            return Err(component_error(format!("variant has no value for property '{name}'")));
        };
        if old_value != new_value {
            changes.push((name.clone(), old_value.clone(), new_value.clone()));
        }
    }
    if changes.is_empty() {
        return Ok(nothing());
    }
    let new_name = variant_name(&ordered);
    for component in components_of(doc, set) {
        if component != variant && same_variant(&parse_variant_name(&doc.get(component).unwrap().name), &ordered) {
            return Err(component_error(format!("a variant with the values '{new_name}' already exists")));
        }
    }

    let mut c = Ctx::new(doc);
    let mut used_by_others: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for component in components_of(&c.s, set).into_iter().filter(|component| *component != variant) {
        let Some(node) = c.s.get(component) else { continue };
        for (name, value) in parse_variant_name(&node.name) {
            used_by_others.entry(name).or_default().insert(value);
        }
    }
    if let Some(mut set_node) = c.s.get(set).cloned() {
        for (name, old_value, new_value) in &changes {
            if let Some(def) = set_node.component.props.iter_mut().find(|def| def.name == *name) {
                if let PropKind::Variant { ref mut options } = def.kind {
                    let still_used = used_by_others.get(name).is_some_and(|values| values.contains(old_value));
                    if still_used {
                        if !options.iter().any(|option| option == new_value) {
                            options.push(new_value.clone());
                        }
                    } else if let Some(index) = options.iter().position(|option| option == old_value) {
                        if options.iter().any(|option| option == new_value) {
                            options.remove(index);
                        } else {
                            options[index] = new_value.clone();
                        }
                    } else if !options.iter().any(|option| option == new_value) {
                        options.push(new_value.clone());
                    }
                }
                if matches!(&def.default, PropValue::Variant(value) if value == old_value) {
                    def.default = PropValue::Variant(new_value.clone());
                }
            }
        }
        c.update(set_node);
    }
    if let Some(mut node) = c.s.get(variant).cloned() {
        node.name = new_name;
        c.update(node);
    }
    for instance in instances_of(&c.s, variant) {
        let Some(mut node) = c.s.get(instance).cloned() else { continue };
        let mut changed = false;
        for (name, old_value, new_value) in &changes {
            if matches!(node.component.values.get(name), Some(PropValue::Variant(value)) if value == old_value) {
                node.component.values.insert(name.clone(), PropValue::Variant(new_value.clone()));
                changed = true;
            }
        }
        if changed {
            c.update(node);
        }
    }
    sync_component(&mut c, set);
    Ok(c.finish(doc))
}

fn property_owner(doc: &Document, owner: NodeId) -> Result<NodeId, DocError> {
    let node = doc.get(owner).ok_or(DocError::NotFound(owner))?;
    match node.kind {
        NodeKind::ComponentSet(_) => Ok(owner),
        NodeKind::Component(_) => {
            Ok(node.parent.filter(|parent| doc.get(*parent).is_some_and(|p| matches!(p.kind, NodeKind::ComponentSet(_)))).unwrap_or(owner))
        }
        _ => Err(component_error("owner must be a main component or component set")),
    }
}

fn property_def(doc: &Document, owner: NodeId, name: &str) -> Result<ComponentPropDef, DocError> {
    let node = doc.get(owner).ok_or(DocError::NotFound(owner))?;
    node.component.props.iter().find(|def| def.name == name).cloned().ok_or_else(|| component_error(format!("component property '{name}' not found")))
}

/// True when an instance of `component` placed at the node bound to
/// instance-swap property `name` inside `comp` would make a component contain
/// itself.
fn bound_swap_would_nest(doc: &Document, comp: NodeId, name: &str, component: NodeId) -> bool {
    subtree_ids(doc, comp).into_iter().any(|id| {
        doc.get(id).is_some_and(|node| {
            node.component.bindings.get(&OverrideField::MainComponent).is_some_and(|prop| prop == name) && would_nest_in_itself(doc, component, node.parent)
        })
    })
}

fn validate_property_default(doc: &Document, owner: NodeId, name: &str, kind: &PropKind, default: &PropValue) -> Result<(), DocError> {
    match (kind, default) {
        (PropKind::Boolean, PropValue::Bool(_)) | (PropKind::Text, PropValue::Text(_)) => Ok(()),
        (PropKind::InstanceSwap { preferred }, PropValue::Instance(id)) => {
            if !matches!(doc.get(*id).map(|node| &node.kind), Some(NodeKind::Component(_))) {
                return Err(component_error("instance-swap default must be a main component"));
            }
            for preferred in preferred {
                if !matches!(doc.get(*preferred).map(|node| &node.kind), Some(NodeKind::Component(_))) {
                    return Err(component_error("preferred components must be main components"));
                }
            }
            for component in components_of(doc, owner) {
                if component == *id || bound_swap_would_nest(doc, component, name, *id) {
                    return Err(component_error("instance-swap default would nest a component in itself"));
                }
            }
            Ok(())
        }
        (PropKind::Variant { .. }, _) => Err(component_error("variant properties are derived; add or rename a variant instead")),
        _ => Err(component_error("default value does not match the component property kind")),
    }
}

/// Applies a property default to the main-component layers bound to `name`.
/// The main component is the source its instances mirror, so binding a
/// property or changing its default has to land there before the sync.
fn apply_property_default(c: &mut Ctx, owner: NodeId, name: &str, default: &PropValue) {
    let mut ids = Vec::new();
    for component in components_of(&c.s, owner) {
        ids.extend(subtree_ids(&c.s, component));
    }
    for id in ids {
        if instance_root_of(&c.s, id).is_some_and(|root| root != id) {
            continue;
        }
        let Some(node) = c.s.get(id).cloned() else { continue };
        for (field, prop) in node.component.bindings.clone() {
            if prop != name {
                continue;
            }
            match (field, default) {
                (OverrideField::Visible, PropValue::Bool(visible)) => {
                    if node.visible != *visible {
                        let mut node = node.clone();
                        node.visible = *visible;
                        c.update(node);
                    }
                }
                (OverrideField::Characters, PropValue::Text(text)) => {
                    let mut node = node.clone();
                    if let NodeKind::Text(props) = &mut node.kind {
                        if props.content != *text {
                            props.content = text.clone();
                            c.update(node);
                        }
                    }
                }
                (OverrideField::MainComponent, PropValue::Instance(component)) => {
                    let valid = matches!(c.s.get(*component).map(|n| &n.kind), Some(NodeKind::Component(_)));
                    let is_instance = matches!(c.s.get(id).map(|n| &n.kind), Some(NodeKind::Instance { .. }));
                    let nests = c.s.get(id).and_then(|n| n.parent).is_some_and(|parent| would_nest_in_itself(&c.s, *component, Some(parent)));
                    if valid && is_instance && !nests {
                        swap_main(c, id, *component);
                    }
                }
                _ => {}
            }
        }
    }
}

/// Adds a Boolean, Text, or Instance Swap property to a component or set.
pub fn add_component_property(doc: &mut Document, owner: NodeId, name: &str, kind: PropKind, default: PropValue) -> Result<Command, DocError> {
    let owner = property_owner(doc, owner)?;
    let name = name.trim();
    if name.is_empty() {
        return Err(component_error("component property name must not be empty"));
    }
    if matches!(kind, PropKind::Variant { .. }) {
        return Err(component_error("variant properties are derived; add or rename a variant instead"));
    }
    let node = doc.get(owner).ok_or(DocError::NotFound(owner))?;
    if node.component.props.iter().any(|def| def.name == name) {
        return Err(component_error(format!("component property '{name}' already exists")));
    }
    validate_property_default(doc, owner, name, &kind, &default)?;
    Ok(add_prop(doc, owner, ComponentPropDef { name: name.to_string(), kind, default }))
}

/// Updates a Boolean, Text, or Instance Swap property's name and/or default.
/// The kind is immutable. Renaming updates bindings and instance values.
pub fn update_component_property(
    doc: &mut Document,
    owner: NodeId,
    name: &str,
    new_name: Option<&str>,
    default: Option<PropValue>,
) -> Result<Command, DocError> {
    let owner = property_owner(doc, owner)?;
    let def = property_def(doc, owner, name)?;
    if matches!(def.kind, PropKind::Variant { .. }) {
        return Err(component_error("variant properties are derived; rename the variants instead"));
    }
    let new_name = new_name.map(str::trim).filter(|name| !name.is_empty());
    let rename = new_name.filter(|new_name| *new_name != name);
    if let Some(new_name) = rename {
        if doc.get(owner).is_some_and(|node| node.component.props.iter().any(|def| def.name == new_name)) {
            return Err(component_error(format!("component property '{new_name}' already exists")));
        }
    }
    if let Some(default) = &default {
        validate_property_default(doc, owner, name, &def.kind, default)?;
    }
    if rename.is_none() && default.is_none() {
        return Ok(nothing());
    }

    let mut c = Ctx::new(doc);
    if let Some(new_name) = rename {
        let rename_cmd = rename_prop(doc, owner, name, new_name);
        if !matches!(&rename_cmd, Command::Batch(items) if items.is_empty()) {
            c.push(rename_cmd);
        }
    }
    if let Some(default) = default {
        let target = rename.unwrap_or(name);
        if let Some(mut node) = c.s.get(owner).cloned() {
            if let Some(def) = node.component.props.iter_mut().find(|def| def.name == target) {
                def.default = default.clone();
            }
            c.update(node);
        }
        // A property default is the main component's value. Update the bound
        // layers before syncing so instances without an explicit value follow
        // it, while local overrides and explicit instance values still win.
        apply_property_default(&mut c, owner, target, &default);
    }
    sync_component(&mut c, owner);
    Ok(c.finish(doc))
}

/// Deletes a Boolean, Text, or Instance Swap property with its bindings and
/// instance values.
pub fn delete_component_property(doc: &mut Document, owner: NodeId, name: &str) -> Result<Command, DocError> {
    let owner = property_owner(doc, owner)?;
    let def = property_def(doc, owner, name)?;
    if matches!(def.kind, PropKind::Variant { .. }) {
        return Err(component_error("variant properties are derived; remove or rename the variants instead"));
    }
    Ok(delete_prop(doc, owner, name))
}

/// Why a `MainComponent` binding of `property` on `node` is unsafe, if it is.
/// The default must still be a main component, and applying it must not put a
/// component inside itself.
fn main_binding_error(doc: &Document, node: NodeId, property: &str) -> Option<&'static str> {
    let Some(component) = enclosing_component(doc, node) else {
        return Some("property bindings must target a layer inside a main component");
    };
    let Some(def) = prop_defs(doc, component).into_iter().find(|def| def.name == property) else {
        return Some("component property not found");
    };
    let PropValue::Instance(target) = def.default else {
        return Some("instance-swap default must be a main component");
    };
    if !matches!(doc.get(target).map(|n| &n.kind), Some(NodeKind::Component(_))) {
        return Some("instance-swap default must be a main component");
    }
    if doc.get(node).and_then(|n| n.parent).is_some_and(|parent| would_nest_in_itself(doc, target, Some(parent))) {
        return Some("binding would nest the component in itself");
    }
    None
}

/// Binds a layer field to a component property, or unbinds it when `property`
/// is `None`. Boolean properties drive visibility, Text drives characters, and
/// Instance Swap drives the main component.
pub fn bind_component_property(doc: &mut Document, node: NodeId, field: OverrideField, property: Option<&str>) -> Result<Command, DocError> {
    let target = doc.get(node).ok_or(DocError::NotFound(node))?;
    // Instance roots are valid binding targets (an Instance Swap slot is a
    // nested instance). Mirrored descendants are not: they are owned by the
    // instance and would be overwritten on the next sync.
    if target.component.source.is_some() && instance_root_of(doc, node) != Some(node) {
        return Err(component_error("cannot bind a mirrored layer inside an instance"));
    }
    if property.is_some() && field == OverrideField::MainComponent && !matches!(target.kind, NodeKind::Instance { .. }) {
        return Err(component_error("main-component bindings require an instance"));
    }
    let Some(component) = enclosing_component(doc, node) else {
        return Err(component_error("property bindings must target a layer inside a main component"));
    };
    if let Some(property) = property {
        let def = prop_defs(doc, component)
            .into_iter()
            .find(|def| def.name == property)
            .ok_or_else(|| component_error(format!("component property '{property}' not found")))?;
        let compatible = matches!(
            (&def.kind, field),
            (PropKind::Boolean, OverrideField::Visible)
                | (PropKind::Text, OverrideField::Characters)
                | (PropKind::InstanceSwap { .. }, OverrideField::MainComponent)
        );
        if !compatible {
            return Err(component_error("field is not compatible with the component property kind"));
        }
        if field == OverrideField::MainComponent {
            if let Some(reason) = main_binding_error(doc, node, property) {
                return Err(component_error(reason));
            }
        }
    }
    Ok(bind_prop(doc, node, field, property))
}

/// Sets or clears a component property value on an instance.
pub fn set_instance_property(doc: &mut Document, instance: NodeId, name: &str, value: Option<PropValue>) -> Result<Command, DocError> {
    let node = doc.get(instance).ok_or(DocError::NotFound(instance))?;
    if !matches!(node.kind, NodeKind::Instance { .. }) {
        return Err(component_error("target is not an instance"));
    }
    let component = instance_component(node).ok_or_else(|| component_error("instance has no main component"))?;
    let def =
        prop_defs(doc, component).into_iter().find(|def| def.name == name).ok_or_else(|| component_error(format!("component property '{name}' not found")))?;
    if let Some(value) = &value {
        match (&def.kind, value) {
            (PropKind::Boolean, PropValue::Bool(_)) | (PropKind::Text, PropValue::Text(_)) => {}
            (PropKind::Variant { options }, PropValue::Variant(option)) => {
                if !options.contains(option) {
                    return Err(component_error(format!("variant option '{option}' does not exist")));
                }
                if let Some(target) = variant_for_value(doc, instance, name, option) {
                    if would_nest_in_itself(doc, target, node.parent) {
                        return Err(component_error("variant change would nest a component in itself"));
                    }
                }
            }
            (PropKind::InstanceSwap { .. }, PropValue::Instance(id)) => {
                if !matches!(doc.get(*id).map(|node| &node.kind), Some(NodeKind::Component(_))) {
                    return Err(component_error("instance-swap value must be a main component"));
                }
                if *id == component || bound_swap_would_nest(doc, component, name, *id) {
                    return Err(component_error("instance-swap value would nest a component in itself"));
                }
            }
            _ => return Err(component_error("value does not match the component property kind")),
        }
    }
    Ok(set_instance_prop(doc, instance, name, value))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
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
    fn binding_a_boolean_default_applies_to_the_main_and_instances() {
        let mut f = fx();
        let i = inst(&mut f, (200.0, 0.0));
        let c = add_prop(&mut f.d, f.comp, ComponentPropDef { name: "Show icon".into(), kind: PropKind::Boolean, default: PropValue::Bool(false) });
        apply(&mut f.d, c);
        assert!(f.d.get(f.icon).unwrap().visible, "an unbound layer keeps its visibility");
        let c = bind_prop(&mut f.d, f.icon, OverrideField::Visible, Some("Show icon"));
        apply(&mut f.d, c);
        assert!(!f.d.get(f.icon).unwrap().visible, "the main layer takes the default");
        assert!(!f.d.get(child_named(&f.d, i, "icon")).unwrap().visible, "instances follow the main");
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
    fn add_variant_resolves_trimmed_values_and_returns_the_new_id() {
        let (mut f, set, small, _big) = variant_fixture();
        let (c, id) = add_variant(&mut f.d, set, small, AddVariantMode::Copy, &[(" Size ".into(), " Medium ".into())]).unwrap();
        apply(&mut f.d, c);
        let node = f.d.get(id).unwrap();
        assert_eq!(node.name, "Size=Medium");
        assert_eq!(node.parent, Some(set));
        assert!(components_of(&f.d, set).contains(&id));
    }

    #[test]
    fn combine_refuses_a_component_that_is_already_a_variant() {
        let (mut f, _set, small, _big) = variant_fixture();
        assert!(is_noop(&combine_as_variants(&mut f.d, &[small])));
        assert!(f.d.get(small).unwrap().parent.is_some_and(|p| matches!(f.d.get(p).unwrap().kind, NodeKind::ComponentSet(_))));
    }

    #[test]
    fn combine_refuses_nested_components() {
        let mut f = fx();
        let id = f.d.alloc_id();
        let outer = f.d.insert(f.page, Node::frame(id, Rect::new(500.0, 0.0, 200.0, 200.0))).unwrap();
        let c = create_component(&mut f.d, outer);
        apply(&mut f.d, c);
        let id = f.d.alloc_id();
        let inner = f.d.insert(outer, Node::frame(id, Rect::new(0.0, 0.0, 50.0, 50.0))).unwrap();
        let c = create_component(&mut f.d, inner);
        apply(&mut f.d, c);
        let kids = f.d.get(f.page).unwrap().children.len();
        assert!(is_noop(&combine_as_variants(&mut f.d, &[inner, outer])));
        assert_eq!(f.d.get(f.page).unwrap().children.len(), kids, "no set was inserted");
        assert_eq!(f.d.get(inner).unwrap().parent, Some(outer), "no component was moved");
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
    fn instance_swap_refuses_to_nest_a_component_in_itself() {
        let mut f = fx();
        let err = add_component_property(&mut f.d, f.comp, "Slot", PropKind::InstanceSwap { preferred: vec![] }, PropValue::Instance(f.comp)).unwrap_err();
        assert!(err.to_string().contains("nest"));

        // A card whose slot is bound to an instance-swap property.
        let id = f.d.alloc_id();
        let card = f.d.insert(f.page, Node::frame(id, Rect::new(0.0, 500.0, 300.0, 100.0))).unwrap();
        let c = create_component(&mut f.d, card);
        apply(&mut f.d, c);
        let c = create_instance(&mut f.d, f.comp, card, Vec2::ZERO);
        apply(&mut f.d, c);
        let slot = *f.d.get(card).unwrap().children.last().unwrap();
        let c = add_component_property(&mut f.d, card, "Swap", PropKind::InstanceSwap { preferred: vec![] }, PropValue::Instance(f.comp)).unwrap();
        apply(&mut f.d, c);
        let c = bind_component_property(&mut f.d, slot, OverrideField::MainComponent, Some("Swap")).unwrap();
        apply(&mut f.d, c);

        let err = update_component_property(&mut f.d, card, "Swap", None, Some(PropValue::Instance(card))).unwrap_err();
        assert!(err.to_string().contains("nest"), "the default cannot point back at the owner");

        let c = create_instance(&mut f.d, card, f.page, Vec2::new(600.0, 0.0));
        apply(&mut f.d, c);
        let outer = *f.d.get(f.page).unwrap().children.last().unwrap();
        let err = set_instance_property(&mut f.d, outer, "Swap", Some(PropValue::Instance(card))).unwrap_err();
        assert!(err.to_string().contains("nest"), "an instance value cannot point back at its own component");
    }

    #[test]
    fn variant_switch_cannot_nest_a_component_in_itself() {
        let (mut f, _set, small, big) = variant_fixture();
        let c = create_instance(&mut f.d, small, big, Vec2::ZERO);
        apply(&mut f.d, c);
        let inner = *f.d.get(big).unwrap().children.last().unwrap();
        let err = set_instance_property(&mut f.d, inner, "Size", Some(PropValue::Variant("Large".into()))).unwrap_err();
        assert!(err.to_string().contains("nest"));
        assert!(is_noop(&set_instance_prop(&mut f.d, inner, "Size", Some(PropValue::Variant("Large".into())))));
        assert_eq!(instance_component(f.d.get(inner).unwrap()), Some(small), "the instance stays on Small");
    }

    #[test]
    fn main_component_binding_requires_an_instance() {
        let mut f = fx();
        let id = f.d.alloc_id();
        let alt = f.d.insert(f.page, Node::frame(id, Rect::new(0.0, 400.0, 50.0, 50.0))).unwrap();
        let c = create_component(&mut f.d, alt);
        apply(&mut f.d, c);
        let c = add_component_property(&mut f.d, f.comp, "Swap", PropKind::InstanceSwap { preferred: vec![] }, PropValue::Instance(alt)).unwrap();
        apply(&mut f.d, c);
        let err = bind_component_property(&mut f.d, f.bg, OverrideField::MainComponent, Some("Swap")).unwrap_err();
        assert!(err.to_string().contains("instance"));
        let before = f.d.get(f.bg).unwrap().name.clone();
        assert!(is_noop(&bind_prop(&mut f.d, f.bg, OverrideField::MainComponent, Some("Swap"))));
        assert_eq!(f.d.get(f.bg).unwrap().name, before, "the rectangle is not renamed");
        assert!(f.d.get(f.bg).unwrap().component.bindings.is_empty(), "and not bound");
    }

    #[test]
    fn stale_swap_default_does_not_empty_the_slot() {
        let mut f = fx();
        let id = f.d.alloc_id();
        let gone = f.d.insert(f.page, Node::frame(id, Rect::new(0.0, 500.0, 50.0, 50.0))).unwrap();
        let c = create_component(&mut f.d, gone);
        apply(&mut f.d, c);
        let id = f.d.alloc_id();
        let card = f.d.insert(f.page, Node::frame(id, Rect::new(0.0, 700.0, 300.0, 100.0))).unwrap();
        let c = create_component(&mut f.d, card);
        apply(&mut f.d, c);
        let c = create_instance(&mut f.d, f.comp, card, Vec2::ZERO);
        apply(&mut f.d, c);
        let slot = *f.d.get(card).unwrap().children.last().unwrap();
        let c = add_component_property(&mut f.d, card, "Swap", PropKind::InstanceSwap { preferred: vec![] }, PropValue::Instance(gone)).unwrap();
        apply(&mut f.d, c);
        apply(&mut f.d, Command::Remove { id: gone });

        let err = bind_component_property(&mut f.d, slot, OverrideField::MainComponent, Some("Swap")).unwrap_err();
        assert!(err.to_string().contains("main component"));
        assert!(is_noop(&bind_prop(&mut f.d, slot, OverrideField::MainComponent, Some("Swap"))));
        assert_eq!(f.d.get(slot).unwrap().children.len(), 3, "the slot keeps its children");
        assert_eq!(instance_component(f.d.get(slot).unwrap()), Some(f.comp));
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
}
