//! Right-click context menu for the selection (canvas and layers).

use super::menus::{self, Action};
use crate::app::App;
use crate::widgets::menu::{popup_tree, MenuItem, TreeResult};
use desigma_doc::find::MatchCriteria;
use desigma_doc::NodeKind;
use egui::{Context, Id};

/// A menu entry: leaves run `act`; entries with `kids` open a submenu.
struct Entry {
    item: MenuItem,
    act: Option<Action>,
    kids: Vec<(MenuItem, Action)>,
}

fn leaf(item: MenuItem, act: Action) -> Entry {
    Entry { item, act: Some(act), kids: vec![] }
}

/// The "Select" submenu: structural selection and the "same ..." family.
fn select_submenu(has: bool) -> Entry {
    let same = |label: &str, c: MatchCriteria| (MenuItem::new(label).disabled(!has), Action::SelectSame(c));
    let mut kids = vec![
        (MenuItem::new("Select children").shortcut("Enter").disabled(!has), Action::SelectChildren),
        (MenuItem::new("Select parent").shortcut("Shift+Enter").disabled(!has), Action::SelectParent),
        (MenuItem::new("Select inverse").shortcut("Ctrl+Shift+A"), Action::SelectInverse),
        (MenuItem::new("Select matching layers").shortcut("Ctrl+Alt+A").disabled(!has).sep(), Action::SelectMatching),
    ];
    kids.extend([
        same("Select all with same fill", MatchCriteria::Fill),
        same("Select all with same stroke", MatchCriteria::Stroke),
        same("Select all with same effect", MatchCriteria::Effect),
        same("Select all with same font", MatchCriteria::Font),
        same("Select all with same instance", MatchCriteria::Instance),
    ]);
    Entry { item: MenuItem::new("Select").disabled(!has).sep(), act: None, kids }
}

/// Entries given the current selection.
fn entries(app: &App) -> Vec<Entry> {
    let has = !app.selection.is_empty();
    if !has && !app.is_board() && !app.is_deck() {
        return canvas_entries(app);
    }
    let insts = app.selected_instances();
    let has_inst = !insts.is_empty();
    let any_container =
        app.selection.iter().any(|id| app.doc.get(*id).is_some_and(|n| matches!(n.kind, NodeKind::Group | NodeKind::Frame(_) | NodeKind::Section)));
    let can_create = app
        .selection
        .iter()
        .any(|id| app.doc.get(*id).is_some_and(|n| !matches!(n.kind, NodeKind::Component(_) | NodeKind::ComponentSet(_) | NodeKind::Page { .. })));
    let can_mark = app.selection.iter().any(|id| crate::dev::markable(app, *id));
    let has_status = app.selection.iter().any(|id| app.doc.get(*id).is_some_and(|n| n.dev.status.is_some()));
    let mut list = vec![
        leaf(MenuItem::new("Duplicate").shortcut("Ctrl+D").disabled(!has), Action::Duplicate),
        leaf(MenuItem::new("Group selection").shortcut("Ctrl+G").disabled(!has), Action::Group),
        leaf(MenuItem::new("Frame selection").shortcut("Ctrl+Alt+G").disabled(!has), Action::FrameSelection),
        leaf(MenuItem::new("Ungroup").shortcut("Ctrl+Shift+G").disabled(!any_container), Action::Ungroup),
        leaf(MenuItem::new("Add auto layout").shortcut("Shift+A").disabled(!has).sep(), Action::AutoLayout),
        leaf(MenuItem::new("Create component").shortcut("Ctrl+Alt+K").disabled(!can_create), Action::CreateComponent),
        leaf(MenuItem::new("Combine as variants").shortcut("Ctrl+Shift+K").disabled(!has), Action::CombineVariants),
        leaf(MenuItem::new("Detach instance").shortcut("Ctrl+Alt+B").disabled(!has_inst), Action::Detach),
        leaf(
            MenuItem::new("Go to main component").shortcut(if cfg!(target_os = "macos") { "⌃⌥⌘K" } else { "Ctrl+Alt+Shift+K" }).disabled(!has_inst),
            Action::GoToMain,
        ),
        leaf(MenuItem::new("Reset all changes").disabled(!has_inst).sep(), Action::ResetInstance),
        leaf(MenuItem::new("Bring to front").shortcut("Ctrl+Shift+]").disabled(!has), Action::BringToFront),
        leaf(MenuItem::new("Send to back").shortcut("Ctrl+Shift+[").disabled(!has).sep(), Action::SendToBack),
        select_submenu(has),
        leaf(MenuItem::new("Mark as ready for dev").disabled(!can_mark), Action::MarkReadyForDev),
    ];
    if has_status {
        list.push(leaf(MenuItem::new("Mark as completed"), Action::MarkCompleted));
        list.push(leaf(MenuItem::new("Remove dev status"), Action::ClearDevStatus));
    }
    if app.add_variant_source().is_some() {
        list.push(leaf(MenuItem::new("Add variant").sep(), Action::AddVariant));
    }
    if let Some((_, on)) = app.slot_target() {
        list.push(leaf(MenuItem::new(if on { "Remove slot" } else { "Convert to slot" }).sep(), Action::ToggleSlot));
    } else if app.can_wrap_in_slot() {
        list.push(leaf(MenuItem::new("Wrap in new slot").sep(), Action::WrapInSlot));
    }
    if let Some(slot) = app.selected_slot() {
        let n = app.doc.get(slot);
        let has_kids = n.is_some_and(|n| !n.children.is_empty());
        let modified = n.is_some_and(|n| n.component.overrides.contains(&desigma_doc::OverrideField::SlotContent));
        list.push(leaf(MenuItem::new("Delete contents").disabled(!has_kids), Action::ClearSlot));
        list.push(leaf(MenuItem::new("Reset slot").disabled(!modified).sep(), Action::ResetSlot));
    }
    list.push(leaf(MenuItem::new("Generate image…"), Action::AiGenerate));
    list.push(leaf(MenuItem::new("Edit image with AI…").disabled(app.ai_editable().is_none()).sep(), Action::AiEdit));
    if let [id] = app.selection.as_slice() {
        let disabled = !app.can_rename(*id);
        list.push(leaf(MenuItem::new("Rename").shortcut(if cfg!(target_os = "macos") { "⌘R" } else { "Ctrl+R" }).disabled(disabled), Action::RenameLayer));
    }
    list.push(leaf(MenuItem::new("Delete").shortcut("Del").disabled(!has || app.delete_blocked()), Action::Delete));
    if cfg!(feature = "design-app") {
        let extras = if matches!(app.selection.as_slice(), [id] if app.doc.get(*id).is_some_and(|node| matches!(node.kind, NodeKind::Frame(_)))) {
            frame_entries(app)
        } else {
            Vec::new()
        };
        for extra in extras {
            if !list.iter().any(|item| item.item.label == extra.item.label || (extra.act.is_some() && item.act == extra.act)) {
                list.push(extra);
            }
        }
    }
    list
}

