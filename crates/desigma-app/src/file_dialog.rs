//! Non-blocking native file dialogs so Wayland/winit event pumping continues
//! while `xdg-desktop-portal` or OS file pickers are open.

use std::future::Future;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use raw_window_handle::{DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle, WindowHandle};

use crate::app::App;

/// Window and display handles captured from `eframe` on the UI thread so native
/// file dialogs can attach to the editor window via `rfd::AsyncFileDialog::set_parent`.
#[derive(Clone, Copy)]
pub struct WindowParent {
    window: RawWindowHandle,
    display: RawDisplayHandle,
}

// SAFETY: `RawWindowHandle` and `RawDisplayHandle` are opaque OS identifiers owned
// by the live `eframe` window; `WindowParent` is only read on the UI thread when
// constructing `rfd::AsyncFileDialog` and never outlives the event loop.
unsafe impl Send for WindowParent {}
unsafe impl Sync for WindowParent {}

impl WindowParent {
    /// Captures window and display handles from `eframe::Frame` or `eframe::CreationContext`.
    pub fn from_handles<W: HasWindowHandle + HasDisplayHandle + ?Sized>(source: &W) -> Option<Self> {
        let window = source.window_handle().ok()?.as_raw();
        let display = source.display_handle().ok()?.as_raw();
        Some(Self { window, display })
    }
}

impl HasWindowHandle for WindowParent {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // SAFETY: `self.window` is refreshed from the live `eframe` window on the UI thread.
        Ok(unsafe { WindowHandle::borrow_raw(self.window) })
    }
}

impl HasDisplayHandle for WindowParent {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        // SAFETY: `self.display` is refreshed from the live `eframe` display on the UI thread.
        Ok(unsafe { DisplayHandle::borrow_raw(self.display) })
    }
}

enum DialogResult {
    Single(Option<PathBuf>),
    Multi(Vec<PathBuf>),
}

type DialogCallback = Box<dyn FnOnce(&mut App, DialogResult)>;

/// Active background file dialog awaiting a user choice.
pub struct PendingFileDialog {
    rx: Receiver<DialogResult>,
    on_done: DialogCallback,
    doc_generation: u64,
    pub(crate) close_requested: bool,
}

