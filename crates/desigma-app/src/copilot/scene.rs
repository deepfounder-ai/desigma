//! A compact picture of the open page, and the JSON the local model must answer with.

use crate::app::App;
use desigma_doc::{LayoutDirection, Node, NodeId, NodeKind, Paint, PaintKind};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

const MAX_NODES: usize = 120;
const MAX_TEXT: usize = 160;

const SYSTEM: &str = "\
You are the design copilot inside desigma. You see the open design as JSON and you change it by returning JSON only, with no markdown.\n\
Reply with one object: {\"message\":\"short note to the user\",\"operations\":[...]}.\n\
operations is a list of {\"tool\":\"...\",\"arguments\":{...}} applied together as one undo step. Use at most 40. Use an empty list when the user is only asking a question.\n\
Coordinates are parent-relative. Node ids are the integers in the design, passed as node_id. A new layer has no id yet: give its create call a \"ref\" (a short name you make up, for example \"lock\") and use that name as parent_id or node_id in later operations. Never guess a numeric id for a layer you are creating.\n\
Create a container before the layers that go inside it. Only a frame can be a parent. Styling (fill, stroke, corner_radius) goes in desigma_set_appearance, not in the create call.\n\
Change only what the user asked for. Do not invent ids. If \"truncated\" is true, the list is incomplete: work from the nodes that are listed, especially those with \"selected\": true.\n\
Tools and arguments (omit anything you are not changing):\n\
- desigma_create_node: ref, parent_id, kind (frame, rectangle, ellipse or text), name, text, x, y, width, height\n\
- desigma_update_node: node_id, name, text, x, y, width, height, visible, opacity (0 to 1)\n\
- desigma_set_appearance: node_id, fill (#RRGGBB or none), stroke (#RRGGBB or none), stroke_width, corner_radius, opacity. On a text node, fill is the text colour.\n\
- desigma_set_text_style: node_id, text, font_size, font_weight (100 to 900, step 100), font_family, line_height, letter_spacing, align_h (left, center, right, justified), align_v (top, center, bottom)\n\
- desigma_set_auto_layout: node_id, enabled, direction (horizontal or vertical), item_spacing, padding ([top, right, bottom, left]), primary_align (start, center, end, space_between), counter_align, primary_sizing (fixed, hug, fill), counter_sizing\n\
- desigma_set_layout_child: node_id, horizontal (fixed, hug, fill), vertical, grow\n\
- desigma_move_node: node_id, parent_id, index\n\
- desigma_duplicate_node: node_id, offset\n\
- desigma_delete_node: node_id\n\
A frame is a container. parent_id for a new top-level layer is the page_id.\n";

pub fn system_prompt() -> &'static str {
    SYSTEM
}

/// The design the model is allowed to see: the current page, capped, with the selection always included.
pub fn snapshot(app: &App) -> Value {
    let mut nodes = Vec::new();
    let mut truncated = false;
    if let Some(page) = app.doc.get(app.page) {
        for child in &page.children {
            walk(&app.doc, *child, &app.selection, &mut nodes, &mut truncated);
        }
    }
    for id in &app.selection {
        if nodes.len() >= MAX_NODES + 30 {
            break;
        }
        if nodes.iter().any(|n| n["id"] == json!(id.0)) {
            continue;
        }
        if let Some(n) = app.doc.get(*id) {
            nodes.push(summarize(n, true));
        }
    }
    let pages: Vec<_> =
        app.doc.pages.iter().filter_map(|id| app.doc.get(*id)).map(|n| json!({"id": n.id.0, "name": clip(&n.name, 80), "current": n.id == app.page})).collect();
    json!({
        "name": app.doc.name,
        "page_id": app.page.0,
        "pages": pages,
        "selection": app.selection.iter().map(|id| id.0).collect::<Vec<_>>(),
        "truncated": truncated,
        "nodes": nodes,
    })
}

fn walk(doc: &desigma_doc::Document, id: NodeId, selection: &[NodeId], nodes: &mut Vec<Value>, truncated: &mut bool) {
    if nodes.len() >= MAX_NODES {
        *truncated = true;
        return;
    }
    let Some(n) = doc.get(id) else { return };
    nodes.push(summarize(n, selection.contains(&id)));
    for child in &n.children {
        walk(doc, *child, selection, nodes, truncated);
    }
}