fn canvas_entries(app: &App) -> Vec<Entry> {
    let sidebar = if cfg!(target_os = "macos") { "⌘\\" } else { "Ctrl+\\" };
    let actions = if cfg!(target_os = "macos") { "⌘K" } else { "Ctrl+K" };
    vec![
        leaf(MenuItem::new("Paste here").disabled(app.read_only()).sep(), Action::PasteHere),
        leaf(MenuItem::new("Show/Hide UI").shortcut(sidebar), Action::ToggleSidebar),
        leaf(MenuItem::new("Show/Hide comments").shortcut(if cfg!(target_os = "macos") { "⇧C" } else { "Shift+C" }).sep(), Action::ToggleCommentPins),
        leaf(MenuItem::new("Cursor chat").shortcut("/"), Action::CursorChat),
        leaf(MenuItem::new("Actions…").shortcut(actions), Action::OpenPalette),
        Entry { item: MenuItem::new("Plugins"), act: None, kids: vec![(MenuItem::new("Manage plugins…"), Action::Plugins)] },
        Entry {
            item: MenuItem::new("Widgets"),
            act: None,
            kids: vec![
                (MenuItem::new("Insert component…").disabled(app.read_only()), Action::QuickInsert),
                (MenuItem::new("Browse assets"), Action::BrowseAssets),
            ],
        },
    ]
}

/// Project-editor frame actions, grouped by workflow.
fn frame_entries(app: &App) -> Vec<Entry> {
    let read_only = app.read_only();
    let command = |mac, other| if cfg!(target_os = "macos") { mac } else { other };
    let copy_formats = super::export::COPY_ITEMS.iter().map(|(kind, label)| (MenuItem::new(*label), Action::CopyFormat(*kind))).collect();
    let pages: Vec<_> = app
        .doc
        .pages
        .iter()
        .copied()
        .filter(|id| *id != app.page)
        .filter_map(|id| app.doc.get(id).map(|page| (MenuItem::new(page.name.as_str()), Action::MoveToPage(id))))
        .collect();
    let can_move = !read_only && !pages.is_empty();
    let edit = |label, action| leaf(MenuItem::new(label).disabled(read_only), action);
    let shortcut = |label, key, action| leaf(MenuItem::new(label).shortcut(key).disabled(read_only), action);
    vec![
        leaf(MenuItem::new("Copy").shortcut(command("⌘C", "Ctrl+C")), Action::Copy),
        shortcut("Paste", command("⌘V", "Ctrl+V"), Action::Paste),
        Entry { item: MenuItem::new("Copy as"), act: None, kids: copy_formats },
        leaf(MenuItem::new("Open motion timeline").sep(), Action::OpenMotion),
        Entry { item: MenuItem::new("Move to page").disabled(!can_move), act: None, kids: pages },
        shortcut("Bring to front", command("⇧⌘]", "Ctrl+Shift+]"), Action::BringToFront),
        leaf(MenuItem::new("Send to back").shortcut(command("⇧⌘[", "Ctrl+Shift+[")).disabled(read_only).sep(), Action::SendToBack),
        shortcut("Group selection", command("⌘G", "Ctrl+G"), Action::Group),
        shortcut("Frame selection", command("⌥⌘G", "Ctrl+Alt+G"), Action::FrameSelection),
        edit("Ungroup", Action::Ungroup),
        edit("Flatten", Action::Flatten),
        edit("Outline stroke", Action::OutlineStroke),
        leaf(MenuItem::new("Use as mask").disabled(read_only).sep(), Action::UseAsMask),
        shortcut("Add / remove auto layout", "Shift+A", Action::AutoLayout),
        edit("Create component", Action::CreateComponent),
        leaf(MenuItem::new("Plugins").sep(), Action::Plugins),
        edit("Show / Hide", Action::ShowHide),
        leaf(MenuItem::new("Lock / Unlock").disabled(read_only).sep(), Action::LockUnlock),
        edit("Flip horizontal", Action::Flip(true)),
        edit("Flip vertical", Action::Flip(false)),
        edit("Duplicate", Action::Duplicate),
        leaf(MenuItem::new("Delete").disabled(read_only || app.delete_blocked()), Action::Delete),
    ]
}

