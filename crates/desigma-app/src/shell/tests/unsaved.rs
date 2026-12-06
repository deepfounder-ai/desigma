//! Opening a file or link over unsaved work asks first (see `unsaved.rs`).

use super::*;
use crate::collab::link::HostEv;
use crate::collab::tests::{MemHost, Net};
use crate::instance::Open;
use desigma_collab::Role;

fn click_named(s: &mut Sim, name: &str) {
    let r = s.rect_of(name);
    s.click(r.center());
}

#[test]
fn opens_over_unsaved_work_ask_first() {
    let mut s = Sim::new();
    // a clean document is replaced without a question
    s.shell.app.request_open(Open::Link("desigma://join/abc".into()));
    assert!(s.app().pending_open.is_none() && s.app().collab.join.is_some());
    s.shell.app.collab.join = None;
    // an edited one waits for the answer
    s.shell.app.file_hash = Some(crate::home::session::doc_hash(&s.shell.app.doc));
    s.shell.app.doc.name = "Edited".into();
    s.shell.app.request_open(Open::Link("desigma://join/abc".into()));
    s.frame(vec![]);
    s.frame(vec![]);
    assert!(s.app().pending_open.is_some() && s.app().collab.join.is_none());
    click_named(&mut s, "unsaved-cancel");
    s.frame(vec![]);
    assert!(s.app().pending_open.is_none() && s.app().collab.join.is_none(), "cancel keeps everything");
    s.shell.app.request_open(Open::Link("desigma://join/abc".into()));
    s.frame(vec![]);
    s.frame(vec![]);
    click_named(&mut s, "unsaved-discard");
    s.frame(vec![]);
    assert!(s.app().pending_open.is_none() && s.app().collab.join.is_some(), "discard goes ahead");
}

#[test]
fn a_live_session_also_asks_before_opening_something() {
    let mut s = Sim::new();
    let net = Net::default();
    s.shell.app.start_sharing_with(Box::new(MemHost(net.clone())), false, false, Role::Editor);
    net.borrow_mut().host.push_back(HostEv::Ready { link: "desigma://join/abcdefghijklmnop".into() });
    for _ in 0..4 {
        s.frame(vec![]);
    }
    s.shell.app.request_open(Open::File(std::env::temp_dir().join("x.desigma")));
    assert!(s.app().pending_open.is_some());
    s.frame(vec![]);
    s.frame(vec![]);
    click_named(&mut s, "unsaved-cancel");
    s.frame(vec![]);
    assert!(s.app().pending_open.is_none() && s.app().collab.hosting());
}

fn run_close_request(s: &mut Sim) -> Vec<egui::ViewportCommand> {
    s.t += 0.05;
    let mut raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1600.0, 1088.0))),
        time: Some(s.t),
        modifiers: s.mods,
        ..Default::default()
    };
    raw.viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
    let ctx = s.ctx.clone();
    let shell = &mut s.shell;
    eframe::App::raw_input_hook(shell, &ctx, &mut raw);
    let out = ctx.run_ui(raw, |ui| {
        eframe::App::logic(shell, ui.ctx(), &mut eframe::Frame::_new_kittest());
        shell.draw(ui)
    });
    s.cursor = out.platform_output.cursor_icon;
    s.shapes = out.shapes;
    out.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.commands.clone()).unwrap_or_default()
}

#[test]
fn closing_clean_document_does_not_prompt() {
    let mut s = Sim::new();
    let cmds = run_close_request(&mut s);
    assert!(!s.app().pending_close);
    assert!(!cmds.contains(&egui::ViewportCommand::CancelClose));
}

#[test]
fn closing_unsaved_document_prompts_and_cancel_keeps_open() {
    let mut s = Sim::new();
    s.shell.app.file_hash = Some(crate::home::session::doc_hash(&s.shell.app.doc));
    s.shell.app.doc.name = "Edited".into();
    let cmds = run_close_request(&mut s);
    assert!(cmds.contains(&egui::ViewportCommand::CancelClose));
    assert!(s.app().pending_close);
    s.frame(vec![]);
    click_named(&mut s, "unsaved-cancel");
    s.frame(vec![]);
    assert!(!s.app().pending_close);
    assert!(!s.app().force_close);
}

