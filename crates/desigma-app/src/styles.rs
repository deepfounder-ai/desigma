//! Shared styles (grouping, applying) and selection colors.

use crate::app::App;
use crate::edit::Edit;
use crate::layout;
use desigma_doc::*;

/// A style as listed in the UI: display name split at the last "/" into a
/// folder and a leaf, like Figma's style folders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StyleEntry {
    pub key: String,
    pub folder: String,
    pub leaf: String,
}

pub fn split_name(name: &str) -> (String, String) {
    match name.rsplit_once('/') {
        Some((f, l)) => (f.trim().to_string(), l.trim().to_string()),
        None => (String::new(), name.trim().to_string()),
    }
}

/// Text styles (`text == true`) or paint styles, ordered by folder then name.
pub fn style_entries(doc: &Document, text: bool) -> Vec<StyleEntry> {
    let mut out: Vec<StyleEntry> = doc
        .styles
        .iter()
        .filter(|(_, s)| matches!(s, Style::Text(_)) == text && (text || matches!(s, Style::Fill(_))))
        .map(|(k, _)| {
            let (folder, leaf) = split_name(doc.style_name(k));
            StyleEntry { key: k.clone(), folder, leaf }
        })
        .collect();
    // Root-level styles first, then folders alphabetically.
    out.sort_by(|a, b| {
        (!a.folder.is_empty(), a.folder.to_lowercase(), a.leaf.to_lowercase()).cmp(&(!b.folder.is_empty(), b.folder.to_lowercase(), b.leaf.to_lowercase()))
    });
    out
}

fn property_of(doc: &Document, key: &str) -> StyleProperty {
    doc.style_meta.get(key).map(|m| m.property).unwrap_or(match doc.styles.get(key) {
        Some(Style::Text(_)) => StyleProperty::Text,
        Some(Style::Effect(_)) => StyleProperty::Effect,
        Some(Style::Grid(_)) => StyleProperty::Grid,
        _ => StyleProperty::Fill,
    })
}

impl App {
    /// Applies the shared style `key` to `sel`: records the reference in
    /// `style_refs` and copies the style's values onto the nodes.
    pub fn apply_style(&mut self, sel: &[NodeId], key: &str) {
        let mut tx = crate::edit::Tx::new();
        self.apply_style_in(&mut tx, sel, key);
        self.run_tx(tx);
    }

    /// [`App::apply_style`] inside a caller-owned transaction.
    pub fn apply_style_in(&mut self, tx: &mut crate::edit::Tx, sel: &[NodeId], key: &str) {
        let Some(style) = self.doc.styles.get(key).cloned() else { return };
        let prop = property_of(&self.doc, key);
        let f = |n: &mut Node| match &style {
            Style::Fill(paints) if prop == StyleProperty::Stroke => {
                n.stroke.paints = paints.clone();
                n.style_refs.insert("stroke".into(), key.into());
            }
            Style::Fill(paints) => {
                match &mut n.kind {
                    NodeKind::Text(t) => t.style.fills = paints.clone(),
                    _ => n.fills = paints.clone(),
                }
                n.style_refs.insert("fill".into(), key.into());
            }
            Style::Text(ts) => {
                if let NodeKind::Text(t) = &mut n.kind {
                    // A text style carries no colour: keep the node's own.
                    t.style = TextStyle { fills: t.style.fills.clone(), ..ts.clone() };
                    for r in &mut t.runs {
                        r.style = TextStyle { fills: r.style.fills.clone(), ..ts.clone() };
                    }
                    n.size = layout::fit_text(t, n.size);
                    n.style_refs.insert("text".into(), key.into());
                }
            }
            Style::Effect(fx) => {
                n.effects = fx.clone();
                n.style_refs.insert("effect".into(), key.into());
            }
            Style::Grid(g) => {
                if let Some(f) = n.kind.frame_props_mut() {
                    f.grids = g.clone();
                    n.style_refs.insert("grid".into(), key.into());
                }
            }
        };
        for id in sel {
            if let Some(n) = tx.ed.node(&mut self.doc, *id) {
                f(n);
            }
            layout::relayout_around(&mut self.doc, &mut tx.ed, *id);
        }
    }

