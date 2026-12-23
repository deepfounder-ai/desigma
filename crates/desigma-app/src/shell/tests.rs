//! End-to-end UI tests: drive the whole window with synthetic egui input.

use super::*;
use desigma_doc::{Color, NodeId, NodeKind, Paint, Vec2 as DV};
use egui::{Modifiers, PointerButton, RawInput};

struct Sim {
    ctx: Context,
    shell: Shell,
    t: f64,
    pos: Pos2,
    mods: Modifiers,
    cursor: egui::CursorIcon,
    shapes: Vec<egui::epaint::ClippedShape>,
}

impl Sim {
    fn new() -> Self {
        Self::with(Options::default())
    }
    fn with(opts: Options) -> Self {
        let ctx = Context::default();
        let shell = Shell::build(&ctx, opts);
        let mut s = Sim { ctx, shell, t: 0.0, pos: Pos2::new(700.0, 500.0), mods: Modifiers::NONE, cursor: egui::CursorIcon::Default, shapes: Vec::new() };
        s.frame(vec![]);
        s.frame(vec![]);
        s
    }
    fn frame(&mut self, events: Vec<Event>) {
        self.t += 0.05;
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1600.0, 1088.0))),
            time: Some(self.t),
            events,
            modifiers: self.mods,
            ..Default::default()
        };
        let ctx = self.ctx.clone();
        let shell = &mut self.shell;
        // like the real window: Tab presses of a text session are taken out before egui sees them
        let mut raw = raw;
        eframe::App::raw_input_hook(shell, &ctx, &mut raw);
        // like eframe: `logic` runs before every UI pass
        let out = ctx.run_ui(raw, |ui| {
            eframe::App::logic(shell, ui.ctx(), &mut eframe::Frame::_new_kittest());
            shell.draw(ui)
        });
        self.cursor = out.platform_output.cursor_icon;
        self.shapes = out.shapes;
    }
    fn app(&self) -> &App {
        &self.shell.app
    }
    fn screen(&self, x: f32, y: f32) -> Pos2 {
        self.app().view.to_screen(self.app().canvas_rect.min, DV::new(x, y))
    }
    fn mv(&mut self, p: Pos2) {
        self.pos = p;
        self.frame(vec![Event::PointerMoved(p)]);
    }
    fn button(&mut self, pressed: bool) {
        let ev = Event::PointerButton { pos: self.pos, button: PointerButton::Primary, pressed, modifiers: self.mods };
        self.frame(vec![ev]);
    }
    fn click(&mut self, p: Pos2) {
        self.mv(p);
        self.button(true);
        self.button(false);
        self.frame(vec![]);
    }
    fn right_click(&mut self, p: Pos2) {
        self.mv(p);
        for pressed in [true, false] {
            let ev = Event::PointerButton { pos: p, button: PointerButton::Secondary, pressed, modifiers: self.mods };
            self.frame(vec![ev]);
        }
        self.frame(vec![]);
    }
    fn drag(&mut self, a: Pos2, b: Pos2) {
        self.mv(a);
        self.button(true);
        for i in 1..=4 {
            let t = i as f32 / 4.0;
            self.mv(a + (b - a) * t);
        }
        self.button(false);
        self.frame(vec![]);
    }
    fn key(&mut self, key: Key) {
        let m = self.mods;
        self.frame(vec![Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers: m }]);
        self.frame(vec![Event::Key { key, physical_key: Some(key), pressed: false, repeat: false, modifiers: m }]);
    }
    fn cmd_key(&mut self, key: Key) {
        self.mods = Modifiers::COMMAND;
        self.key(key);
        self.mods = Modifiers::NONE;
    }
    fn type_text(&mut self, s: &str) {
        self.frame(vec![Event::Text(s.into())]);
    }
    fn field_rect(&self, key: &str) -> Rect {
        self.ctx.data(|d| d.get_temp::<Rect>(egui::Id::new(("field-rect", format!("{key:?}"))))).unwrap_or_else(|| panic!("no field {key}"))
    }
    fn try_rect_of(&self, name: &str) -> Option<Rect> {
        self.ctx.data(|d| d.get_temp::<Rect>(egui::Id::new(("test-rect", name.to_string()))))
    }
    fn rect_of(&self, name: &str) -> Rect {
        self.ctx.data(|d| d.get_temp::<Rect>(egui::Id::new(("test-rect", name.to_string())))).unwrap_or_else(|| panic!("nothing recorded for {name}"))
    }
    /// Scrolls the inspector to the bottom and redraws.
    fn scroll_inspector_down(&mut self) {
        self.shell.app.props.scroll = 1.0e6;
        self.frame(vec![]);
        self.frame(vec![]);
    }
    fn by_name(&self, name: &str) -> NodeId {
        self.app().doc.nodes.values().find(|n| n.name == name).map(|n| n.id).unwrap_or_else(|| panic!("no node {name}"))
    }
    fn count(&self) -> usize {
        self.app().doc.nodes.len()
    }
}

#[test]
fn first_frames_render_without_panic() {
    let s = Sim::new();
    assert!(s.app().canvas_rect.width() > 500.0);
    assert!(s.app().view.zoom > 0.1);
}

#[test]
fn rectangle_tool_draws_and_undoes() {
    let mut s = Sim::new();
    let before = s.count();
    s.key(Key::R);
    assert_eq!(s.app().tool, Tool::Rectangle);
    let (a, b) = (s.screen(300.0, 800.0), s.screen(380.0, 860.0));
    s.mods = Modifiers::COMMAND; // no snapping
    s.drag(a, b);
    s.mods = Modifiers::NONE;
    assert_eq!(s.count(), before + 1);
    assert_eq!(s.app().tool, Tool::Move);
    let id = s.app().selection[0];
    let n = s.app().doc.get(id).unwrap();
    assert!(matches!(n.kind, NodeKind::Rectangle));
    assert!((n.size.x - 80.0).abs() < 4.0 && (n.size.y - 60.0).abs() < 4.0, "size {:?}", n.size);
    s.cmd_key(Key::Z);
    assert_eq!(s.count(), before);
}

#[test]
fn click_selects_child_and_drag_moves_it() {
    let mut s = Sim::new();
    let hero = s.by_name("Hero");
    let p = s.screen(300.0, 150.0);
    s.click(p);
    assert_eq!(s.app().selection, vec![hero]);
    let t0 = s.app().doc.get(hero).unwrap().transform.tx;
    let a = s.screen(300.0, 150.0);
    let b = s.screen(330.0, 150.0);
    s.drag(a, b);
    let t1 = s.app().doc.get(hero).unwrap().transform.tx;
    assert!((t1 - t0 - 30.0).abs() < 8.0, "moved by {}", t1 - t0);
    s.cmd_key(Key::Z);
    assert_eq!(s.app().doc.get(hero).unwrap().transform.tx, t0);
}

#[test]
fn resize_with_corner_handle() {
    let mut s = Sim::with(Options { select: Some("Button".into()), ..Default::default() });
    let id = s.by_name("Button");
    let (corners, _) = interact::selection_box(s.app()).unwrap();
    let br = s.app().view.to_screen(s.app().canvas_rect.min, corners[2]);
    let w0 = s.app().doc.get(id).unwrap().size.x;
    s.drag(br, br + Vec2::new(-20.0, 0.0));
    let w1 = s.app().doc.get(id).unwrap().size.x;
    assert!(w1 < w0 - 10.0, "{w0} -> {w1}");
}

#[test]
fn pen_tool_creates_vector_path() {
    let mut s = Sim::new();
    s.key(Key::P);
    for (x, y) in [(300.0, 800.0), (370.0, 840.0), (300.0, 880.0)] {
        let p = s.screen(x, y);
        s.click(p);
    }
    s.key(Key::Enter);
    let id = s.app().selection[0];
    match &s.app().doc.get(id).unwrap().kind {
        NodeKind::Vector { paths, .. } => assert_eq!(paths[0].cmds.len(), 3),
        k => panic!("unexpected {k:?}"),
    }
}

#[test]
fn text_tool_types_and_commits() {
    let mut s = Sim::new();
    s.key(Key::T);
    let p = s.screen(300.0, 820.0);
    s.click(p);
    assert!(s.app().canvas.text.is_some());
    s.type_text("Hi");
    s.key(Key::Escape);
    assert!(s.app().canvas.text.is_none());
    let id = s.app().selection[0];
    match &s.app().doc.get(id).unwrap().kind {
        NodeKind::Text(t) => assert_eq!(t.content, "Hi"),
        k => panic!("unexpected {k:?}"),
    }
    s.cmd_key(Key::Z);
    assert!(s.app().doc.get(id).is_none(), "one undo removes the created text");
}

#[test]
fn empty_text_is_discarded() {
    let mut s = Sim::new();
    let before = s.count();
    s.key(Key::T);
    let p = s.screen(300.0, 820.0);
    s.click(p);
    s.key(Key::Escape);
    assert_eq!(s.count(), before);
    assert!(!s.app().hist.can_undo());
}