fn summarize(n: &Node, selected: bool) -> Value {
    let mut v = json!({
        "id": n.id.0,
        "name": clip(&n.name, 80),
        "kind": kind_key(&n.kind),
        "parent": n.parent.map(|id| id.0),
        "x": round1(n.transform.tx),
        "y": round1(n.transform.ty),
        "w": round1(n.size.x),
        "h": round1(n.size.y),
    });
    if selected {
        v["selected"] = json!(true);
    }
    if !n.visible {
        v["visible"] = json!(false);
    }
    if (n.opacity - 1.0).abs() > 0.001 {
        v["opacity"] = json!(round1(n.opacity));
    }
    if let Some(text) = n.kind.any_text() {
        v["text"] = json!(clip(&text.content, MAX_TEXT));
        v["font_size"] = json!(round1(text.style.font_size));
        if let Some(fill) = solid_hex(&text.style.fills) {
            v["fill"] = json!(fill);
        }
    } else if let Some(fill) = solid_hex(&n.fills) {
        v["fill"] = json!(fill);
    }
    if n.stroke.weight > 0.0 {
        if let Some(stroke) = solid_hex(&n.stroke.paints) {
            v["stroke"] = json!(stroke);
            v["stroke_width"] = json!(round1(n.stroke.weight));
        }
    }
    if n.corner_radii.iter().any(|r| *r > 0.0) {
        v["corner_radius"] = json!(round1(n.corner_radii[0]));
    }
    if let Some(layout) = n.kind.frame_props().and_then(|f| f.auto_layout) {
        let direction = if layout.direction == LayoutDirection::Vertical { "vertical" } else { "horizontal" };
        v["auto_layout"] = json!({
            "direction": direction,
            "item_spacing": round1(layout.item_spacing),
            "padding": layout.padding.map(round1),
        });
    }
    v
}

fn kind_key(kind: &NodeKind) -> &'static str {
    match kind {
        NodeKind::Frame(_) => "frame",
        NodeKind::Rectangle => "rectangle",
        NodeKind::Ellipse(_) => "ellipse",
        NodeKind::Text(_) => "text",
        NodeKind::Group => "group",
        NodeKind::Section => "section",
        NodeKind::Line => "line",
        NodeKind::Component(_) => "component",
        NodeKind::ComponentSet(_) => "component_set",
        NodeKind::Instance { .. } => "instance",
        other => other.default_name(),
    }
}

fn solid_hex(paints: &[Paint]) -> Option<String> {
    paints.iter().find(|p| p.visible).and_then(|p| match p.kind {
        PaintKind::Solid(c) => Some(format!("#{}", c.to_hex())),
        _ => None,
    })
}

fn round1(v: f32) -> f32 {
    (v * 10.0).round() / 10.0
}