#[test]
fn closing_unsaved_document_discard_forces_close() {
    let mut s = Sim::new();
    s.shell.app.file_hash = Some(crate::home::session::doc_hash(&s.shell.app.doc));
    s.shell.app.doc.name = "Edited".into();
    let cmds = run_close_request(&mut s);
    assert!(cmds.contains(&egui::ViewportCommand::CancelClose));
    assert!(s.app().pending_close);
    s.frame(vec![]);
    click_named(&mut s, "unsaved-discard");
    s.frame(vec![]);
    assert!(!s.app().pending_close);
    assert!(s.app().force_close);
    let cmds2 = run_close_request(&mut s);
    assert!(!cmds2.contains(&egui::ViewportCommand::CancelClose));
}

#[test]
fn closing_unsaved_document_save_with_path_saves_and_closes() {
    let mut s = Sim::new();
    let path = std::env::temp_dir().join(format!("desigma_close_test_{}.desigma", std::process::id()));
    let _ = std::fs::remove_file(&path);
    s.shell.app.file_path = Some(path.clone());
    s.shell.app.file_hash = Some(crate::home::session::doc_hash(&s.shell.app.doc));
    s.shell.app.doc.name = "Edited".into();
    let cmds = run_close_request(&mut s);
    assert!(cmds.contains(&egui::ViewportCommand::CancelClose));
    assert!(s.app().pending_close);
    s.frame(vec![]);
    click_named(&mut s, "unsaved-save");
    s.frame(vec![]);
    assert!(!s.app().pending_close);
    assert!(!s.app().edits_unsaved());
    assert!(s.app().force_close);
    assert!(path.exists());
    let _ = std::fs::remove_file(&path);
}

#[test]
fn closing_unsaved_document_save_without_path_completes_close_after_save() {
    let mut s = Sim::new();
    let path = std::env::temp_dir().join(format!("desigma_close_as_test_{}.desigma", std::process::id()));
    let _ = std::fs::remove_file(&path);
    s.shell.app.file_hash = Some(crate::home::session::doc_hash(&s.shell.app.doc));
    s.shell.app.doc.name = "Edited".into();
    let cmds = run_close_request(&mut s);
    assert!(cmds.contains(&egui::ViewportCommand::CancelClose));
    assert!(s.app().pending_close);
    let mock = s.shell.app.mock_next_file_dialog();
    s.frame(vec![]);
    click_named(&mut s, "unsaved-save");
    s.frame(vec![]);
    assert!(!s.app().pending_close);
    assert!(!s.app().force_close);
    assert!(s.app().file_dialog.is_some());
    assert_eq!(s.app().after_save, Some(crate::unsaved::AfterSave::Close));
    mock.send(Some(path.clone()));
    s.frame(vec![]);
    assert!(s.app().after_save.is_none());
    assert!(!s.app().edits_unsaved());
    assert!(s.app().force_close);
    assert!(path.exists());
    let _ = std::fs::remove_file(&path);
}

#[test]
fn closing_unsaved_document_save_without_path_cancel_keeps_open() {
    let mut s = Sim::new();
    s.shell.app.file_hash = Some(crate::home::session::doc_hash(&s.shell.app.doc));
    s.shell.app.doc.name = "Edited".into();
    run_close_request(&mut s);
    let mock = s.shell.app.mock_next_file_dialog();
    s.frame(vec![]);
    click_named(&mut s, "unsaved-save");
    s.frame(vec![]);
    assert_eq!(s.app().after_save, Some(crate::unsaved::AfterSave::Close));
    mock.send(None);
    s.frame(vec![]);
    assert!(s.app().after_save.is_none());
    assert!(s.app().edits_unsaved());
    assert!(!s.app().force_close);
}