    /// Replaces solid colour `old` by `new` in the whole subtree of the selection (one undo step).
    pub fn replace_selection_color(&mut self, sel: &[NodeId], old: Color, new: Color) {
        let mut tx = crate::edit::Tx::new();
        replace_color(&mut self.doc, &mut tx.ed, sel, old, new);
        self.run_tx(tx);
    }

    /// Creates a new shared text style (one undo step) and returns its key.
    pub fn create_text_style(&mut self, name: &str, style: TextStyle) -> String {
        let key =
            if !self.doc.styles.contains_key(name) && !self.doc.style_meta.contains_key(name) { name.to_string() } else { self.doc.fresh_style_key(name).0 };
        let mut tx = crate::edit::Tx::new();
        let mut styles = self.doc.styles.clone();
        let mut style_meta = self.doc.style_meta.clone();
        styles.insert(key.clone(), Style::Text(TextStyle { fills: Vec::new(), ..style }));
        style_meta.insert(key.clone(), StyleMeta { name: name.to_string(), key: None, description: String::new(), property: StyleProperty::Text });
        if let Err(e) = tx.cmd(&mut self.doc, Command::SetStyles { styles, style_meta }) {
            self.show_toast(format!("Edit failed: {e}"), true);
            return key;
        }
        self.run_tx(tx);
        self.fonts.load_for(&self.doc);
        key
    }

    /// Updates an existing text style (and optionally its display name) and live-propagates
    /// the updated `TextStyle` to all referencing text nodes (preserving each node's and run's
    /// `fills`) in one undoable transaction.
    pub fn update_text_style(&mut self, key: &str, new_name: Option<&str>, new_style: TextStyle) {
        if !self.doc.styles.contains_key(key) {
            return;
        }
        let ids: Vec<NodeId> = self
            .doc
            .nodes
            .iter()
            .filter(|(_, n)| matches!(n.kind, NodeKind::Text(_)) && n.style_refs.get("text").map(String::as_str) == Some(key))
            .map(|(id, _)| *id)
            .collect();
        let mut tx = crate::edit::Tx::new();
        let mut styles = self.doc.styles.clone();
        let mut style_meta = self.doc.style_meta.clone();
        let clean = TextStyle { fills: Vec::new(), ..new_style };
        styles.insert(key.to_string(), Style::Text(clean.clone()));
        if let Some(name) = new_name {
            let meta = style_meta.entry(key.to_string()).or_insert_with(|| StyleMeta {
                name: name.to_string(),
                key: None,
                description: String::new(),
                property: StyleProperty::Text,
            });
            meta.name = name.to_string();
        }
        if let Err(e) = tx.cmd(&mut self.doc, Command::SetStyles { styles, style_meta }) {
            self.show_toast(format!("Edit failed: {e}"), true);
            return;
        }
        for id in ids {
            if let Some(n) = tx.ed.node(&mut self.doc, id) {
                if let NodeKind::Text(t) = &mut n.kind {
                    t.style = TextStyle { fills: t.style.fills.clone(), ..clean.clone() };
                    for r in &mut t.runs {
                        r.style = TextStyle { fills: r.style.fills.clone(), ..clean.clone() };
                    }
                    n.size = layout::fit_text(t, n.size);
                }
            }
            layout::relayout_around(&mut self.doc, &mut tx.ed, id);
        }
        self.run_tx(tx);
        self.fonts.load_for(&self.doc);
    }

    /// Detaches the `"text"` style reference from all selected nodes (one undo step).
    pub fn detach_text_style(&mut self, sel: &[NodeId]) {
        let mut tx = crate::edit::Tx::new();
        for id in sel {
            if self.doc.get(*id).is_some_and(|n| n.style_refs.contains_key("text")) {
                if let Some(n) = tx.ed.node(&mut self.doc, *id) {
                    n.style_refs.remove("text");
                }
            }
        }
        self.run_tx(tx);
    }