fn clip(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

#[derive(Deserialize)]
struct ModelReply {
    #[serde(default)]
    message: String,
    #[serde(default)]
    operations: Vec<Value>,
}

/// Short names small models use for the tool arguments (the snapshot itself calls the layer id "id").
const ARG_ALIASES: &[(&str, &str)] = &[("id", "node_id"), ("parent", "parent_id"), ("w", "width"), ("h", "height"), ("type", "kind")];

/// Appearance fields models put on a create call; the engine takes them only on desigma_set_appearance.
const CREATE_STYLE: &[&str] = &["fill", "stroke", "stroke_width", "corner_radius"];

/// A model's name for a layer: a word or a number it made up. Case, spaces and underscores do not matter
/// ("app_lock_title" and "App Lock Title" are the same name).
fn label_key(value: &Value) -> Option<String> {
    let raw = match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    let key: String = raw.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
    (!key.is_empty()).then_some(key)
}

/// Layers that can hold other layers.
const CONTAINERS: &[&str] = &["frame", "group", "section"];

/// Models put a label on a button rectangle. Only containers hold layers, so a layer created inside a new
/// leaf moves up to the leaf's own parent, keeping the same place on screen.
fn lift_out_of_leaf(args: &mut Map<String, Value>, placed: &HashMap<usize, Map<String, Value>>) {
    // the chain is as long as the operations made so far, so this always ends
    for _ in 0..placed.len() {
        let Some(at) = args.get("parent_id").and_then(Value::as_str).and_then(|s| s.strip_prefix('$')).and_then(|n| n.parse::<usize>().ok()) else { return };
        let Some(parent) = placed.get(&at) else { return };
        if parent.get("kind").and_then(Value::as_str).is_some_and(|k| CONTAINERS.contains(&k)) {
            return;
        }
        let coord = |m: &Map<String, Value>, k: &str| m.get(k).and_then(Value::as_f64).unwrap_or(0.0);
        for k in ["x", "y"] {
            let moved = coord(args, k) + coord(parent, k);
            args.insert(k.into(), json!(moved));
        }
        match parent.get("parent_id") {
            Some(up) => args.insert("parent_id".into(), up.clone()),
            None => args.remove("parent_id"),
        };
    }
}

/// What the model asked us to do. Prose with no JSON object is shown and not applied.
pub fn parse_reply(text: &str) -> Result<Parsed, String> {
    let trimmed = text.trim();
    let Some(json) = extract_json(trimmed) else {
        return Ok(Parsed { message: trimmed.to_string(), operations: Vec::new() });
    };
    let reply: ModelReply = serde_json::from_str(json).map_err(|e| format!("Copilot's answer was not usable JSON ({e})."))?;
    let mut operations = Vec::with_capacity(reply.operations.len());
    // the model's own names for layers it creates, mapped to the operation that makes them
    let mut labels: HashMap<String, usize> = HashMap::new();
    // the arguments of every create call, by operation index
    let mut placed: HashMap<usize, Map<String, Value>> = HashMap::new();
    for (index, op) in reply.operations.iter().enumerate() {
        let tool = op.get("tool").and_then(Value::as_str).unwrap_or("").trim();
        if tool.is_empty() {
            return Err(format!("Change {index} does not name a tool."));
        }
        if !super::TOOLS.contains(&tool) {
            return Err(format!("Copilot tried an unsupported action ({tool})."));
        }
        let mut args = match op.get("arguments") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(map)) => map.clone(),
            Some(_) => return Err(format!("Change {index} has arguments that are not an object.")),
        };
        let create = tool == "desigma_create_node";
        // a new layer has no id yet, so an "id" or "ref" given when creating one is the model's name for it
        let given: Vec<Value> = if create { ["ref", "id"].iter().filter_map(|k| args.remove(*k)).collect() } else { Vec::new() };
        let label = given.iter().find_map(label_key);
        for (alias, key) in ARG_ALIASES {
            if let Some(value) = args.remove(*alias) {
                args.entry(*key).or_insert(value);
            }
        }
        for key in ["node_id", "parent_id"] {
            if let Some(at) = args.get(key).and_then(label_key).and_then(|name| labels.get(&name)) {
                args.insert(key.into(), json!(format!("${at}")));
            }
        }
        if create {
            lift_out_of_leaf(&mut args, &placed);
        }
        let style: Map<String, Value> =
            if create { CREATE_STYLE.iter().filter_map(|k| args.remove(*k).map(|v| ((*k).to_string(), v))).collect() } else { Map::new() };
        let at = operations.len();
        operations.push(json!({"tool": tool, "arguments": args}));
        if let Some(label) = label {
            labels.insert(label, at);
        }
        // a layer can also be referred to by the name it was given
        if let Some(name) = create.then(|| operations[at]["arguments"].get("name").and_then(label_key)).flatten() {
            labels.entry(name).or_insert(at);
        }
        if create {
            placed.insert(at, operations[at]["arguments"].as_object().cloned().unwrap_or_default());
        }
        if !style.is_empty() {
            let mut style = style;
            style.insert("node_id".into(), json!(format!("${at}")));
            operations.push(json!({"tool": "desigma_set_appearance", "arguments": style}));
        }
    }
    if operations.len() > 40 {
        return Err("Copilot returned too many changes (40 at most).".into());
    }
    let message = if reply.message.trim().is_empty() && operations.is_empty() { trimmed.to_string() } else { reply.message.trim().to_string() };
    Ok(Parsed { message, operations })
}

pub struct Parsed {
    pub message: String,
    pub operations: Vec<Value>,
}