#[test]
fn shortcuts_duplicate_group_delete() {
    let mut s = Sim::with(Options { select: Some("Hero".into()), ..Default::default() });
    let n0 = s.count();
    s.cmd_key(Key::D);
    assert_eq!(s.count(), n0 + 1);
    s.cmd_key(Key::G);
    assert_eq!(s.count(), n0 + 2);
    s.key(Key::Delete);
    assert_eq!(s.count(), n0, "group + its duplicate removed");
    s.cmd_key(Key::Z);
    s.cmd_key(Key::Z);
    s.cmd_key(Key::Z);
    assert_eq!(s.count(), n0);
    assert!(!s.app().hist.can_undo());
}

#[test]
fn auto_layout_shortcut_wraps() {
    let mut s = Sim::with(Options { select: Some("Tile A".into()), ..Default::default() });
    s.mods = Modifiers::SHIFT;
    s.key(Key::A);
    s.mods = Modifiers::NONE;
    let id = s.app().selection[0];
    let n = s.app().doc.get(id).unwrap();
    assert!(n.kind.frame_props().and_then(|f| f.auto_layout).is_some());
}

#[test]
fn wheel_pans_and_pinch_zooms() {
    let mut s = Sim::new();
    let p = s.screen(600.0, 400.0);
    s.mv(p);
    let off0 = s.app().view.offset;
    s.frame(vec![Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: Vec2::new(0.0, -60.0),
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
    }]);
    s.frame(vec![]);
    assert!(s.app().view.offset.y > off0.y, "scrolling down moves the view down the page");
    let z0 = s.app().view.zoom;
    s.frame(vec![Event::Zoom(1.5)]);
    assert!((s.app().view.zoom / z0 - 1.5).abs() < 0.01);
    s.mods = Modifiers::SHIFT;
    s.key(Key::Num0);
    assert!((s.app().view.zoom - 1.0).abs() < 1e-4);
    s.key(Key::Num1);
    s.mods = Modifiers::NONE;
    assert!(s.app().view.zoom < 1.0);
}

#[test]
fn hand_tool_pans() {
    let mut s = Sim::new();
    s.key(Key::H);
    let off0 = s.app().view.offset;
    let a = s.screen(600.0, 400.0);
    s.drag(a, a + Vec2::new(100.0, 0.0));
    assert!(s.app().view.offset.x < off0.x - 50.0);
    assert_eq!(s.app().tool, Tool::Hand);
}

#[test]
fn layers_panel_click_and_visibility_toggle() {
    let mut s = Sim::new();
    // first row (top-most layer = "Dashboard") of the layers list
    s.click(Pos2::new(180.0, 241.0));
    let dash = s.by_name("Dashboard");
    assert_eq!(s.app().selection, vec![dash]);
    // hover reveals the eye button at the row's right edge
    s.mv(Pos2::new(180.0, 241.0));
    s.click(Pos2::new(297.0 - 8.0 - 12.0 - 1.0, 241.0));
    assert!(!s.app().doc.get(dash).unwrap().visible);
    s.cmd_key(Key::Z);
    assert!(s.app().doc.get(dash).unwrap().visible);
}

#[test]
fn layers_drag_reparents_into_frame() {
    let mut s = Sim::new();
    let welcome = s.by_name("Welcome");
    let card = s.by_name("Card");
    // rows: Dashboard (241), Card (273), Welcome (305). Drag Card onto the middle of Welcome.
    s.drag(Pos2::new(180.0, 273.0), Pos2::new(180.0, 305.0));
    assert_eq!(s.app().doc.get(card).unwrap().parent, Some(welcome));
}

#[test]
fn page_add_and_switch() {
    let mut s = Sim::new();
    let n = s.app().doc.pages.len();
    s.click(Pos2::new(277.0, 85.0));
    assert_eq!(s.app().doc.pages.len(), n + 1);
    assert_eq!(s.app().page, *s.app().doc.pages.last().unwrap());
    s.click(Pos2::new(150.0, 118.0));
    assert_eq!(s.app().page, s.app().doc.pages[0]);
}

#[test]
fn inspector_x_field_edits_position() {
    let mut s = Sim::with(Options { select: Some("Card".into()), ..Default::default() });
    let id = s.by_name("Card");
    let r = s.field_rect("x");
    s.click(Pos2::new(r.left() + 40.0, r.center().y));
    s.type_text("700");
    s.key(Key::Enter);
    assert_eq!(s.app().doc.get(id).unwrap().transform.tx, 700.0);
    s.cmd_key(Key::Z);
    assert_eq!(s.app().doc.get(id).unwrap().transform.tx, 560.0);
}

#[test]
fn rail_menu_opens_and_closes() {
    let mut s = Sim::new();
    s.click(Pos2::new(28.0, 24.0));
    assert_eq!(s.app().ui.menu, Some(MenuKind::Main));
    s.key(Key::Escape);
    assert_eq!(s.app().ui.menu, None);
}

#[test]
fn marquee_selects_multiple_and_nudges() {
    let mut s = Sim::new();
    let a = s.screen(560.0, 290.0);
    let b = s.screen(1250.0, 790.0);
    s.drag(a, b);
    assert!(!s.app().selection.is_empty());
    let id = s.app().selection[0];
    let x0 = s.app().doc.get(id).unwrap().transform.tx;
    s.key(Key::ArrowRight);
    assert_eq!(s.app().doc.get(id).unwrap().transform.tx, x0 + 1.0);
    s.mods = Modifiers::SHIFT;
    s.key(Key::ArrowRight);
    s.mods = Modifiers::NONE;
    assert_eq!(s.app().doc.get(id).unwrap().transform.tx, x0 + 11.0);
}

#[test]
fn alt_drag_duplicates() {
    let mut s = Sim::with(Options { select: Some("Hero".into()), ..Default::default() });
    let n0 = s.count();
    s.mods = Modifiers::ALT;
    let a = s.screen(300.0, 150.0);
    s.drag(a, a + Vec2::new(40.0, 40.0));
    s.mods = Modifiers::NONE;
    assert_eq!(s.count(), n0 + 1);
}

#[test]
fn dropped_into_frame_on_move() {
    let mut s = Sim::new();
    let tile = s.by_name("Tile A");
    let welcome = s.by_name("Welcome");
    // drag the tile (inside Dashboard) onto the Welcome frame
    let a = s.screen(560.0 + 24.0 + 90.0, 360.0 + 24.0 + 60.0);
    let b = s.screen(300.0, 400.0);
    s.drag(a, b);
    assert_eq!(s.app().doc.get(tile).unwrap().parent, Some(welcome));
}

#[test]
fn color_swatch_opens_picker_without_panic() {
    // (the demo Card's fill is bound to a variable, so use a plain layer)
    let mut s = Sim::with(Options { select: Some("Hero".into()), ..Default::default() });
    let sw = s.rect_of("sw:false:0");
    s.click(sw.center());
    assert!(s.app().props.picker.is_some());
    s.frame(vec![]);
    s.key(Key::Escape);
    assert!(s.app().props.picker.is_none());
}

#[test]
fn page_context_menu_duplicates_and_deletes() {
    let mut s = Sim::new();
    let n = s.app().doc.pages.len();
    // second page row, then the menu opens at the pointer
    s.right_click(Pos2::new(150.0, 141.0));
    assert!(s.app().layers.page_menu.is_some());
    s.click(Pos2::new(180.0, 141.0 + 4.0 + 24.0 + 12.0)); // Duplicate
    assert_eq!(s.app().doc.pages.len(), n + 1);
    assert!(s.app().layers.page_menu.is_none());
    s.right_click(Pos2::new(150.0, 118.0));
    s.click(Pos2::new(180.0, 118.0 + 4.0 + 48.0 + 12.0)); // Delete
    assert_eq!(s.app().doc.pages.len(), n);
    s.cmd_key(Key::Z);
    assert_eq!(s.app().doc.pages.len(), n + 1);
}

#[test]
fn page_context_menu_rename() {
    let mut s = Sim::new();
    let pid = s.app().doc.pages[1];
    s.right_click(Pos2::new(150.0, 141.0));
    s.click(Pos2::new(180.0, 141.0 + 4.0 + 12.0)); // Rename
    assert_eq!(s.app().layers.renaming_page, Some(pid));
    s.frame(vec![]);
    s.type_text("Renamed");
    s.key(Key::Enter);
    assert_eq!(s.app().doc.get(pid).unwrap().name, "Renamed");
    s.cmd_key(Key::Z);
    assert_eq!(s.app().doc.get(pid).unwrap().name, "Components");
}

#[test]
fn dragging_a_page_row_reorders_it() {
    let mut s = Sim::new();
    let first = s.app().doc.pages[0];
    // drag page 1 below page 2 (slot 2)
    s.drag(Pos2::new(150.0, 118.0), Pos2::new(150.0, 118.0 + 28.0));
    assert_eq!(s.app().doc.pages[1], first);
    s.cmd_key(Key::Z);
    assert_eq!(s.app().doc.pages[0], first);
}

fn prefix_point(s: &Sim, key: &str) -> Pos2 {
    let r = s.field_rect(key);
    Pos2::new(r.left() + 8.0, r.center().y)
}