#[test]
fn opening_over_unsaved_document_save_without_path_defers_open() {
    let mut s = Sim::new();
    let path = std::env::temp_dir().join(format!("desigma_open_as_test_{}.desigma", std::process::id()));
    let _ = std::fs::remove_file(&path);
    s.shell.app.file_hash = Some(crate::home::session::doc_hash(&s.shell.app.doc));
    s.shell.app.doc.name = "Edited".into();
    let open = Open::Link("desigma://join/abc".into());
    s.shell.app.request_open(open.clone());
    let mock = s.shell.app.mock_next_file_dialog();
    s.frame(vec![]);
    s.frame(vec![]);
    click_named(&mut s, "unsaved-save");
    s.frame(vec![]);
    assert!(s.app().pending_open.is_none());
    assert!(s.app().collab.join.is_none());
    assert_eq!(s.app().after_save, Some(crate::unsaved::AfterSave::Open(open)));
    mock.send(Some(path.clone()));
    s.frame(vec![]);
    assert!(s.app().after_save.is_none());
    assert!(!s.app().edits_unsaved());
    assert!(s.app().collab.join.is_some());
    assert!(path.exists());
    let _ = std::fs::remove_file(&path);
}

#[test]
fn restarting_over_unsaved_document_save_without_path_defers_restart() {
    let mut s = Sim::new();
    let path = std::env::temp_dir().join(format!("desigma_restart_as_test_{}.desigma", std::process::id()));
    let _ = std::fs::remove_file(&path);
    s.shell.app.file_hash = Some(crate::home::session::doc_hash(&s.shell.app.doc));
    s.shell.app.doc.name = "Edited".into();
    s.shell.app.updater.pending_restart = true;
    let mock = s.shell.app.mock_next_file_dialog();
    s.frame(vec![]);
    s.frame(vec![]);
    click_named(&mut s, "unsaved-save");
    s.frame(vec![]);
    assert!(!s.app().updater.pending_restart);
    assert!(!s.app().updater.restart_scheduled());
    assert_eq!(s.app().after_save, Some(crate::unsaved::AfterSave::Restart));
    mock.send(Some(path.clone()));
    s.frame(vec![]);
    assert!(s.app().after_save.is_none());
    assert!(!s.app().edits_unsaved());
    assert!(s.app().updater.restart_scheduled());
    assert!(path.exists());
    let _ = std::fs::remove_file(&path);
}

fn rendered_texts(s: &Sim) -> Vec<String> {
    let mut out = Vec::new();
    for cs in &s.shapes {
        if let egui::epaint::Shape::Text(t) = &cs.shape {
            out.push(t.galley.text().to_owned());
        }
    }
    out
}

fn overlay_shown(s: &Sim) -> bool {
    rendered_texts(s).iter().any(|t| t == crate::i18n::tr("Waiting for file dialog\u{2026}"))
}

#[test]
fn file_dialog_overlay_blocks_editor_canvas_and_keys() {
    let mut s = Sim::new();
    let mock = s.shell.app.mock_next_file_dialog();
    s.shell.app.open_dialog();
    s.frame(vec![]);
    s.frame(vec![]);
    assert!(s.app().file_dialog.is_some());
    assert!(overlay_shown(&s));

    // Underlying canvas clicks and keyboard shortcuts are ignored while the overlay is up.
    s.shell.app.selection.clear();
    let hero_pos = s.screen(300.0, 150.0);
    s.click(hero_pos);
    s.key(Key::R);
    assert!(s.app().selection.is_empty());
    assert_eq!(s.app().tool, Tool::Move);

    // Dismissing the native file dialog removes the overlay and restores interaction.
    mock.send(None);
    s.frame(vec![]);
    assert!(s.app().file_dialog.is_none());
    assert!(!overlay_shown(&s));

    s.click(hero_pos);
    assert!(!s.app().selection.is_empty());
    s.key(Key::R);
    assert_eq!(s.app().tool, Tool::Rectangle);
}