/// The action behind an index path of the open menu.
fn resolve(entries: &[Entry], path: &[usize]) -> Option<Action> {
    let e = entries.get(*path.first()?)?;
    match path.get(1) {
        None => e.act,
        Some(k) => e.kids.get(*k).map(|k| k.1),
    }
}

pub fn show(app: &mut App, ctx: &Context) {
    let Some(at) = app.ui.ctx_menu else { return };
    let entries = entries(app);
    let list: Vec<MenuItem> = entries
        .iter()
        .map(|e| {
            let mut it = e.item.clone();
            it.children = e.kids.iter().map(|k| k.0.clone()).collect();
            it
        })
        .collect();
    match popup_tree(
        ctx,
        Id::new(if app.selection.is_empty() { "canvas-menu" } else { "selection-menu" }),
        at,
        if app.selection.is_empty() { 200. } else { 230. },
        &list,
        None,
    ) {
        TreeResult::Picked(path) => {
            app.ui.ctx_menu = None;
            if let Some(a) = resolve(&entries, &path) {
                if a == Action::PasteHere {
                    crate::clipboard::external::paste_at(app, None, Some(at));
                } else {
                    menus::run(app, ctx, a);
                }
            }
        }
        TreeResult::Closed => app.ui.ctx_menu = None,
        TreeResult::Open => {}
    }
}

#[cfg(test)]
pub fn labels(app: &App) -> Vec<String> {
    entries(app).into_iter().map(|e| e.item.label).collect()
}

/// Whether the menu entry `label` is shown disabled for the current selection (tests).
#[cfg(test)]
pub fn is_disabled(app: &App, label: &str) -> Option<bool> {
    entries(app).into_iter().find(|e| e.item.label == label).map(|e| e.item.disabled)
}

/// The draft stays local. Only a submitted message enters transient presence.
pub fn cursor_chat(app: &mut App, ctx: &Context) {
    use egui::Key;
    if app.ui.chat_message.as_ref().is_some_and(|(page, _, end, live)| *end <= app.now || *page != app.page || (*live && !app.collab.connected())) {
        app.ui.chat_message = None;
    }
    if app.ui.chat_input.is_none() && app.ui.chat_message.is_none() {
        return;
    }
    let canvas = app.canvas_rect;
    let pointer = ctx.pointer_hover_pos().filter(|p| canvas.contains(*p)).unwrap_or(canvas.center());
    let pos = egui::pos2((pointer.x + 12.).min(canvas.right() - 220.).max(canvas.left()), (pointer.y + 18.).min(canvas.bottom() - 44.).max(canvas.top()));
    let live = app.collab.connected();
    let Some(mut draft) = app.ui.chat_input.take() else {
        if let Some((_, message, end, _)) = &app.ui.chat_message {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64((*end - app.now).max(0.)));
            egui::Area::new(Id::new("cursor-message")).order(egui::Order::Foreground).interactable(false).fixed_pos(pos).show(ctx, |ui| {
                ui.set_max_width(210.);
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.label(message.as_str());
                });
            });
        }
        return;
    };
    let cancel = ctx.input(|i| i.key_pressed(Key::Escape) || i.pointer.any_pressed());
    let enter = ctx.input(|i| i.key_pressed(Key::Enter));
    egui::Area::new(Id::new("cursor-input")).order(egui::Order::Foreground).fixed_pos(pos).show(ctx, |ui| {
        egui::Frame::popup(ui.style()).show(ui, |ui| {
            let id = Id::new("cursor-draft");
            let field = ui.add(egui::TextEdit::singleline(&mut draft).id(id).desired_width(190.).char_limit(60).hint_text(if live {
                "Chat · Enter to send"
            } else {
                "Cursor chat · local preview"
            }));
            if cancel || enter {
                field.surrender_focus();
            } else {
                field.request_focus();
            }
        });
    });
    if cancel {
        return;
    }
    if enter {
        if !draft.trim().is_empty() {
            app.ui.chat_message = Some((app.page, draft.trim().into(), app.now + 5., live));
        }
    } else {
        app.ui.chat_input = Some(draft);
    }
}