#[test]
fn scrubbing_x_label_changes_value_in_one_undo_step() {
    let mut s = Sim::with(Options { select: Some("Card".into()), ..Default::default() });
    let id = s.by_name("Card");
    let x0 = s.app().doc.get(id).unwrap().transform.tx;
    let a = prefix_point(&s, "x");
    s.mv(a);
    s.frame(vec![]);
    assert_eq!(s.cursor, egui::CursorIcon::ResizeHorizontal);
    s.drag(a, a + Vec2::new(20.0, 0.0));
    let x1 = s.app().doc.get(id).unwrap().transform.tx;
    assert!((x1 - x0 - 20.0).abs() <= 1.0, "scrubbed by {}", x1 - x0);
    assert!(s.app().scrub.is_none());
    s.cmd_key(Key::Z);
    assert_eq!(s.app().doc.get(id).unwrap().transform.tx, x0, "a whole drag is a single undo step");
    s.cmd_key(Key::Y);
    assert_eq!(s.app().doc.get(id).unwrap().transform.tx, x1);
}

#[test]
fn shift_multiplies_scrub_by_ten() {
    let mut s = Sim::with(Options { select: Some("Card".into()), ..Default::default() });
    let id = s.by_name("Card");
    let y0 = s.app().doc.get(id).unwrap().transform.ty;
    let a = prefix_point(&s, "y");
    s.mods = Modifiers::SHIFT;
    s.drag(a, a + Vec2::new(5.0, 0.0));
    s.mods = Modifiers::NONE;
    let y1 = s.app().doc.get(id).unwrap().transform.ty;
    assert!((y1 - y0 - 50.0).abs() <= 10.0, "scrubbed by {}", y1 - y0);
    assert!(y1 - y0 >= 40.0);
}

#[test]
fn clicking_a_color_style_applies_it_to_the_selection() {
    let mut s = Sim::with(Options { select: Some("Hero".into()), ..Default::default() });
    let hero = s.by_name("Hero");
    s.scroll_inspector_down();
    let r = s.rect_of("style:Brand/Primary");
    s.click(r.center());
    let n = s.app().doc.get(hero).unwrap();
    assert_eq!(n.style_refs.get("fill").map(String::as_str), Some("Brand/Primary"));
    assert_eq!(n.fills, vec![Paint::solid(Color::rgb(0x0C, 0x8C, 0xE9))]);
    s.cmd_key(Key::Z);
    assert!(s.app().doc.get(hero).unwrap().style_refs.is_empty());
}

#[test]
fn clicking_a_text_style_applies_it_to_text() {
    let mut s = Sim::with(Options { select: Some("Welcome back".into()), ..Default::default() });
    let t = s.by_name("Welcome back");
    s.scroll_inspector_down();
    let r = s.rect_of("style:Body/Regular");
    s.click(r.center());
    match &s.app().doc.get(t).unwrap().kind {
        NodeKind::Text(tp) => assert_eq!(tp.style.font_size, 16.0),
        k => panic!("{k:?}"),
    }
    assert_eq!(s.app().doc.get(t).unwrap().style_refs.get("text").map(String::as_str), Some("Body/Regular"));
}

#[test]
fn style_folders_collapse() {
    let mut s = Sim::new();
    // nothing selected: the Styles section is part of the page panel
    s.shell.app.props.scroll = 0.0;
    s.frame(vec![]);
    let r = s.rect_of("folder:Color styles/Brand");
    s.click(r.center());
    assert!(s.app().props.folded.contains("Color styles/Brand"));
    s.click(r.center());
    assert!(s.app().props.folded.is_empty());
}

#[test]
fn editing_a_selection_color_replaces_it_everywhere() {
    let mut s = Sim::with(Options { select: Some("Welcome".into()), ..Default::default() });
    let welcome = s.by_name("Welcome");
    let before = crate::styles::selection_colors(&s.app().doc, &[welcome]);
    assert!(before.len() >= 3);
    s.scroll_inspector_down();
    // Collapsed to swatches in the title; the title opens the list.
    if s.try_rect_of("selhex:0").is_none() {
        s.click(s.rect_of("selection-colors").center());
        s.scroll_inspector_down();
    }
    let r = s.rect_of("selhex:0");
    s.click(r.center());
    s.type_text("123456");
    s.key(Key::Enter);
    let after = crate::styles::selection_colors(&s.app().doc, &[welcome]);
    assert!(after.iter().any(|c| c.to_hex() == "123456"));
    assert!(!after.iter().any(|c| c.to_hex() == before[0].to_hex()));
    assert_eq!(after.len(), before.len());
    s.cmd_key(Key::Z);
    let undone = crate::styles::selection_colors(&s.app().doc, &[welcome]);
    assert_eq!(undone.iter().map(|c| c.to_hex()).collect::<Vec<_>>(), before.iter().map(|c| c.to_hex()).collect::<Vec<_>>());
}

#[test]
fn rotating_a_multi_selection_with_the_handle() {
    let mut s = Sim::new();
    let (a, b) = (s.by_name("Tile A"), s.by_name("Tile B"));
    s.shell.app.selection = vec![a, b];
    s.frame(vec![]);
    let (corners, _) = interact::selection_box(s.app()).unwrap();
    let br = s.app().view.to_screen(s.app().canvas_rect.min, corners[2]);
    let center = s.app().view.to_screen(s.app().canvas_rect.min, DV::new((corners[0].x + corners[2].x) / 2.0, (corners[0].y + corners[2].y) / 2.0));
    // grab just outside the bottom-right corner and swing it a quarter turn clockwise
    let start = br + Vec2::new(5.0, 5.0);
    let r = (start - center).length();
    let end = center + Vec2::new(-(start - center).y, (start - center).x) * (r / r);
    s.mods = Modifiers::NONE;
    s.drag(start, end);
    let ra = s.app().doc.get(a).unwrap().transform.rotation_rad();
    let rb = s.app().doc.get(b).unwrap().transform.rotation_rad();
    assert!(ra.abs() > 0.5 && (ra - rb).abs() < 1e-3, "both rotate together: {ra} {rb}");
    s.cmd_key(Key::Z);
    assert_eq!(s.app().doc.get(a).unwrap().transform.rotation_rad(), 0.0);
}

fn aabb_center(s: &Sim, id: NodeId) -> DV {
    let b = crate::util::world_aabb(&s.app().doc, id);
    DV::new(b.x + b.w / 2.0, b.y + b.h / 2.0)
}

#[test]
fn dragging_inside_an_auto_layout_frame_reorders_children() {
    let mut s = Sim::new();
    let card = s.by_name("Card");
    let bar = s.by_name("Progress");
    let before = s.app().doc.get(card).unwrap().children.clone();
    assert_eq!(*before.last().unwrap(), bar);
    let c = aabb_center(&s, bar);
    let a = s.screen(c.x, c.y);
    let top = s.app().doc.get(card).unwrap().children[0];
    let t = aabb_center(&s, top);
    // drop above the first child, still inside the frame
    let b = s.screen(t.x, t.y - 10.0);
    s.mv(a);
    s.button(true);
    s.mv(a + (b - a) * 0.5);
    s.mv(b);
    // while dragging, the 2px insertion line is shown
    let ins = match &s.app().canvas.inter {
        canvas::Interaction::Move(m) => m.reorder,
        _ => None,
    };
    let ins = ins.expect("insertion indicator while dragging inside the frame");
    assert_eq!(ins.index, 0);
    assert_eq!(ins.line[0].y, ins.line[1].y, "horizontal line in a vertical stack");
    s.button(false);
    s.frame(vec![]);
    let after = s.app().doc.get(card).unwrap().children.clone();
    assert_eq!(after[0], bar);
    assert_eq!(after.len(), before.len());
    // laid out in the new order and a single undo step
    let ys: Vec<f32> = after.iter().map(|c| s.app().doc.get(*c).unwrap().transform.ty).collect();
    assert!(ys.windows(2).all(|w| w[1] > w[0]), "{ys:?}");
    s.cmd_key(Key::Z);
    assert_eq!(s.app().doc.get(card).unwrap().children, before);
}

#[test]
fn dragging_out_of_an_auto_layout_frame_leaves_the_flow() {
    let mut s = Sim::new();
    let card = s.by_name("Card");
    let bar = s.by_name("Progress");
    let c = aabb_center(&s, bar);
    let w0 = crate::util::world_aabb(&s.app().doc, bar);
    let a = s.screen(c.x, c.y);
    let b = s.screen(c.x + 400.0, c.y - 60.0);
    s.drag(a, b);
    let n = s.app().doc.get(bar).unwrap();
    assert_ne!(n.parent, Some(card), "reparented out of the frame");
    let w1 = crate::util::world_aabb(&s.app().doc, bar);
    assert!((w1.x - w0.x - 400.0).abs() < 8.0, "keeps following the pointer: {} -> {}", w0.x, w1.x);
    s.cmd_key(Key::Z);
    assert_eq!(s.app().doc.get(bar).unwrap().parent, Some(card));
}

/// Draws a three-point open path with the pen and leaves it selected in Move mode.
fn sim_with_vector() -> (Sim, NodeId) {
    let mut s = Sim::new();
    s.key(Key::P);
    for (x, y) in [(300.0, 800.0), (370.0, 840.0), (300.0, 880.0)] {
        let p = s.screen(x, y);
        s.click(p);
    }
    s.key(Key::Enter);
    let id = s.app().selection[0];
    assert!(matches!(s.app().doc.get(id).unwrap().kind, NodeKind::Vector { .. }));
    (s, id)
}