    /// Deletes a shared style from `doc.styles` / `doc.style_meta` and clears any matching
    /// `style_refs` on nodes (one undo step).
    pub fn delete_style(&mut self, key: &str) {
        if !self.doc.styles.contains_key(key) && !self.doc.style_meta.contains_key(key) {
            return;
        }
        let ids: Vec<NodeId> = self.doc.nodes.iter().filter(|(_, n)| n.style_refs.values().any(|v| v == key)).map(|(id, _)| *id).collect();
        let mut tx = crate::edit::Tx::new();
        let mut styles = self.doc.styles.clone();
        let mut style_meta = self.doc.style_meta.clone();
        styles.remove(key);
        style_meta.remove(key);
        if let Err(e) = tx.cmd(&mut self.doc, Command::SetStyles { styles, style_meta }) {
            self.show_toast(format!("Edit failed: {e}"), true);
            return;
        }
        for id in ids {
            if let Some(n) = tx.ed.node(&mut self.doc, id) {
                n.style_refs.retain(|_, v| v != key);
            }
        }
        self.run_tx(tx);
    }

    /// Seeds standard HTML/editorial text style presets without overwriting existing styles
    /// that have the same name (one undo step).
    pub fn seed_html_text_presets(&mut self) {
        let presets: [(&str, TextStyle); 10] = [
            ("Heading/H1", TextStyle { font_size: 40.0, font_weight: 700, line_height: LineHeight::Pixels(48.0), letter_spacing: -0.5, ..Default::default() }),
            ("Heading/H2", TextStyle { font_size: 32.0, font_weight: 700, line_height: LineHeight::Pixels(40.0), letter_spacing: -0.3, ..Default::default() }),
            ("Heading/H3", TextStyle { font_size: 24.0, font_weight: 600, line_height: LineHeight::Pixels(32.0), letter_spacing: -0.2, ..Default::default() }),
            ("Heading/H4", TextStyle { font_size: 20.0, font_weight: 600, line_height: LineHeight::Pixels(28.0), ..Default::default() }),
            ("Heading/H5", TextStyle { font_size: 18.0, font_weight: 600, line_height: LineHeight::Pixels(26.0), ..Default::default() }),
            ("Heading/H6", TextStyle { font_size: 16.0, font_weight: 600, line_height: LineHeight::Pixels(24.0), ..Default::default() }),
            ("Body/Regular", TextStyle { font_size: 16.0, font_weight: 400, line_height: LineHeight::Pixels(24.0), ..Default::default() }),
            ("Body/Small", TextStyle { font_size: 14.0, font_weight: 400, line_height: LineHeight::Pixels(20.0), ..Default::default() }),
            ("UI/Label", TextStyle { font_size: 12.0, font_weight: 500, line_height: LineHeight::Pixels(16.0), letter_spacing: 0.2, ..Default::default() }),
            (
                "Code/Mono",
                TextStyle {
                    font_family: "JetBrains Mono".into(),
                    font_size: 13.0,
                    font_weight: 400,
                    line_height: LineHeight::Pixels(20.0),
                    ..Default::default()
                },
            ),
        ];

        let existing_names: std::collections::HashSet<String> = self.doc.styles.keys().map(|k| self.doc.style_name(k).to_string()).collect();
        let mut styles = self.doc.styles.clone();
        let mut style_meta = self.doc.style_meta.clone();
        let mut added = false;
        for (name, ts) in presets {
            if existing_names.contains(name) {
                continue;
            }
            let key = if !styles.contains_key(name) && !style_meta.contains_key(name) {
                name.to_string()
            } else {
                let mut n = 1u32;
                loop {
                    let candidate = format!("{name} {n}");
                    if !styles.contains_key(&candidate) && !style_meta.contains_key(&candidate) {
                        break candidate;
                    }
                    n += 1;
                }
            };
            styles.insert(key.clone(), Style::Text(TextStyle { fills: Vec::new(), ..ts }));
            style_meta.insert(key, StyleMeta { name: name.to_string(), key: None, description: String::new(), property: StyleProperty::Text });
            added = true;
        }
        if !added {
            return;
        }
        let mut tx = crate::edit::Tx::new();
        if let Err(e) = tx.cmd(&mut self.doc, Command::SetStyles { styles, style_meta }) {
            self.show_toast(format!("Edit failed: {e}"), true);
            return;
        }
        self.run_tx(tx);
        self.fonts.load_for(&self.doc);
    }
}