#[test]
fn file_dialog_overlay_blocks_present_and_home_modes() {
    // Present mode: overlay appears and Escape does not exit presentation while open.
    let mut s = Sim::new();
    s.shell.app.start_present();
    s.frame(vec![]);
    assert!(s.app().proto.present.is_some());
    let mock = s.shell.app.mock_next_file_dialog();
    s.shell.app.open_dialog();
    s.frame(vec![]);
    s.frame(vec![]);
    assert!(overlay_shown(&s));
    s.key(Key::Escape);
    assert!(s.app().proto.present.is_some());
    mock.send(None);
    s.frame(vec![]);
    assert!(!overlay_shown(&s));

    // Home mode: overlay appears and dropped files are ignored while open.
    let dir = std::env::temp_dir().join(format!("desigma_fd_home_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut hs = Sim::with(Options { home: true, library: Some(dir.clone()), ..Default::default() });
    let mock_home = hs.shell.app.mock_next_file_dialog();
    hs.shell.app.pick_file_async(|d| d.pick_file(), |_, _| {});
    hs.frame(vec![]);
    hs.frame(vec![]);
    assert!(overlay_shown(&hs));
    let drop_raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1600.0, 1088.0))),
        time: Some(hs.t + 0.05),
        dropped_files: vec![egui::DroppedFile { path: Some(std::env::temp_dir().join("nonexistent.svg")), ..Default::default() }],
        ..Default::default()
    };
    let _ = hs.ctx.run_ui(drop_raw, |ui| hs.shell.draw(ui));
    assert!(hs.app().toast.is_none());
    mock_home.send(None);
    hs.frame(vec![]);
    assert!(!overlay_shown(&hs));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn file_dialog_overlay_does_not_close_color_picker_or_palette() {
    let mut s = Sim::with(Options { select: Some("Hero".into()), ..Default::default() });
    let sw = s.rect_of("sw:false:0");
    s.click(sw.center());
    s.frame(vec![]);
    assert!(s.app().props.picker.is_some());

    let mock = s.shell.app.mock_next_file_dialog();
    s.shell.app.pick_file_async(|d| d.pick_file(), |_, _| {});
    s.frame(vec![]);
    s.frame(vec![]);
    assert!(s.app().file_dialog.is_some());
    assert!(overlay_shown(&s));

    // Clicking on the modal overlay (outside color-picker) or pressing Escape must keep the picker open.
    s.click(Pos2::new(400.0, 400.0));
    s.key(Key::Escape);
    assert!(s.app().props.picker.is_some());

    // Once the file dialog closes, clicking outside closes the picker again.
    mock.send(None);
    s.frame(vec![]);
    assert!(s.app().file_dialog.is_none());
    s.click(Pos2::new(400.0, 400.0));
    assert!(s.app().props.picker.is_none());

    // Command palette (and other popovers) also stay open while the modal overlay is active.
    s.shell.app.ui.menu = Some(crate::app::MenuKind::Palette);
    s.frame(vec![]);
    s.frame(vec![]);
    let mock2 = s.shell.app.mock_next_file_dialog();
    s.shell.app.pick_file_async(|d| d.pick_file(), |_, _| {});
    s.frame(vec![]);
    s.frame(vec![]);
    s.click(Pos2::new(100.0, 600.0));
    s.key(Key::Escape);
    assert_eq!(s.app().ui.menu, Some(crate::app::MenuKind::Palette));
    mock2.send(None);
    s.frame(vec![]);
    s.key(Key::Escape);
    assert!(s.app().ui.menu.is_none());
}

#[test]
fn file_dialog_overlay_cancels_window_close() {
    let mut s = Sim::new();
    let mock = s.shell.app.mock_next_file_dialog();
    s.shell.app.open_dialog();
    s.frame(vec![]);
    assert!(s.app().file_dialog.is_some());

    let cmds = run_close_request(&mut s);
    assert!(cmds.contains(&egui::ViewportCommand::CancelClose));
    assert!(s.app().file_dialog.is_some());
    assert!(!s.app().pending_close);
    assert!(!s.app().force_close);

    mock.send(None);
    s.frame(vec![]);
    assert!(s.app().file_dialog.is_none());
}