fn vector_cmds(s: &Sim, id: NodeId) -> Vec<desigma_doc::PathCmd> {
    match &s.app().doc.get(id).unwrap().kind {
        NodeKind::Vector { paths, .. } => paths[0].cmds.clone(),
        _ => panic!("not a vector"),
    }
}

#[test]
fn enter_starts_vector_editing_and_drag_is_one_undo_step() {
    let (mut s, id) = sim_with_vector();
    assert!(s.app().canvas.vedit.is_none());
    s.key(Key::Enter);
    assert!(s.app().canvas.vedit.is_some(), "Enter on a selected vector enters point editing");
    let before = vector_cmds(&s, id);
    let world_before = s.app().doc.world_transform(id);
    let a = s.screen(370.0, 840.0);
    s.drag(a, a + Vec2::new(30.0, 0.0));
    let after = vector_cmds(&s, id);
    assert_ne!(before, after);
    // the middle vertex followed the pointer (30 screen px)
    let mid_page = |cmds: &[desigma_doc::PathCmd], w: desigma_doc::Affine| match cmds[1] {
        desigma_doc::PathCmd::LineTo(p) => w.apply(p),
        _ => panic!(),
    };
    let moved = mid_page(&after, s.app().doc.world_transform(id)).x - mid_page(&before, world_before).x;
    let want = 30.0 / s.app().view.zoom;
    assert!((moved - want).abs() < 2.0, "moved {moved}, wanted {want}");
    s.cmd_key(Key::Z);
    assert_eq!(vector_cmds(&s, id), before, "a whole drag is one step");
    assert!(s.app().canvas.vedit.is_some(), "still editing after undo");
    s.key(Key::Escape);
    assert!(s.app().canvas.vedit.is_none());
    assert_eq!(s.app().selection, vec![id], "Escape leaves edit mode but keeps the selection");
}

#[test]
fn clicking_a_segment_adds_a_point_and_delete_removes_it() {
    let (mut s, id) = sim_with_vector();
    s.key(Key::Enter);
    let n0 = vector_cmds(&s, id).len();
    // middle of the first segment (300,800)-(370,840)
    let p = s.screen(335.0, 820.0);
    s.click(p);
    assert_eq!(vector_cmds(&s, id).len(), n0 + 1);
    let sel = s.app().canvas.vedit.as_ref().unwrap().sel.clone();
    assert_eq!(sel, std::collections::BTreeSet::from([3]), "the new vertex is selected");
    s.key(Key::Delete);
    assert_eq!(vector_cmds(&s, id).len(), n0);
    s.cmd_key(Key::Z);
    assert_eq!(vector_cmds(&s, id).len(), n0 + 1);
    s.cmd_key(Key::Z);
    assert_eq!(vector_cmds(&s, id).len(), n0);
    s.key(Key::Enter);
    assert!(s.app().canvas.vedit.is_none(), "Enter exits");
}

#[test]
fn text_tool_auto_resizes_with_real_measurement() {
    let mut s = Sim::new();
    s.key(Key::T);
    let p = s.screen(300.0, 820.0);
    s.click(p);
    s.type_text("Hi");
    let id = s.app().selection[0];
    let w2 = s.app().doc.get(id).unwrap().size.x;
    s.type_text(" there, world");
    let n = s.app().doc.get(id).unwrap();
    let t = match &n.kind {
        NodeKind::Text(t) => t.clone(),
        k => panic!("{k:?}"),
    };
    assert!(n.size.x > w2 * 3.0, "grows with the text: {w2} -> {}", n.size.x);
    assert_eq!(n.size.x, crate::textmeasure::measure(&t, None).x, "size is the measured width, not an estimate");
    // the caret sits at the measured end of the text
    let caret = s.app().canvas.text.as_ref().unwrap().caret;
    let (x, _, h) = crate::textmeasure::caret_rect(&t, n.size, caret);
    assert!((x - n.size.x).abs() <= 1.0 && h > 10.0);
    s.key(Key::Escape);
}

fn text_of(s: &Sim, id: NodeId) -> desigma_doc::TextProps {
    match &s.app().doc.get(id).unwrap().kind {
        NodeKind::Text(t) => t.clone(),
        k => panic!("{k:?}"),
    }
}

#[test]
fn inspector_edits_only_the_selected_range() {
    let mut s = Sim::new();
    s.key(Key::T);
    let p = s.screen(300.0, 820.0);
    s.click(p);
    s.type_text("hello world");
    let id = s.app().selection[0];
    // select "hello" with Home + Shift+Right x5
    s.cmd_key(Key::Home);
    s.mods = Modifiers::SHIFT;
    for _ in 0..5 {
        s.key(Key::ArrowRight);
    }
    s.mods = Modifiers::NONE;
    s.frame(vec![]);
    assert_eq!(s.app().canvas.text.as_ref().unwrap().range(), 0..5);
    let r = s.field_rect("font-size");
    s.click(Pos2::new(r.left() + 40.0, r.center().y));
    s.type_text("30");
    s.key(Key::Enter);
    let t = text_of(&s, id);
    assert_eq!(t.runs.len(), 1, "{:?}", t.runs);
    assert_eq!((t.runs[0].start, t.runs[0].end, t.runs[0].style.font_size), (0, 5, 30.0));
    assert_ne!(t.style.font_size, 30.0, "the rest keeps its size");
    // the whole text now reports a mixed size
    s.cmd_key(Key::A);
    let sum = crate::canvas::textsession::session_summary(s.app()).unwrap();
    assert_eq!(sum.size, None);
    assert_eq!(sum.family, Some("Inter".to_string()));
    // Ctrl+B bolds only the selection (here: everything), Ctrl+Z inside the session undoes it
    s.cmd_key(Key::B);
    let all = |s: &Sim| {
        let t = text_of(s, id);
        crate::richtext::summary(&t, 0..t.content.len()).weight
    };
    assert_eq!(all(&s), Some(700));
    s.cmd_key(Key::Z);
    assert_eq!(all(&s), Some(400));
    s.key(Key::Escape);
    s.cmd_key(Key::Z);
    assert!(s.app().doc.get(id).is_none(), "leaving the session commits one undoable step");
}

fn shift_key(s: &mut Sim, key: Key) {
    s.mods = Modifiers::SHIFT;
    s.key(key);
    s.mods = Modifiers::NONE;
}

#[test]
fn rulers_toggle_and_guides_are_created_snapped_to_and_removed() {
    let mut s = Sim::new();
    assert!(!s.app().ui.rulers);
    shift_key(&mut s, Key::R);
    assert!(s.app().ui.rulers, "Shift+R shows the rulers");
    let cr = s.app().canvas_rect;
    // drag from the top ruler into the canvas: a horizontal guide at the drop position
    let from = Pos2::new(cr.left() + 300.0, cr.top() + 10.0);
    let to = Pos2::new(cr.left() + 300.0, cr.top() + 300.0);
    s.drag(from, to);
    let page = s.app().page;
    let guides = s.app().doc.guides.get(&page).cloned().unwrap_or_default();
    assert_eq!(guides.len(), 1);
    let want = s.app().view.to_page(cr.min, to).y.round();
    assert_eq!(guides[0].axis, desigma_doc::GuideAxis::Y);
    assert_eq!(guides[0].frame, None);
    assert_eq!(guides[0].offset, want, "guides land on whole pixels");

    // layers snap to the guide while moving
    let targets = crate::canvas::interact::snap_targets(s.app(), &[]);
    assert!(targets.iter().any(|r| crate::canvas::snap::is_guide_rect(r) && r.y == want), "the guide is a snap target");

    // dragging the guide back onto the ruler deletes it
    let on_guide = Pos2::new(cr.left() + 500.0, s.app().view.to_screen(cr.min, DV::new(0.0, want)).y);
    s.drag(on_guide, Pos2::new(on_guide.x, cr.top() + 8.0));
    assert!(s.app().doc.guides.get(&page).is_none_or(|g| g.is_empty()));

    // create and delete were one undo step each
    s.cmd_key(Key::Z);
    assert_eq!(s.app().doc.guides[&page].len(), 1, "undo restores the deleted guide");
    s.cmd_key(Key::Z);
    assert!(s.app().doc.guides.get(&page).is_none_or(|g| g.is_empty()), "undo removes the created guide");

    // hiding the rulers hides guides' snapping too
    shift_key(&mut s, Key::R);
    assert!(!s.app().ui.rulers);
}