fn same_rgb(a: &Color, b: &Color) -> bool {
    a.to_hex() == b.to_hex()
}

fn paint_lists(n: &Node) -> Vec<&Vec<Paint>> {
    let mut v = vec![&n.fills, &n.stroke.paints];
    if let NodeKind::Text(t) = &n.kind {
        v.push(&t.style.fills);
        v.extend(t.runs.iter().map(|r| &r.style.fills));
    }
    v
}

/// Unique solid colours (opaque RGB) used by the subtrees of `roots`, in order of first use.
pub fn selection_colors(doc: &Document, roots: &[NodeId]) -> Vec<Color> {
    let mut out: Vec<Color> = Vec::new();
    for r in roots {
        doc.walk(*r, |n, _| {
            for list in paint_lists(n) {
                for p in list {
                    if let PaintKind::Solid(c) = &p.kind {
                        let c = Color { a: 1.0, ..*c };
                        if !out.iter().any(|o| same_rgb(o, &c)) {
                            out.push(c);
                        }
                    }
                }
            }
        });
    }
    out
}

/// Replaces solid colour `old` with `new` (alpha of each paint is kept) in the subtrees of `roots`.
pub fn replace_color(doc: &mut Document, ed: &mut Edit, roots: &[NodeId], old: Color, new: Color) {
    let mut ids = Vec::new();
    for r in roots {
        doc.walk(*r, |n, _| ids.push(n.id));
    }
    let swap = |list: &mut Vec<Paint>| {
        for p in list {
            if let PaintKind::Solid(c) = &mut p.kind {
                if same_rgb(c, &old) {
                    *c = Color { a: c.a, ..new };
                }
            }
        }
    };
    for id in ids {
        let has =
            doc.get(id).map(|n| paint_lists(n).iter().any(|l| l.iter().any(|p| matches!(&p.kind, PaintKind::Solid(c) if same_rgb(c, &old))))).unwrap_or(false);
        if !has {
            continue;
        }
        if let Some(n) = ed.node(doc, id) {
            swap(&mut n.fills);
            swap(&mut n.stroke.paints);
            if let NodeKind::Text(t) = &mut n.kind {
                swap(&mut t.style.fills);
                for r in &mut t.runs {
                    swap(&mut r.style.fills);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> (App, NodeId, NodeId, NodeId) {
        let mut d = Document::new("t");
        let page = d.add_page("p");
        let fid = d.alloc_id();
        let mut f = Node::frame(fid, Rect::new(0.0, 0.0, 200.0, 200.0));
        f.fills = vec![Paint::solid(Color::rgb(255, 0, 0))];
        let f = d.insert(page, f).unwrap();
        let rid = d.alloc_id();
        let mut r = Node::rectangle(rid, Rect::new(10.0, 10.0, 50.0, 50.0));
        r.fills = vec![Paint::solid(Color::rgb(255, 0, 0)), Paint::solid(Color::rgb(0, 0, 255))];
        r.stroke.paints = vec![Paint::solid(Color::rgb(0, 255, 0))];
        let r = d.insert(f, r).unwrap();
        let tid = d.alloc_id();
        let t = d
            .insert(
                f,
                Node::text(tid, Rect::new(0.0, 100.0, 50.0, 20.0), "Hi", TextStyle { fills: vec![Paint::solid(Color::rgb(0, 0, 255))], ..Default::default() }),
            )
            .unwrap();
        d.styles.insert("Brand/Primary".into(), Style::Fill(vec![Paint::solid(Color::rgb(1, 2, 3))]));
        d.styles.insert("s2".into(), Style::Text(TextStyle { font_size: 40.0, font_weight: 700, ..Default::default() }));
        d.style_meta.insert("s2".into(), StyleMeta { name: "Heading/Large".into(), ..Default::default() });
        (App::new(d), f, r, t)
    }

    #[test]
    fn entries_use_display_names_and_group_by_prefix() {
        let (app, ..) = app();
        let fills = style_entries(&app.doc, false);
        assert_eq!(fills, vec![StyleEntry { key: "Brand/Primary".into(), folder: "Brand".into(), leaf: "Primary".into() }]);
        let texts = style_entries(&app.doc, true);
        assert_eq!(texts[0].key, "s2");
        assert_eq!((texts[0].folder.as_str(), texts[0].leaf.as_str()), ("Heading", "Large"));
        assert_eq!(split_name("Plain"), (String::new(), "Plain".to_string()));
        assert_eq!(split_name("a/b/c"), ("a/b".to_string(), "c".to_string()));
    }

    #[test]
    fn applying_fill_style_sets_ref_and_values_and_undoes() {
        let (mut app, _f, r, t) = app();
        app.apply_style(&[r, t], "Brand/Primary");
        let rn = app.doc.get(r).unwrap();
        assert_eq!(rn.style_refs.get("fill").map(String::as_str), Some("Brand/Primary"));
        assert_eq!(rn.fills, vec![Paint::solid(Color::rgb(1, 2, 3))]);
        match &app.doc.get(t).unwrap().kind {
            NodeKind::Text(tp) => assert_eq!(tp.style.fills, vec![Paint::solid(Color::rgb(1, 2, 3))]),
            _ => unreachable!(),
        }
        app.undo();
        assert!(app.doc.get(r).unwrap().style_refs.is_empty());
        assert_eq!(app.doc.get(r).unwrap().fills.len(), 2);
    }

    #[test]
    fn applying_text_style_keeps_color_and_skips_shapes() {
        let (mut app, _f, r, t) = app();
        app.apply_style(&[r, t], "s2");
        assert!(app.doc.get(r).unwrap().style_refs.is_empty());
        let n = app.doc.get(t).unwrap();
        assert_eq!(n.style_refs.get("text").map(String::as_str), Some("s2"));
        match &n.kind {
            NodeKind::Text(tp) => {
                assert_eq!(tp.style.font_size, 40.0);
                assert_eq!(tp.style.fills, vec![Paint::solid(Color::rgb(0, 0, 255))]);
                assert!(n.size.y >= 40.0, "auto-resized to the new size");
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn selection_colors_are_unique_across_subtree() {
        let (app, f, ..) = app();
        let cols: Vec<String> = selection_colors(&app.doc, &[f]).iter().map(|c| c.to_hex()).collect();
        assert_eq!(cols, vec!["FF0000", "0000FF", "00FF00"]);
    }

    #[test]
    fn replacing_a_selection_color_edits_everywhere_in_one_step() {
        let (mut app, f, r, t) = app();
        app.replace_selection_color(&[f], Color::rgb(255, 0, 0), Color::rgb(9, 9, 9));
        assert_eq!(app.doc.get(f).unwrap().fills[0].kind, PaintKind::Solid(Color::rgb(9, 9, 9)));
        assert_eq!(app.doc.get(r).unwrap().fills[0].kind, PaintKind::Solid(Color::rgb(9, 9, 9)));
        assert_eq!(app.doc.get(r).unwrap().fills[1].kind, PaintKind::Solid(Color::rgb(0, 0, 255)));
        app.replace_selection_color(&[f], Color::rgb(0, 0, 255), Color::rgb(7, 7, 7));
        match &app.doc.get(t).unwrap().kind {
            NodeKind::Text(tp) => assert_eq!(tp.style.fills[0].kind, PaintKind::Solid(Color::rgb(7, 7, 7))),
            _ => unreachable!(),
        }
        app.undo();
        app.undo();
        assert_eq!(app.doc.get(f).unwrap().fills[0].kind, PaintKind::Solid(Color::rgb(255, 0, 0)));
        assert!(!app.hist.can_undo());
    }

    #[test]
    fn create_update_detach_and_delete_text_style_roundtrip() {
        let (mut app, _f, _r, t) = app();
        let initial_fill = vec![Paint::solid(Color::rgb(0, 0, 255))];

        // Create
        let key = app.create_text_style("Body/Lead", TextStyle { font_size: 20.0, font_weight: 500, ..Default::default() });
        assert_eq!(app.doc.style_name(&key), "Body/Lead");
        assert!(matches!(app.doc.styles.get(&key), Some(Style::Text(ts)) if ts.font_size == 20.0 && ts.font_weight == 500));

        // Apply to text node
        app.apply_style(&[t], &key);
        assert_eq!(app.doc.get(t).unwrap().style_refs.get("text").map(String::as_str), Some(key.as_str()));

        // Update + live propagation preserving node fill
        app.update_text_style(&key, Some("Body/Subtitle"), TextStyle { font_size: 28.0, font_weight: 600, italic: true, ..Default::default() });
        assert_eq!(app.doc.style_name(&key), "Body/Subtitle");
        match &app.doc.get(t).unwrap().kind {
            NodeKind::Text(tp) => {
                assert_eq!(tp.style.font_size, 28.0);
                assert_eq!(tp.style.font_weight, 600);
                assert!(tp.style.italic);
                assert_eq!(tp.style.fills, initial_fill);
            }
            _ => unreachable!(),
        }

        // Undo update restores both style and node
        app.undo();
        assert_eq!(app.doc.style_name(&key), "Body/Lead");
        match &app.doc.get(t).unwrap().kind {
            NodeKind::Text(tp) => assert_eq!(tp.style.font_size, 20.0),
            _ => unreachable!(),
        }

        // Redo update, then detach
        app.redo();
        app.detach_text_style(&[t]);
        assert!(!app.doc.get(t).unwrap().style_refs.contains_key("text"));

        // Undo detach, then delete style (clears ref + removes style)
        app.undo();
        assert_eq!(app.doc.get(t).unwrap().style_refs.get("text").map(String::as_str), Some(key.as_str()));
        app.delete_style(&key);
        assert!(!app.doc.styles.contains_key(&key));
        assert!(!app.doc.style_meta.contains_key(&key));
        assert!(!app.doc.get(t).unwrap().style_refs.contains_key("text"));

        // Undo delete restores style and ref
        app.undo();
        assert!(app.doc.styles.contains_key(&key));
        assert_eq!(app.doc.get(t).unwrap().style_refs.get("text").map(String::as_str), Some(key.as_str()));
    }

    #[test]
    fn seed_html_text_presets_adds_missing_without_overwriting_existing() {
        let (mut app, ..) = app();
        let custom_h1 = TextStyle { font_size: 99.0, font_weight: 800, ..Default::default() };
        app.create_text_style("Heading/H1", custom_h1);

        app.seed_html_text_presets();
        // Existing Heading/H1 was NOT overwritten.
        assert!(matches!(app.doc.styles.get("Heading/H1"), Some(Style::Text(ts)) if ts.font_size == 99.0));
        // Other presets were added.
        for name in ["Heading/H2", "Heading/H3", "Heading/H4", "Heading/H5", "Heading/H6", "Body/Regular", "Body/Small", "UI/Label", "Code/Mono"] {
            assert!(app.doc.styles.contains_key(name), "missing preset {name}");
        }
        // Idempotent second call does nothing.
        let count_before = app.doc.styles.len();
        app.seed_html_text_presets();
        assert_eq!(app.doc.styles.len(), count_before);
    }
}