fn extract_json(text: &str) -> Option<&str> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    (end > start).then_some(&text[start..=end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use desigma_doc::{Color, Document, Node, Paint, Rect};

    #[test]
    fn snapshot_lists_the_page_and_marks_the_selection() {
        let mut doc = Document::new("Board");
        let page = doc.add_page("Page 1");
        let id = doc.alloc_id();
        let mut node = Node::rectangle(id, Rect::new(10.0, 20.0, 40.0, 50.0));
        node.name = "Card".into();
        node.fills = vec![Paint::solid(Color::rgb(255, 0, 0))];
        doc.insert(page, node).unwrap();
        let mut app = App::new(doc);
        app.selection = vec![id];
        let snap = snapshot(&app);
        assert_eq!(snap["page_id"], json!(page.0));
        assert_eq!(snap["selection"], json!([id.0]));
        let nodes = snap["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0]["name"], json!("Card"));
        assert_eq!(nodes[0]["kind"], json!("rectangle"));
        assert_eq!(nodes[0]["fill"], json!("#FF0000"));
        assert_eq!(nodes[0]["selected"], json!(true));
    }

    #[test]
    fn parse_reply_accepts_json_and_leaves_prose_unapplied() {
        let parsed = parse_reply(
            "```json\n{\"message\":\"Wider.\",\"operations\":[{\"tool\":\"desigma_update_node\",\"arguments\":{\"node_id\":4,\"width\":80}}]}\n```",
        )
        .unwrap();
        assert_eq!(parsed.message, "Wider.");
        assert_eq!(parsed.operations.len(), 1);
        assert_eq!(parsed.operations[0]["tool"], json!("desigma_update_node"));
        let prose = parse_reply("The title is Inter.").unwrap();
        assert!(prose.operations.is_empty());
        assert_eq!(prose.message, "The title is Inter.");
        let echoed =
            parse_reply("{\"message\":\"ok\",\"operations\":[{\"tool\":\"desigma_update_node\",\"arguments\":{\"id\":4,\"name\":\"Dashboard\"}}]}").unwrap();
        assert_eq!(echoed.operations[0]["arguments"], json!({"node_id": 4, "name": "Dashboard"}));
        // short names are renamed, and an explicit key wins over its short form
        let short = parse_reply(
            "{\"message\":\"ok\",\"operations\":[{\"tool\":\"desigma_create_node\",\"arguments\":{\"type\":\"frame\",\"w\":390,\"h\":844,\"height\":900}}]}",
        )
        .unwrap();
        assert_eq!(short.operations[0]["arguments"], json!({"kind": "frame", "width": 390, "height": 900}));
        // a layer the model names itself is referred to by operation index, and styling moves to its own call
        let named = parse_reply(
            "{\"message\":\"ok\",\"operations\":[{\"tool\":\"desigma_create_node\",\"arguments\":{\"ref\":\"lock\",\"kind\":\"frame\",\"fill\":\"#FFFFFF\"}},{\"tool\":\"desigma_create_node\",\"arguments\":{\"parent_id\":\"lock\",\"kind\":\"text\"}}]}",
        )
        .unwrap();
        assert_eq!(named.operations.len(), 3);
        assert_eq!(named.operations[0]["arguments"], json!({"kind": "frame"}));
        assert_eq!(named.operations[1], json!({"tool": "desigma_set_appearance", "arguments": {"fill": "#FFFFFF", "node_id": "$0"}}));
        assert_eq!(named.operations[2]["arguments"], json!({"parent_id": "$0", "kind": "text"}));
        // the name a layer was given also works as its reference, ignoring case and underscores
        let by_name = parse_reply(
            "{\"message\":\"ok\",\"operations\":[{\"tool\":\"desigma_create_node\",\"arguments\":{\"kind\":\"text\",\"name\":\"App Lock Title\"}},{\"tool\":\"desigma_set_text_style\",\"arguments\":{\"node_id\":\"app_lock_title\",\"font_size\":24}}]}",
        )
        .unwrap();
        assert_eq!(by_name.operations[1]["arguments"]["node_id"], json!("$0"));
        // a label inside a new rectangle moves up to the frame, at the same place on screen
        let button = parse_reply(
            "{\"message\":\"ok\",\"operations\":[{\"tool\":\"desigma_create_node\",\"arguments\":{\"ref\":\"s\",\"parent_id\":1,\"kind\":\"frame\"}},{\"tool\":\"desigma_create_node\",\"arguments\":{\"ref\":\"b\",\"parent_id\":\"s\",\"kind\":\"rectangle\",\"x\":10,\"y\":20}},{\"tool\":\"desigma_create_node\",\"arguments\":{\"parent_id\":\"b\",\"kind\":\"text\",\"x\":1,\"y\":2}}]}",
        )
        .unwrap();
        assert_eq!(button.operations[2]["arguments"], json!({"parent_id": "$0", "kind": "text", "x": 11.0, "y": 22.0}));
        assert!(parse_reply("{\"message\":\"no\",\"operations\":[{\"tool\":\"desigma_save_file\",\"arguments\":{}}]}").is_err());
    }
}