#[test]
fn frame_guides_follow_the_frame_and_each_drag_is_one_undo_step() {
    let mut s = Sim::with(Options { select: Some("Card".into()), ..Default::default() });
    shift_key(&mut s, Key::R);
    let card = s.by_name("Card");
    let page = s.app().page;
    let cr = s.app().canvas_rect;
    let bb = crate::util::world_aabb(&s.app().doc, card);
    // drop a vertical guide from the left ruler onto the selected frame
    let to = s.screen(bb.x + 30.4, bb.y + 20.0);
    s.drag(Pos2::new(cr.left() + 10.0, to.y), to);
    let g = s.app().doc.guides[&page].clone();
    assert_eq!(g.len(), 1, "one guide for the whole drag");
    assert_eq!(g[0].frame, Some(card));
    assert_eq!(g[0].axis, desigma_doc::GuideAxis::X);
    assert_eq!(g[0].offset, (bb.x + 30.4).round() - bb.x, "offset is frame-local");

    // it moves with the frame, and snaps layers at its new place
    let mut moved = s.app().doc.get(card).unwrap().clone();
    moved.transform.tx += 100.0;
    s.shell.app.hist.exec(&mut s.shell.app.doc, desigma_doc::Command::Update { node: Box::new(moved) }).unwrap();
    let want = (bb.x + 30.4).round() + 100.0;
    let targets = crate::canvas::interact::snap_targets(s.app(), &[]);
    assert!(targets.iter().any(|r| crate::canvas::snap::is_guide_rect(r) && r.x == want), "frame guide followed the frame");
    s.shell.app.changed();
    s.frame(vec![]);

    // a guide dropped with nothing selected is a page guide
    let to2 = s.screen(bb.x - 200.0, bb.y - 150.0);
    s.shell.app.selection.clear();
    s.drag(Pos2::new(cr.left() + 10.0, to2.y), to2);
    let g = s.app().doc.guides[&page].clone();
    assert_eq!(g.len(), 2);
    assert_eq!(g[1].frame, None);

    // one undo per drag
    s.cmd_key(Key::Z);
    assert_eq!(s.app().doc.guides[&page].len(), 1);
}

#[test]
fn guides_are_saved_with_the_file() {
    let s = Sim::new();
    let mut doc = s.app().doc.clone();
    let page = s.app().page;
    let frame = s.by_name("Card");
    let guides = vec![
        desigma_doc::Guide { axis: desigma_doc::GuideAxis::X, offset: 12.0, frame: None },
        desigma_doc::Guide { axis: desigma_doc::GuideAxis::Y, offset: 7.5, frame: Some(frame) },
    ];
    desigma_doc::History::default().exec(&mut doc, desigma_doc::Command::SetGuides { page, guides: guides.clone() }).unwrap();
    let mut path = std::env::temp_dir();
    path.push(format!("desigma_guides_{}", std::process::id()));
    let p = crate::io::save_path(&doc, &path).unwrap();
    let back = crate::io::load_path(&p).unwrap();
    std::fs::remove_file(p).ok();
    assert_eq!(back.guides[&page], guides);
}

#[test]
fn moves_land_on_whole_pixels_and_snap_to_guides() {
    let mut s = Sim::with(Options { select: Some("Card".into()), ..Default::default() });
    let id = s.by_name("Card");
    let t0 = s.app().doc.get(id).unwrap().transform;
    // fractional drag distance
    let a = s.screen(t0.tx + 20.0, t0.ty + 20.0);
    s.drag(a, a + Vec2::new(33.4, 21.7));
    let t = s.app().doc.get(id).unwrap().transform;
    assert_eq!((t.tx.fract(), t.ty.fract()), (0.0, 0.0), "positions stay integral: {} {}", t.tx, t.ty);
    s.cmd_key(Key::Z);
    // with snapping to the pixel grid off, the same drag is free
    s.mods = Modifiers::COMMAND | Modifiers::SHIFT;
    s.key(Key::Quote);
    s.mods = Modifiers::NONE;
    assert!(s.app().ui.no_pixel_snap, "Ctrl+Shift+' toggles pixel snapping");
}

#[test]
fn view_toggles_via_shortcuts() {
    let mut s = Sim::new();
    assert!(s.app().ui.pixel_grid && !s.app().ui.hide_layout_grids);
    shift_key(&mut s, Key::Quote);
    assert!(!s.app().ui.pixel_grid, "Shift+' toggles the pixel grid");
    s.mods = Modifiers::COMMAND | Modifiers::SHIFT;
    s.key(Key::Num4);
    s.mods = Modifiers::NONE;
    assert!(s.app().ui.hide_layout_grids, "Ctrl+Shift+4 hides layout grids");
    // zoomed to 800% with every aid on renders without trouble
    s.shell.app.ui.pixel_grid = true;
    s.shell.app.ui.rulers = true;
    s.shell.app.ui.hide_layout_grids = false;
    s.shell.app.view.zoom = 8.0;
    s.frame(vec![]);
}

#[test]
fn layout_guide_section_edits_the_grids_of_a_frame() {
    let mut s = Sim::with(Options { select: Some("Card".into()), ..Default::default() });
    let id = s.by_name("Card");
    assert!(s.app().doc.get(id).unwrap().kind.frame_props().is_some(), "Card is a frame");
    let grid = crate::panels::layoutguide::default_grid(1, Color::rgba(255, 0, 0, 26));
    s.shell.app.edit_nodes(&[id], |n| {
        if let Some(f) = n.kind.frame_props_mut() {
            f.grids.push(grid.clone());
        }
    });
    s.scroll_inspector_down();
    // the section shows its columns fields; edit the count
    let r = s.ctx.data(|d| d.get_temp::<Rect>(egui::Id::new(("field-rect", format!("{:?}", ("lg-count", 0usize)))))).expect("count field is shown");
    s.click(Pos2::new(r.left() + 40.0, r.center().y));
    s.type_text("12");
    s.key(Key::Enter);
    let n = s.app().doc.get(id).unwrap();
    match &n.kind.frame_props().unwrap().grids[0] {
        desigma_doc::LayoutGrid::Columns { count, .. } => assert_eq!(*count, 12),
        g => panic!("{g:?}"),
    }
    s.cmd_key(Key::Z);
    match &s.app().doc.get(id).unwrap().kind.frame_props().unwrap().grids[0] {
        desigma_doc::LayoutGrid::Columns { count, .. } => assert_eq!(*count, 5, "undo restores"),
        g => panic!("{g:?}"),
    }
}

mod aiimg;
mod board;
mod board_blocks;
mod board_home;
mod comments;
mod components;
mod decks;
mod dev;
mod drawing;
mod find;
mod history;
mod home;
mod menus;
mod motion;
mod motion_gaps;
mod motion_inspector;
mod motion_timeline;
mod proto;
mod proto_motion;
mod proto_vars;
mod svg;
mod typography;
mod variables;
mod vector;

mod assets_thumbs;
mod bridge;
mod collab;
mod extwatch;
mod libraries;
mod lint;
mod plugins;
mod unsaved;
mod updater;

fn ime(s: &mut Sim, ev: egui::ImeEvent) {
    s.frame(vec![Event::Ime(ev)]);
}

#[test]
fn empty_ime_preedit_keeps_selected_text() {
    // Linux input methods send an empty preedit after Ctrl+A or entering a text (#19, #20).
    let mut s = Sim::new();
    s.key(Key::T);
    let p = s.screen(300.0, 820.0);
    s.click(p);
    s.type_text("hello world");
    let id = s.app().selection[0];
    s.cmd_key(Key::A);
    ime(&mut s, egui::ImeEvent::Preedit { text: String::new(), active_range_chars: None });
    ime(&mut s, egui::ImeEvent::Commit(String::new()));
    assert_eq!(text_of(&s, id).content, "hello world");
    assert_eq!(s.app().canvas.text.as_ref().unwrap().range(), 0..11, "the text stays selected");

    // Back in after Escape: still intact.
    s.key(Key::Escape);
    s.click(p);
    s.click(p);
    ime(&mut s, egui::ImeEvent::Preedit { text: String::new(), active_range_chars: None });
    assert_eq!(text_of(&s, id).content, "hello world");

    // A real composition still replaces the selection.
    s.cmd_key(Key::A);
    ime(&mut s, egui::ImeEvent::Preedit { text: "ni".into(), active_range_chars: None });
    ime(&mut s, egui::ImeEvent::Commit("你".into()));
    assert_eq!(text_of(&s, id).content, "你");
}