#[cfg(test)]
std::thread_local! {
    static MOCK_DIALOG: std::cell::RefCell<Option<Receiver<DialogResult>>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub struct MockFileDialog(mpsc::Sender<DialogResult>);

#[cfg(test)]
impl MockFileDialog {
    pub fn send(self, path: Option<PathBuf>) {
        let _ = self.0.send(DialogResult::Single(path));
    }
}

impl App {
    #[cfg(test)]
    pub fn mock_next_file_dialog(&self) -> MockFileDialog {
        let (tx, rx) = mpsc::channel();
        MOCK_DIALOG.with(|m| {
            *m.borrow_mut() = Some(rx);
        });
        MockFileDialog(tx)
    }

    fn new_file_dialog(&self) -> rfd::AsyncFileDialog {
        let d = rfd::AsyncFileDialog::new();
        match self.window_parent.as_ref() {
            Some(parent) => d.set_parent(parent),
            None => d,
        }
    }

    /// Opens a single-file or folder picker parented to the editor window and invokes
    /// `on_done` on the UI thread when the user confirms a path.
    pub fn pick_file_async<F, Fut, C>(&mut self, build: F, on_done: C)
    where
        F: FnOnce(rfd::AsyncFileDialog) -> Fut,
        Fut: Future<Output = Option<rfd::FileHandle>> + Send + 'static,
        C: FnOnce(&mut App, PathBuf) + 'static,
    {
        if self.file_dialog.is_some() {
            return;
        }
        #[cfg(test)]
        if let Some(rx) = MOCK_DIALOG.with(|m| m.borrow_mut().take()) {
            self.file_dialog = Some(PendingFileDialog {
                rx,
                on_done: Box::new(move |app, res| {
                    if let DialogResult::Single(Some(path)) = res {
                        on_done(app, path);
                    }
                }),
                doc_generation: self.doc_generation,
                close_requested: false,
            });
            return;
        }
        let fut = build(self.new_file_dialog());
        self.spawn_file_dialog(
            move || DialogResult::Single(pollster::block_on(fut).map(|h| h.path().to_path_buf())),
            move |app, res| {
                if let DialogResult::Single(Some(path)) = res {
                    on_done(app, path);
                }
            },
        );
    }

    /// Opens a multi-file picker parented to the editor window and invokes `on_done`
    /// on the UI thread when at least one path is selected.
    pub fn pick_files_async<F, Fut, C>(&mut self, build: F, on_done: C)
    where
        F: FnOnce(rfd::AsyncFileDialog) -> Fut,
        Fut: Future<Output = Option<Vec<rfd::FileHandle>>> + Send + 'static,
        C: FnOnce(&mut App, Vec<PathBuf>) + 'static,
    {
        if self.file_dialog.is_some() {
            return;
        }
        let fut = build(self.new_file_dialog());
        self.spawn_file_dialog(
            move || DialogResult::Multi(pollster::block_on(fut).unwrap_or_default().into_iter().map(|h| h.path().to_path_buf()).collect()),
            move |app, res| {
                if let DialogResult::Multi(paths) = res {
                    if !paths.is_empty() {
                        on_done(app, paths);
                    }
                }
            },
        );
    }

    fn spawn_file_dialog<F, C>(&mut self, dialog: F, on_done: C)
    where
        F: FnOnce() -> DialogResult + Send + 'static,
        C: FnOnce(&mut App, DialogResult) + 'static,
    {
        if self.file_dialog.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(dialog());
        });
        self.file_dialog = Some(PendingFileDialog { rx, on_done: Box::new(on_done), doc_generation: self.doc_generation, close_requested: false });
    }

    /// Polls any active background file dialog and dispatches its callback.
    pub fn poll_file_dialog(&mut self, ctx: &egui::Context) {
        crate::widgets::set_modal_active(ctx, self.file_dialog.is_some());
        let Some(pending) = self.file_dialog.as_ref() else { return };
        match pending.rx.try_recv() {
            Ok(result) => {
                let Some(pending) = self.file_dialog.take() else { return };
                if self.doc_generation == pending.doc_generation {
                    (pending.on_done)(self, result);
                    if let Some(after) = self.after_save.take() {
                        if !self.edits_unsaved() {
                            self.perform_after_save(after, ctx);
                        }
                    }
                } else {
                    self.after_save = None;
                }
                crate::widgets::set_modal_active(ctx, self.file_dialog.is_some());
                ctx.request_repaint();
            }
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
            }
            Err(TryRecvError::Disconnected) => {
                self.file_dialog = None;
                self.after_save = None;
                crate::widgets::set_modal_active(ctx, false);
            }
        }
    }

    /// Renders a full-window modal overlay above popups while a native file picker is open.
    pub fn file_dialog_overlay(&self, ctx: &egui::Context) {
        let Some(pending) = self.file_dialog.as_ref() else {
            return;
        };
        let close_requested = pending.close_requested;
        let screen = ctx.content_rect();
        let area = egui::Area::new(egui::Id::new("file-dialog-overlay"))
            .order(egui::Order::Tooltip)
            .fixed_pos(screen.min)
            .default_size(screen.size())
            .constrain(false)
            .fade_in(false)
            .interactable(true)
            .show(ctx, |ui| {
                ui.allocate_rect(screen, egui::Sense::click_and_drag());
                let p = ui.painter().clone();
                p.rect_filled(screen, 0.0, egui::Color32::from_black_alpha(110));
                let msg = crate::i18n::tr("Waiting for file dialog\u{2026}");
                let hint = close_requested.then(|| crate::i18n::tr("Close window again to force close"));
                let font = crate::theme::font_body_strong();
                let hint_font = crate::theme::font_small();
                let mut w = crate::widgets::text_width(&p, msg, &font) + 40.0;
                if let Some(h) = hint {
                    w = w.max(crate::widgets::text_width(&p, h, &hint_font) + 40.0);
                }
                w = w.max(220.0);
                let h = if hint.is_some() { 64.0 } else { 48.0 };
                let rect = egui::Rect::from_center_size(screen.center() - egui::vec2(0.0, 24.0), egui::vec2(w, h));
                crate::widgets::elevation_shadow(&p, rect, crate::theme::MENU_RADIUS);
                crate::widgets::menu_panel(&p, rect, crate::theme::MENU_RADIUS);
                if let Some(h_text) = hint {
                    p.text(rect.center() - egui::vec2(0.0, 9.0), egui::Align2::CENTER_CENTER, msg, font, crate::theme::TEXT);
                    p.text(rect.center() + egui::vec2(0.0, 10.0), egui::Align2::CENTER_CENTER, h_text, hint_font, crate::theme::TEXT_SECONDARY);
                } else {
                    p.text(rect.center(), egui::Align2::CENTER_CENTER, msg, font, crate::theme::TEXT);
                }
                crate::widgets::record(ui, "file-dialog-overlay", rect);
            });
        ctx.move_to_top(area.response.layer_id);
    }
}