#[test]
fn file_dialog_overlay_cancel_button_dismisses_hung_dialog_and_allows_close() {
    let mut s = Sim::new();
    let _mock = s.shell.app.mock_next_file_dialog();
    s.shell.app.after_save = Some(crate::unsaved::AfterSave::Close);
    s.shell.app.open_dialog();
    s.frame(vec![]);
    assert!(s.app().file_dialog.is_some());
    assert!(crate::widgets::modal_active(&s.ctx));

    // Clicking the Cancel button on the overlay dismisses the hung dialog and clears modal state.
    let cancel_pos = s.rect_of("file-dialog-cancel").center();
    s.click(cancel_pos);
    assert!(s.app().file_dialog.is_none());
    assert!(s.app().after_save.is_none());
    assert!(!crate::widgets::modal_active(&s.ctx));

    // Normal closing works afterward.
    let cmds = run_close_request(&mut s);
    assert!(!cmds.contains(&egui::ViewportCommand::CancelClose));
}

#[test]
fn file_dialog_overlay_blocks_shortcuts_and_text_input() {
    use eframe::App;
    let mut s = Sim::with(Options { select: Some("Hero".into()), ..Default::default() });
    let count_before = s.app().doc.nodes.len();
    let mock = s.shell.app.mock_next_file_dialog();
    s.shell.app.pick_file_async(|d| d.pick_file(), |_, _| {});
    s.frame(vec![]);
    assert!(s.app().file_dialog.is_some());

    // Shortcuts (Cmd+O, Cmd+S, Cmd+Z, Delete) and raw text/key events are blocked.
    s.cmd_key(Key::O);
    s.cmd_key(Key::S);
    s.cmd_key(Key::Z);
    s.key(Key::Delete);
    assert_eq!(s.app().doc.nodes.len(), count_before);

    let mut raw = egui::RawInput {
        events: vec![
            egui::Event::Key { key: Key::R, physical_key: Some(Key::R), pressed: true, repeat: false, modifiers: Modifiers::NONE },
            egui::Event::Key { key: Key::R, physical_key: Some(Key::R), pressed: false, repeat: false, modifiers: Modifiers::NONE },
            egui::Event::Text("abc".into()),
        ],
        ..Default::default()
    };
    s.shell.raw_input_hook(&s.ctx.clone(), &mut raw);
    assert_eq!(raw.events.len(), 1, "only key release events should remain while file_dialog is open");
    assert!(matches!(raw.events[0], egui::Event::Key { pressed: false, .. }));

    mock.send(None);
    s.frame(vec![]);
    assert!(s.app().file_dialog.is_none());
}

#[test]
fn file_dialog_drops_stale_result_after_document_switch() {
    let mut s = Sim::new();
    let mock = s.shell.app.mock_next_file_dialog();
    let ran = std::rc::Rc::new(std::cell::Cell::new(false));
    let ran_cb = ran.clone();
    s.shell.app.after_save = Some(crate::unsaved::AfterSave::Close);
    s.shell.app.pick_file_async(|d| d.pick_file(), move |_, _| ran_cb.set(true));
    assert!(s.app().file_dialog.is_some());

    // An external document switch bumps doc_generation and clears after_save.
    s.shell.app.replace_document(desigma_doc::Document::new("Switched"), None);
    assert!(s.app().after_save.is_none());

    // Even if the old dialog completes with a path, the stale callback is dropped.
    mock.send(Some(PathBuf::from("/tmp/stale.fig")));
    s.frame(vec![]);
    assert!(!ran.get(), "stale file dialog callback must not run after document switch");
    assert!(s.app().file_dialog.is_none());
    assert!(s.app().after_save.is_none());
}

#[test]
fn file_dialog_blocks_canvas_right_click_context_menu() {
    let mut s = Sim::with(Options { select: None, ..Default::default() });
    let at = s.app().canvas_rect.center();
    let mock = s.shell.app.mock_next_file_dialog();
    s.shell.app.pick_file_async(|d| d.pick_file(), |_, _| {});
    s.frame(vec![]);
    assert!(s.app().file_dialog.is_some());

    s.right_click(at);
    assert!(s.app().ui.ctx_menu.is_none(), "canvas right-click must not open context menu while file_dialog is open");
    assert!(s.app().selection.is_empty(), "canvas right-click must not select layer while file_dialog is open");

    mock.send(None);
    s.frame(vec![]);
    assert!(s.app().file_dialog.is_none());
}