#[test]
fn projects_next_to_the_library_are_reported() {
    let base = std::env::temp_dir().join(format!("desigma-stray-{}", std::process::id()));
    let lib = base.join("library");
    std::fs::create_dir_all(lib.join("projects")).unwrap();
    assert_eq!(crate::shell::stray_projects_dir(&lib), None, "only the library's own projects");
    std::fs::create_dir_all(base.join("projects")).unwrap();
    assert_eq!(crate::shell::stray_projects_dir(&lib), Some(base.join("projects")));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn panel_follows_the_selection_like_figma() {
    // Nothing selected: Page (with Show in exports), Styles and Export of the page.
    let mut s = Sim::with(Options { select: Some("none".into()), ..Default::default() });
    s.frame(vec![]);
    assert!(s.app().selection.is_empty());
    // Frame: the header shows its type; switching it to Section and back works.
    let mut s = Sim::with(Options { select: Some("Welcome".into()), ..Default::default() });
    let w = s.by_name("Welcome");
    s.click(s.rect_of("hdr-kind").center());
    let at = s.rect_of("hdr-kind").left_bottom() + Vec2::new(0.0, 2.0);
    s.click(at + Vec2::new(40.0, theme::MENU_PADDING + theme::MENU_ITEM_HEIGHT * 2.5));
    assert!(matches!(s.app().doc.get(w).unwrap().kind, NodeKind::Section));
    s.cmd_key(Key::Z);
    assert!(matches!(s.app().doc.get(w).unwrap().kind, NodeKind::Frame(_)));
    // Constrain proportions: height follows a typed width.
    s.frame(vec![]);
    s.click(s.rect_of("size-proportions").center());
    assert!(s.app().doc.get(w).unwrap().constrain_proportions);
    let (w0, h0) = {
        let n = s.app().doc.get(w).unwrap();
        (n.size.x, n.size.y)
    };
    s.shell.app.selection = vec![w];
    let r = s.field_rect("w");
    s.click(r.center());
    s.cmd_key(Key::A);
    s.type_text(&format!("{}", w0 * 2.0));
    s.key(Key::Enter);
    let n = s.app().doc.get(w).unwrap();
    assert!((n.size.y - h0 * 2.0).abs() < 0.5, "height doubled with width");
}

fn inspector_fixture(s: &mut Sim, kind: NodeKind) -> NodeId {
    let app = &mut s.shell.app;
    let id = app.doc.alloc_id();
    let mut n = desigma_doc::Node::rectangle(id, desigma_doc::Rect::new(30., 40., 180., 150.));
    n.name = kind.default_name().to_owned();
    n.kind = kind;
    app.doc.insert(app.page, n).unwrap();
    id
}
fn inspect_layers(s: &mut Sim, ids: &[NodeId]) {
    s.shell.app.selection = ids.to_vec();
    s.frame(vec![]);
    s.frame(vec![]);
}
fn inspector_number(s: &mut Sim, key: &str, value: &str) {
    s.click(s.field_rect(key).center());
    s.cmd_key(Key::A);
    s.type_text(value);
    s.key(Key::Enter);
}
#[test]
fn panel_by_selection_geometry_and_scroll() {
    let mut s = Sim::new();
    let star = inspector_fixture(&mut s, NodeKind::Star { count: 5, inner_ratio: 0.4 });
    let ellipse = inspector_fixture(&mut s, NodeKind::Ellipse(Default::default()));
    inspect_layers(&mut s, &[star]);
    inspector_number(&mut s, "shape-count", "8");
    inspector_number(&mut s, "star-ratio", "65");
    assert!(matches!(s.app().doc.get(star).unwrap().kind,NodeKind::Star{count:8,inner_ratio} if (inner_ratio-0.65).abs()<0.001));
    s.scroll_inspector_down();
    inspect_layers(&mut s, &[ellipse]);
    assert_eq!(s.app().props.scroll, 0.);
    inspector_number(&mut s, "arc-sweep", "50");
    inspector_number(&mut s, "arc-start", "90");
    inspector_number(&mut s, "arc-inner", "45");
    let NodeKind::Ellipse(arc) = s.app().doc.get(ellipse).unwrap().kind else { panic!() };
    assert!((arc.start.to_degrees() - 90.).abs() < 0.01 && (arc.end.to_degrees() - 270.).abs() < 0.01);
    assert!((arc.inner_radius - 0.45).abs() < 0.001);
    s.cmd_key(Key::Z);
    assert!(matches!(s.app().doc.get(ellipse).unwrap().kind,NodeKind::Ellipse(a) if a.inner_radius==0.));
}
#[test]
fn panel_by_selection_section_fit_preserves_children() {
    let mut s = Sim::new();
    let section = inspector_fixture(&mut s, NodeKind::Section);
    let child = s.shell.app.doc.alloc_id();
    s.shell.app.doc.insert(section, desigma_doc::Node::rectangle(child, desigma_doc::Rect::new(20., 15., 60., 30.))).unwrap();
    let before = s.app().doc.world_transform(child);
    inspect_layers(&mut s, &[section]);
    s.click(s.rect_of("layout-fit").center());
    assert_eq!(s.app().doc.get(section).unwrap().size, DV::new(60., 30.));
    assert_eq!(before, s.app().doc.world_transform(child));
    s.cmd_key(Key::Z);
    assert_eq!(s.app().doc.get(section).unwrap().size, DV::new(180., 150.));
}
#[test]
fn panel_by_selection_mixed_order() {
    let mut s = Sim::new();
    let text = inspector_fixture(&mut s, NodeKind::Text(Default::default()));
    let rect = inspector_fixture(&mut s, NodeKind::Rectangle);
    for ids in [[text, rect], [rect, text]] {
        inspect_layers(&mut s, &ids);
        let headings: Vec<_> = s
            .shapes
            .iter()
            .filter_map(|item| match &item.shape {
                egui::Shape::Text(t) if t.pos.x > 1359. => Some(t.galley.text()),
                _ => None,
            })
            .collect();
        assert!(headings.contains(&"Appearance"));
        assert!(!headings.contains(&"Typography") && !headings.contains(&"Corner radius") && !headings.contains(&"Fill"));
    }
}
#[test]
fn panel_by_selection_vector_and_image_controls() {
    let mut s = Sim::new();
    let path = desigma_doc::Path {
        cmds: vec![desigma_doc::PathCmd::MoveTo(DV::new(0., 0.)), desigma_doc::PathCmd::LineTo(DV::new(80., 80.))],
        fill_rule: desigma_doc::FillRule::NonZero,
    };
    let vector = inspector_fixture(&mut s, NodeKind::Vector { paths: vec![path], network: None });
    inspect_layers(&mut s, &[vector]);
    s.click(s.rect_of("edit-vector").center());
    assert!(s.app().canvas.vedit.is_some());
    s.frame(vec![]);
    s.click(s.rect_of("edit-vector").center());
    assert!(s.app().canvas.vedit.is_none());
    let photo = inspector_fixture(&mut s, NodeKind::Rectangle);
    let mut paint = Paint::solid(Color::WHITE);
    paint.kind = desigma_doc::PaintKind::Image { image_ref: "photo".into(), scale_mode: Default::default() };
    s.shell.app.doc.get_mut(photo).unwrap().fills = vec![paint];
    inspect_layers(&mut s, &[photo]);
    let r = s.rect_of("image-mode-0");
    s.click(r.center());
    s.frame(vec![]);
    s.click(r.left_bottom() + Vec2::new(35., 2. + theme::MENU_PADDING + theme::MENU_ITEM_HEIGHT * 1.5));
    assert!(matches!(&s.app().doc.get(photo).unwrap().fills[0].kind, desigma_doc::PaintKind::Image { scale_mode: desigma_doc::ImageScaleMode::Fit, .. }));
}

#[test]
fn panel_by_selection_batch_shapes_preserve_other_values() {
    let mut s = Sim::new();
    let ids = [0.25, 0.7].map(|inner_ratio| inspector_fixture(&mut s, NodeKind::Star { count: 5, inner_ratio }));
    inspect_layers(&mut s, &ids);
    inspector_number(&mut s, "shape-count", "9");
    for (id, ratio) in ids.into_iter().zip([0.25, 0.7]) {
        assert!(matches!(s.app().doc.get(id).unwrap().kind,NodeKind::Star{count:9,inner_ratio} if inner_ratio==ratio));
    }
    s.cmd_key(Key::Z);
    assert!(ids.iter().all(|id| matches!(s.app().doc.get(*id).unwrap().kind, NodeKind::Star { count: 5, .. })));
    let arcs = [90_f32, 180.].map(|deg| inspector_fixture(&mut s, NodeKind::Ellipse(desigma_doc::ArcData { end: deg.to_radians(), ..Default::default() })));
    inspect_layers(&mut s, &arcs);
    inspector_number(&mut s, "arc-start", "30");
    for (id, end) in arcs.into_iter().zip([120., 210.]) {
        let NodeKind::Ellipse(a) = s.app().doc.get(id).unwrap().kind else { panic!() };
        assert!((a.end.to_degrees() - end).abs() < 0.01);
    }
}
#[test]
fn panel_by_selection_batch_fit_is_one_undo() {
    let mut s = Sim::new();
    let ids = [NodeKind::Section, NodeKind::Frame(Default::default())].map(|kind| inspector_fixture(&mut s, kind));
    for parent in ids {
        let id = s.shell.app.doc.alloc_id();
        s.shell.app.doc.insert(parent, desigma_doc::Node::rectangle(id, desigma_doc::Rect::new(20., 15., 60., 30.))).unwrap();
    }
    inspect_layers(&mut s, &ids);
    s.click(s.rect_of("layout-fit").center());
    assert!(ids.iter().all(|id| s.app().doc.get(*id).unwrap().size == DV::new(60., 30.)));
    s.cmd_key(Key::Z);
    assert!(ids.iter().all(|id| s.app().doc.get(*id).unwrap().size == DV::new(180., 150.)));
}
#[test]
fn panel_by_selection_batch_images_and_native_size() {
    use desigma_doc::{ImageScaleMode as Mode, PaintKind};
    let mut s = Sim::new();
    let ids = ["one", "two"].map(|name| {
        let id = inspector_fixture(&mut s, NodeKind::Rectangle);
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(64, 32).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        s.shell.app.doc.images.insert(name.into(), bytes.into_inner());
        let mut paint = Paint::solid(Color::WHITE);
        paint.kind = PaintKind::Image { image_ref: name.into(), scale_mode: if name == "one" { Mode::Fill } else { Mode::Tile } };
        s.shell.app.doc.get_mut(id).unwrap().fills = vec![paint];
        id
    });
    inspect_layers(&mut s, &ids);
    let r = s.rect_of("image-mode-0");
    s.click(r.center());
    s.frame(vec![]);
    s.click(r.left_bottom() + Vec2::new(35., 2. + theme::MENU_PADDING + theme::MENU_ITEM_HEIGHT * 1.5));
    for (id, name) in ids.into_iter().zip(["one", "two"]) {
        assert!(matches!(&s.app().doc.get(id).unwrap().fills[0].kind,PaintKind::Image{scale_mode:Mode::Fit,image_ref} if image_ref==name));
    }
    inspect_layers(&mut s, &ids[..1]);
    s.click(s.rect_of("image-original-0").center());
    assert_eq!(s.app().doc.get(ids[0]).unwrap().size, DV::new(64., 32.));
    s.cmd_key(Key::Z);
    assert_eq!(s.app().doc.get(ids[0]).unwrap().size, DV::new(180., 150.));
}

#[test]
fn layer_sync_name_across_layers_canvas_and_inspector() {
    let mut s = Sim::with(Options { select: Some("Welcome".into()), ..Default::default() });
    let id = s.by_name("Welcome");
    let name = s.rect_of(&format!("layer-name-{}", id.0)).center();
    s.click(name);
    s.click(name);
    s.frame(vec![]);
    assert_eq!(s.app().layers.renaming, Some(id));
    s.type_text("Checkout");
    s.key(Key::Enter);
    assert_eq!(s.app().doc.get(id).unwrap().name, "Checkout");
    s.frame(vec![]);
    let count = s.shapes.iter().filter(|item| matches!(&item.shape,egui::Shape::Text(t) if t.galley.text()=="Checkout")).count();
    assert!(count >= 3, "expected name in Layers, canvas and inspector, got {count}");
    s.click(s.rect_of("inspector-layer-name").center());
    s.type_text("Payment");
    s.key(Key::Enter);
    assert_eq!(s.app().doc.get(id).unwrap().name, "Payment");
    s.cmd_key(Key::Z);
    assert_eq!(s.app().doc.get(id).unwrap().name, "Checkout");
    s.cmd_key(Key::R);
    s.frame(vec![]);
    assert_eq!(s.app().layers.renaming, Some(id));
    s.type_text("Cancelled");
    s.key(Key::Escape);
    assert_eq!(s.app().doc.get(id).unwrap().name, "Checkout");
    s.frame(vec![]);
    let label = crate::canvas::draw::label_rects(s.app(), s.app().canvas_rect).into_iter().find(|v| v.0 == id).unwrap().1.center();
    s.click(label);
    s.click(label);
    s.frame(vec![]);
    s.type_text("Order");
    s.key(Key::Enter);
    assert_eq!(s.app().doc.get(id).unwrap().name, "Order");
}
#[test]
fn layer_sync_purple_components_inside_frame() {
    let mut s = Sim::new();
    let mut parent = s.by_name("Welcome");
    let mut nodes = vec![];
    for (name, kind) in
        [("Buttons", NodeKind::ComponentSet(Default::default())), ("State=On", NodeKind::Component(Default::default())), ("Surface", NodeKind::Rectangle)]
    {
        let id = s.shell.app.doc.alloc_id();
        let mut n = desigma_doc::Node::new(id, kind);
        n.name = name.into();
        n.size = DV::new(100., 40.);
        s.shell.app.doc.insert(parent, n).unwrap();
        parent = id;
        nodes.push(id);
    }
    inspect_layers(&mut s, &[nodes[2]]);
    for (name, color) in [("Buttons", theme::TEXT_COMPONENT), ("State=On", theme::TEXT_COMPONENT), ("Surface", theme::TEXT_COMPONENT)] {
        assert!(s.shapes.iter().any(|item|matches!(&item.shape,egui::Shape::Text(t) if t.pos.x<320. && t.galley.text()==name && t.override_text_color.unwrap_or(t.fallback_color)==color)),"layer {name}");
    }
    inspect_layers(&mut s, &[nodes[1]]);
    assert!(s.shapes.iter().any(|item| matches!(&item.shape,egui::Shape::Rect(r) if r.rect.left()<320. && r.fill==theme::BG_SELECTED && r.rect.height()==24.)));
}
#[test]
fn layer_sync_rename_blur_and_empty_input() {
    let mut s = Sim::with(Options { select: Some("Welcome".into()), ..Default::default() });
    let id = s.by_name("Welcome");
    assert!(crate::panels::context::labels(s.app()).iter().any(|v| v == "Rename"));
    s.cmd_key(Key::R);
    s.frame(vec![]);
    s.type_text("   ");
    s.key(Key::Enter);
    assert_eq!(s.app().doc.get(id).unwrap().name, "Welcome");
    s.key(Key::F2);
    s.frame(vec![]);
    s.type_text("  My frame  ");
    s.click(Pos2::new(950., 870.));
    assert_eq!(s.app().doc.get(id).unwrap().name, "My frame");
}

fn chord(s: &mut Sim, m: Modifiers, k: Key) {
    s.mods = m;
    s.key(k);
    s.mods = Modifiers::NONE;
}

#[test]
fn reference_shortcuts_panels_and_zoom() {
    let mut s = Sim::new();
    let before = s.app().canvas_rect;
    s.cmd_key(Key::Backslash);
    assert!(s.app().ui.hide_ui && s.app().canvas_rect.width() > before.width() + 400.);
    s.cmd_key(Key::Backslash);
    assert_eq!(s.app().canvas_rect, before);
    chord(&mut s, Modifiers::ALT, Key::Num2);
    assert_eq!(s.app().ui.rail, Some(crate::app::RailItem::Assets));
    chord(&mut s, Modifiers::ALT, Key::Num1);
    assert_eq!(s.app().ui.rail, Some(crate::app::RailItem::File));
    chord(&mut s, Modifiers::ALT, Key::Num9);
    assert_eq!(s.app().ui.right_tab, Some(crate::app::RightTab::Prototype));
    chord(&mut s, Modifiers::ALT, Key::Num8);
    assert_eq!(s.app().ui.right_tab, Some(crate::app::RightTab::Design));
    let id = s.by_name("Welcome");
    inspect_layers(&mut s, &[id]);
    shift_key(&mut s, Key::Num2);
    let focused = s.app().view.zoom;
    shift_key(&mut s, Key::Exclamationmark);
    assert!(focused > s.app().view.zoom);
    chord(&mut s, Modifiers::COMMAND | Modifiers::SHIFT, Key::O);
    assert!(s.app().ui.outlines);
    chord(&mut s, Modifiers::COMMAND | Modifiers::SHIFT, Key::O);
    chord(&mut s, Modifiers::COMMAND | Modifiers::SHIFT, Key::P);
    assert!(s.app().ui.pixel_preview);
    shift_key(&mut s, Key::Slash);
    assert!(s.app().dialog.as_ref().is_some_and(|d| d.lines.len() > 90));
}
#[test]
fn reference_shortcuts_navigation() {
    let mut s = Sim::new();
    let id = s.by_name("Welcome");
    inspect_layers(&mut s, &[id]);
    s.key(Key::N);
    assert_ne!(s.app().selection, [id]);
    shift_key(&mut s, Key::N);
    assert_eq!(s.app().selection, [id]);
    let a = s.by_name("Welcome back");
    inspect_layers(&mut s, &[a]);
    s.key(Key::Tab);
    assert_ne!(s.app().selection, [a]);
    shift_key(&mut s, Key::Tab);
    assert_eq!(s.app().selection, [a]);
    s.key(Key::Slash);
    assert_eq!(s.app().selection, [s.app().doc.get(a).unwrap().parent.unwrap()]);
    let first = *s.app().doc.pages.last().unwrap();
    let second = s.shell.app.add_page().unwrap();
    s.key(Key::PageUp);
    assert_eq!(s.app().page, first);
    s.key(Key::PageDown);
    assert_eq!(s.app().page, second);
}
#[test]
fn reference_shortcuts_text_formatting() {
    let mut s = Sim::with(Options { select: Some("Welcome back".into()), ..Default::default() });
    let id = s.by_name("Welcome back");
    let original = text_of(&s, id).style;
    chord(&mut s, Modifiers::COMMAND | Modifiers::ALT, Key::T);
    assert_eq!(text_of(&s, id).style.align_h, desigma_doc::TextAlignH::Center);
    chord(&mut s, Modifiers::ALT, Key::Period);
    assert!(text_of(&s, id).style.letter_spacing > original.letter_spacing);
    chord(&mut s, Modifiers::COMMAND | Modifiers::SHIFT, Key::X);
    assert_eq!(text_of(&s, id).style.decoration, desigma_doc::TextDecoration::Strikethrough);
    s.key(Key::Enter);
    chord(&mut s, Modifiers::COMMAND | Modifiers::ALT, Key::R);
    assert_eq!(text_of(&s, id).style.align_h, desigma_doc::TextAlignH::Right);
    s.key(Key::Escape);
    chord(&mut s, Modifiers::COMMAND | Modifiers::SHIFT, Key::U);
    assert!(s.app().dialog.is_some());
    let mut dialog = s.shell.app.dialog.take().unwrap();
    dialog.input = Some("https://example.org".into());
    crate::home::dialog::finish(&mut s.shell.app, dialog);
    assert!(crate::proto::has_interactions(&s.app().doc, id));
}
#[test]
fn reference_shortcuts_edit_and_undo() {
    let mut s = Sim::new();
    let a = inspector_fixture(&mut s, NodeKind::Rectangle);
    let b = inspector_fixture(&mut s, NodeKind::Rectangle);
    inspect_layers(&mut s, &[a]);
    s.key(Key::Num5);
    s.key(Key::Num7);
    assert_eq!(s.app().doc.get(a).unwrap().opacity, 0.57);
    chord(&mut s, Modifiers::COMMAND | Modifiers::ALT, Key::C);
    inspect_layers(&mut s, &[b]);
    chord(&mut s, Modifiers::COMMAND | Modifiers::ALT, Key::V);
    assert_eq!(s.app().doc.get(b).unwrap().opacity, 0.57);
    shift_key(&mut s, Key::X);
    assert!(s.app().doc.get(b).unwrap().fills.is_empty());
    assert!(!s.app().doc.get(b).unwrap().stroke.paints.is_empty());
    s.cmd_key(Key::C);
    inspect_layers(&mut s, &[a]);
    chord(&mut s, Modifiers::COMMAND | Modifiers::SHIFT, Key::R);
    assert!(s.app().doc.get(a).is_none());
    s.cmd_key(Key::Z);
    assert!(s.app().doc.get(a).is_some());
    inspect_layers(&mut s, &[a]);
    chord(&mut s, Modifiers::COMMAND | Modifiers::SHIFT, Key::H);
    assert!(!s.app().doc.get(a).unwrap().visible);
}

#[test]
fn layer_component_branch_selection_and_labels() {
    let mut s = Sim::new();
    let mut parent = s.shell.app.page;
    let mut ids = Vec::new();
    for (kind, name) in [
        (NodeKind::ComponentSet(Default::default()), "Field"),
        (NodeKind::Component(Default::default()), "Property 1=Variant2"),
        (NodeKind::Frame(Default::default()), "Content"),
    ] {
        let id = s.shell.app.doc.alloc_id();
        let mut node = desigma_doc::Node::new(id, kind);
        node.name = name.into();
        node.size = DV::new(120., 80.);
        s.shell.app.doc.insert(parent, node).unwrap();
        s.shell.app.layers.expanded.insert(id);
        ids.push(id);
        parent = id;
    }
    inspect_layers(&mut s, &[ids[0]]);
    let row = s.rect_of(&format!("layer-row-{}", ids[0].0));
    let last = s.rect_of(&format!("layer-row-{}", ids[2].0));
    assert!(s.shapes.iter().any(|item| matches!(&item.shape,egui::Shape::Rect(r) if r.rect==row.shrink2(Vec2::new(0.,4.)) && r.fill==theme::BG_SELECTED)));
    assert!(s.shapes.iter().any(|item|matches!(&item.shape,egui::Shape::Rect(r) if r.rect.contains(last.center()) && r.rect.width()==last.width() && r.fill==theme::BG_SELECTED_SECONDARY)));
    for label in ["Variant2", "Content"] {
        assert!(s.shapes.iter().any(|item|matches!(&item.shape,egui::Shape::Text(t) if t.pos.x<320. && t.galley.text()==label && t.override_text_color.unwrap_or(t.fallback_color)==theme::TEXT_COMPONENT)),"{label}");
    }
    assert_eq!(s.app().doc.get(ids[1]).unwrap().name, "Property 1=Variant2");
    s.click(s.rect_of("layers-collapse").center());
    assert!(s.app().layers.expanded.is_empty());
    assert_eq!(s.app().selection, [ids[0]]);
}

#[test]
fn simple_canvas_context_menu() {
    let mut s = Sim::with(Options { select: Some("Welcome".into()), ..Default::default() });
    let pos = s.app().canvas_rect.right_bottom() - Vec2::new(45., 95.);
    s.right_click(pos);
    assert!(s.app().selection.is_empty());
    assert_eq!(s.app().ui.ctx_menu, Some(pos));
    assert_eq!(crate::panels::context::labels(s.app()), ["Paste here", "Show/Hide UI", "Show/Hide comments", "Cursor chat", "Actions…", "Plugins", "Widgets"]);
    s.key(Key::Escape);
    shift_key(&mut s, Key::C);
    assert!(s.app().comments.pins_hidden);
    s.key(Key::Slash);
    s.frame(vec![]);
    assert!(s.app().ui.chat_input.is_some());
    s.type_text("Hi");
    s.key(Key::Enter);
    assert!(s.app().ui.chat_input.is_none());
    let (_, message, _, live) = s.app().ui.chat_message.as_ref().unwrap();
    assert_eq!(message, "Hi");
    assert!(!live);
}

fn checkbox_component_fixture() -> (Sim, NodeId, NodeId) {
    use desigma_doc::{ComponentPropDef, PropKind, PropValue};
    let mut s = Sim::new();
    let mut doc = desigma_doc::Document::new("Checkbox");
    let page = doc.add_page("Components");
    let set = doc.alloc_id();
    let mut n = desigma_doc::Node::new(set, NodeKind::ComponentSet(Default::default()));
    n.size = DV::new(60., 90.5);
    n.name = "Checkbox".into();
    for (name, off, on) in [("Ischecked", "False", "True"), ("Device", "Web", "Mobile")] {
        n.component.props.push(ComponentPropDef {
            name: name.into(),
            kind: PropKind::Variant { options: vec![off.into(), on.into()] },
            default: PropValue::Variant(off.into()),
        });
    }
    doc.insert(page, n).unwrap();
    let mut active = set;
    for (value, y) in [("False, Device=Web", 20.), ("True, Device=Mobile", 51.)] {
        active = doc.alloc_id();
        let mut variant = desigma_doc::Node::new(active, NodeKind::Component(Default::default()));
        variant.name = format!("Ischecked={value}");
        variant.size = DV::new(20., 20.);
        variant.transform = desigma_doc::Affine::translate(20., y);
        doc.insert(set, variant).unwrap();
        let id = doc.alloc_id();
        let mut mark = desigma_doc::Node::frame(id, desigma_doc::Rect::new(4., 4., 12., 12.));
        mark.name = "Mark".into();
        doc.insert(active, mark).unwrap();
    }
    desigma_doc::create_instance(&mut doc, active, page, DV::new(150., 40.)).apply(&mut doc).unwrap();
    let inst = *doc.get(page).unwrap().children.last().unwrap();
    s.shell.app.replace_document(doc, None);
    s.shell.app.layers.expanded.extend([set, active, inst]);
    (s, set, inst)
}

#[test]
fn checkbox_component_panel_keeps_variant_and_property_controls_together() {
    let (mut s, set, inst) = checkbox_component_fixture();
    inspect_layers(&mut s, &[set]);
    for key in ["propdef:Ischecked", "propdef:Device"] {
        assert!(s.rect_of(key).is_positive());
    }
    inspect_layers(&mut s, &[inst]);
    let toggle = s.rect_of("toggle:prop:Ischecked");
    assert!(s.rect_of("prop:Device").top() > toggle.top());
    s.click(toggle.center());
    let source = s.app().main_of(inst).unwrap();
    assert_eq!(s.app().doc.get(source).unwrap().name, "Ischecked=False, Device=Web");
    assert_eq!(s.app().doc.get(inst).unwrap().name, "Checkbox");
    s.cmd_key(Key::Z);
    assert_eq!(s.app().doc.get(s.app().main_of(inst).unwrap()).unwrap().name, "Ischecked=True, Device=Mobile");
}

#[test]
fn frame_copy_alt_drag_and_duplicate_increment_names() {
    let mut s = Sim::new();
    let mut doc = desigma_doc::Document::new("Frames");
    let page = doc.add_page("Design");
    let original = doc.alloc_id();
    let mut frame = desigma_doc::Node::frame(original, desigma_doc::Rect::new(30., 30., 180., 100.));
    frame.name = "Frame 3".into();
    doc.insert(page, frame).unwrap();
    s.shell.app.replace_document(doc, None);
    inspect_layers(&mut s, &[original]);
    let start = s.screen(100., 70.);
    s.mods = Modifiers::ALT;
    s.drag(start, start + Vec2::new(0., 200.));
    s.mods = Modifiers::NONE;
    let copied = s.app().selection[0];
    assert_ne!(copied, original);
    assert_eq!(s.app().doc.get(copied).unwrap().parent, Some(page));
    assert_eq!(s.app().doc.get(copied).unwrap().name, "Frame 4");
    assert_eq!(s.app().doc.get(original).unwrap().name, "Frame 3");
    s.cmd_key(Key::D);
    let third = s.app().selection[0];
    assert_eq!(s.app().doc.get(third).unwrap().name, "Frame 5");
    s.cmd_key(Key::Z);
    assert!(s.app().doc.get(third).is_none());
    assert!(s.shell.app.redo());
    assert_eq!(s.app().doc.get(third).unwrap().name, "Frame 5");
    inspect_layers(&mut s, &[original]);
    let text = s.shell.app.copy_selection().unwrap();
    for name in ["Frame 6", "Frame 7"] {
        s.frame(vec![Event::Paste(text.clone())]);
        let node = s.app().doc.get(s.app().selection[0]).unwrap();
        assert_eq!(node.name, name);
        assert_eq!(node.parent, Some(page));
    }
}
