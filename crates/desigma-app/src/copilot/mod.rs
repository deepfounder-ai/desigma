//! Local design copilot. A model served by Ollama on this computer reads the open page
//! and applies changes through the same undoable tools as the agent bridge.

mod ollama;
mod scene;
pub mod ui;

use crate::app::App;
use crate::i18n;
use desigma_doc::NodeId;
use serde_json::Value;
use std::sync::mpsc::{self, Receiver, TryRecvError};

const HOST_KEY: &str = "copilot_host";
const MODEL_KEY: &str = "copilot_model";
pub const DEFAULT_HOST: &str = "http://127.0.0.1:11434";
/// Rows an applied-change card lists before it says how many more there are.
const CARD_ROWS: usize = 5;

/// Tools the model may put in one batch. Each one is in the engine's batchable set.
const TOOLS: &[&str] = &[
    "desigma_create_node",
    "desigma_update_node",
    "desigma_delete_node",
    "desigma_move_node",
    "desigma_set_appearance",
    "desigma_set_text_style",
    "desigma_set_auto_layout",
    "desigma_set_layout_child",
    "desigma_duplicate_node",
];

#[derive(Clone, Copy, PartialEq)]
enum Speaker {
    User,
    Copilot,
    /// A status line (not sent back to the model).
    Note,
    /// Something went wrong (not sent back to the model).
    Error,
    /// A card listing what an answer changed, with an Undo button.
    Applied,
}

struct Line {
    speaker: Speaker,
    text: String,
    /// What an applied change did, one row each.
    changes: Vec<String>,
    /// The design revision right after the change, so Undo shows only while it is still the latest.
    rev: u64,
    undone: bool,
}

enum Job {
    Chat {
        rx: Receiver<Result<String, String>>,
        rev: u64,
        epoch: u64,
    },
    /// `quiet`: a check made on its own, which says nothing when it succeeds.
    Models {
        rx: Receiver<Result<Vec<String>, String>>,
        quiet: bool,
    },
}

pub struct CopilotState {
    pub open: bool,
    pub host: String,
    pub model: String,
    pub draft: String,
    /// Models Ollama listed on the last check.
    pub models: Vec<String>,
    /// The host field is showing.
    pub settings: bool,
    /// The message box takes the keyboard on the next frame.
    pub focus: bool,
    /// Ollama has been asked for its models since the panel was first shown.
    probed: bool,
    lines: Vec<Line>,
    job: Option<Job>,
    /// Bumped when the open document is replaced or the chat is cleared, so a late answer is dropped.
    epoch: u64,
}

impl Default for CopilotState {
    fn default() -> Self {
        Self {
            open: false,
            host: DEFAULT_HOST.into(),
            model: String::new(),
            draft: String::new(),
            models: Vec::new(),
            settings: false,
            focus: false,
            probed: false,
            lines: Vec::new(),
            job: None,
            epoch: 0,
        }
    }
}

impl CopilotState {
    pub fn note_replaced(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    fn push(&mut self, speaker: Speaker, text: impl Into<String>) {
        let text = text.into();
        if text.is_empty() {
            return;
        }
        self.add(Line { speaker, text, changes: Vec::new(), rev: 0, undone: false });
    }

    fn add(&mut self, line: Line) {
        self.lines.push(line);
        if self.lines.len() > 80 {
            let drop_n = self.lines.len() - 80;
            self.lines.drain(0..drop_n);
        }
    }

    /// Recent user and copilot turns, without status lines, for the next request.
    fn history(&self) -> Vec<(String, String)> {
        let mut turns = Vec::new();
        for line in &self.lines {
            let role = match line.speaker {
                Speaker::User => "user",
                Speaker::Copilot => "assistant",
                _ => continue,
            };
            let text: String = line.text.chars().take(500).collect();
            turns.push((role.to_string(), text));
        }
        if turns.len() > 8 {
            turns.drain(0..turns.len() - 8);
        }
        turns
    }

    /// Starts a fresh conversation. An answer still on its way is dropped.
    pub fn new_chat(&mut self) {
        self.lines.clear();
        self.job = None;
        self.draft.clear();
        self.focus = true;
        self.note_replaced();
    }

    /// Gives up on the request in flight; its answer is ignored.
    pub fn stop(&mut self) {
        if self.job.take().is_some() {
            self.push(Speaker::Note, i18n::tr("Stopped"));
        }
    }

    /// Picks one of the listed models.
    pub fn choose(&mut self, name: &str) {
        self.model = name.to_string();
    }
}

impl App {
    /// Saved host and model, once the library folder is known.
    pub fn load_copilot_settings(&mut self) {
        let Some(root) = self.lib.as_ref().map(|l| l.root().to_path_buf()) else { return };
        if let Some(host) = crate::comments::settings::load_string(&root, HOST_KEY) {
            if ollama::normalize_host(&host).is_ok() {
                self.copilot.host = host;
            }
        }
        if let Some(model) = crate::comments::settings::load_string(&root, MODEL_KEY) {
            self.copilot.model = model;
        }
    }
}

fn persist(app: &App) {
    let Some(root) = app.lib.as_ref().map(|l| l.root().to_path_buf()) else { return };
    let _ = crate::comments::settings::save_string(&root, HOST_KEY, &app.copilot.host);
    let _ = crate::comments::settings::save_string(&root, MODEL_KEY, &app.copilot.model);
}

fn design_rev(app: &App) -> u64 {
    app.canvas.tiles.rev() + u64::from(app.canvas.dirty)
}

fn spawn<T: Send + 'static>(ctx: &egui::Context, work: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (tx, rx) = mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(work());
        ctx.request_repaint();
    });
    rx
}

/// Applies a parsed answer. `Ok(true)` when the document changed.
pub(crate) fn apply_reply(app: &mut App, parsed: &scene::Parsed) -> Result<bool, String> {
    if parsed.operations.is_empty() {
        return Ok(false);
    }
    let value = app.bridge_call("desigma_batch", serde_json::json!({"operations": parsed.operations}))?;
    let changed = value.get("changed").and_then(Value::as_bool).unwrap_or(false);
    if changed {
        let mut ids = Vec::new();
        if let Some(rows) = value.get("results").and_then(Value::as_array) {
            for row in rows {
                if let Some(id) = row.get("node_id").and_then(Value::as_u64) {
                    let id = NodeId(id);
                    if app.doc.get(id).is_some() && !ids.contains(&id) {
                        ids.push(id);
                    }
                }
            }
        }
        if !ids.is_empty() {
            app.selection = ids;
        }
        app.sanitize();
    }
    Ok(changed)
}

/// One row per operation, in the user's words, read before the change so deleted layers still have names.
fn describe(app: &App, operations: &[Value]) -> Vec<String> {
    operations
        .iter()
        .filter_map(|op| {
            let template = match op["tool"].as_str()? {
                "desigma_create_node" => "Created {}",
                "desigma_update_node" => "Updated {}",
                "desigma_delete_node" => "Deleted {}",
                "desigma_move_node" => "Moved {}",
                "desigma_set_appearance" => "Styled {}",
                "desigma_set_text_style" => "Text style of {}",
                "desigma_set_auto_layout" => "Auto layout of {}",
                "desigma_set_layout_child" => "Layout of {}",
                "desigma_duplicate_node" => "Duplicated {}",
                _ => return None,
            };
            let args = &op["arguments"];
            let name = match args["node_id"].as_u64() {
                Some(id) => app.doc.get(NodeId(id)).map(|n| n.name.clone()),
                None => args["name"].as_str().or_else(|| args["kind"].as_str()).map(str::to_string),
            };
            Some(i18n::trf(template, &[name.as_deref().unwrap_or(i18n::tr("layer"))]))
        })
        .collect()
}

/// Asks Ollama to run `request` against the current page.
pub fn send(app: &mut App, ctx: &egui::Context) {
    if app.copilot.busy() {
        return;
    }
    let request = app.copilot.draft.trim().to_string();
    if request.is_empty() {
        return;
    }
    let model = app.copilot.model.trim().to_string();
    if model.is_empty() {
        app.copilot.settings = true;
        app.copilot.push(Speaker::Error, i18n::tr("Choose an Ollama model first."));
        return;
    }
    let host = match ollama::normalize_host(&app.copilot.host) {
        Ok(host) => host,
        Err(err) => {
            app.copilot.push(Speaker::Error, i18n::tr_text(&err));
            return;
        }
    };
    app.copilot.host = host.clone();
    persist(app);
    let history = app.copilot.history();
    let design = scene::snapshot(app).to_string();
    let system = scene::system_prompt().to_string();
    let user = format!("design:\n{design}\n\nrequest:\n{request}");
    let rev = design_rev(app);
    let epoch = app.copilot.epoch;
    app.copilot.draft.clear();
    app.copilot.push(Speaker::User, request);
    let rx = spawn(ctx, move || ollama::chat(&host, &model, &system, &history, &user));
    app.copilot.job = Some(Job::Chat { rx, rev, epoch });
}

/// Lists the local models and, when none is chosen, selects the first.
pub fn check_connection(app: &mut App, ctx: &egui::Context, quiet: bool) {
    if app.copilot.busy() {
        return;
    }
    let host = match ollama::normalize_host(&app.copilot.host) {
        Ok(host) => host,
        Err(err) => {
            app.copilot.push(Speaker::Error, i18n::tr_text(&err));
            return;
        }
    };
    app.copilot.host = host.clone();
    persist(app);
    let rx = spawn(ctx, move || ollama::models(&host));
    app.copilot.job = Some(Job::Models { rx, quiet });
}

/// Finishes a background request on the UI thread.
pub fn pump(app: &mut App) {
    let job = app.copilot.job.take();
    let Some(job) = job else { return };
    match job {
        Job::Chat { rx, rev, epoch } => match rx.try_recv() {
            Err(TryRecvError::Empty) => app.copilot.job = Some(Job::Chat { rx, rev, epoch }),
            Err(TryRecvError::Disconnected) => app.copilot.push(Speaker::Error, i18n::tr("Ollama returned an empty answer.")),
            Ok(Err(err)) => app.copilot.push(Speaker::Error, i18n::tr_text(&err)),
            Ok(Ok(text)) => finish_chat(app, text, rev, epoch),
        },
        Job::Models { rx, quiet } => match rx.try_recv() {
            Err(TryRecvError::Empty) => app.copilot.job = Some(Job::Models { rx, quiet }),
            Err(TryRecvError::Disconnected) => app.copilot.push(Speaker::Error, i18n::tr("Ollama returned an empty answer.")),
            Ok(Err(err)) => {
                // the host field is the way to fix it
                app.copilot.settings = true;
                app.copilot.push(Speaker::Error, i18n::tr_text(&err));
            }
            Ok(Ok(names)) => finish_models(app, names, quiet),
        },
    }
}

fn finish_models(app: &mut App, names: Vec<String>, quiet: bool) {
    if names.is_empty() {
        app.copilot.models.clear();
        app.copilot.push(Speaker::Error, i18n::tr("No Ollama models yet. Run ollama pull llama3.2"));
        return;
    }
    if app.copilot.model.trim().is_empty() || !names.iter().any(|n| n == &app.copilot.model) {
        app.copilot.model = names[0].clone();
        persist(app);
    }
    if !quiet {
        app.copilot.settings = false;
        let listed = names.iter().take(8).cloned().collect::<Vec<_>>().join(", ");
        app.copilot.push(Speaker::Note, i18n::trf("Connected. Models: {}", &[&listed]));
    }
    app.copilot.models = names;
}

fn finish_chat(app: &mut App, text: String, rev: u64, epoch: u64) {
    let parsed = match scene::parse_reply(&text) {
        Ok(parsed) => parsed,
        Err(err) => {
            app.copilot.push(Speaker::Error, i18n::tr_text(&err));
            return;
        }
    };
    if epoch != app.copilot.epoch {
        return;
    }
    if !parsed.operations.is_empty() && rev != design_rev(app) {
        app.copilot.push(Speaker::Copilot, parsed.message);
        app.copilot.push(Speaker::Error, i18n::tr("The design changed while Copilot was working, so no edits were applied."));
        return;
    }
    let changes = describe(app, &parsed.operations);
    let said = !parsed.message.is_empty();
    match apply_reply(app, &parsed) {
        Ok(changed) => {
            app.copilot.push(Speaker::Copilot, parsed.message);
            if changed {
                let rev = design_rev(app);
                app.copilot.add(Line { speaker: Speaker::Applied, text: String::new(), changes, rev, undone: false });
            } else if !said {
                app.copilot.push(Speaker::Note, i18n::tr("Copilot did not say what to do."));
            }
        }
        Err(err) => {
            app.copilot.push(Speaker::Copilot, parsed.message);
            app.copilot.push(Speaker::Error, i18n::trf("That change was not applied: {}", &[&err]));
        }
    }
}

/// Undoes the change a card describes, while it is still the latest edit.
pub fn undo_applied(app: &mut App, index: usize) {
    let current = design_rev(app);
    let Some(line) = app.copilot.lines.get(index) else { return };
    if line.speaker != Speaker::Applied || line.undone || line.rev != current {
        return;
    }
    if app.undo() {
        if let Some(line) = app.copilot.lines.get_mut(index) {
            line.undone = true;
        }
    }
}

/// Width of the docked panel, or 0 when it is closed or the window is too narrow.
pub fn dock_width(open: bool, space: f32) -> f32 {
    if !open {
        return 0.0;
    }
    let w = ui::WIDTH.min(space);
    if w < 200.0 {
        0.0
    } else {
        w
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use desigma_doc::{Document, Node, Rect};

    fn app_with_box() -> (App, NodeId) {
        let mut doc = Document::new("t");
        let page = doc.add_page("Page 1");
        let id = doc.alloc_id();
        let mut node = Node::rectangle(id, Rect::new(0.0, 0.0, 40.0, 40.0));
        node.name = "Box".into();
        doc.insert(page, node).unwrap();
        (App::new(doc), id)
    }

    fn widen(id: NodeId) -> scene::Parsed {
        scene::parse_reply(&format!(
            "{{\"message\":\"Wider.\",\"operations\":[{{\"tool\":\"desigma_update_node\",\"arguments\":{{\"node_id\":{},\"width\":120}}}}]}}",
            id.0
        ))
        .unwrap()
    }

    #[test]
    fn a_reply_resizes_a_layer_in_one_undo_step() {
        let (mut app, id) = app_with_box();
        let parsed = widen(id);
        assert!(apply_reply(&mut app, &parsed).unwrap());
        assert_eq!(app.doc.get(id).unwrap().size.x, 120.0);
        assert_eq!(app.selection, vec![id]);
        assert!(app.undo());
        assert_eq!(app.doc.get(id).unwrap().size.x, 40.0);
    }

    #[test]
    fn an_applied_card_names_the_layers_and_undoes_the_change() {
        let (mut app, id) = app_with_box();
        let parsed = widen(id);
        assert_eq!(describe(&app, &parsed.operations), vec!["Updated Box".to_string()]);
        let rev = design_rev(&app);
        let reply =
            format!("{{\"message\":\"Wider.\",\"operations\":[{{\"tool\":\"desigma_update_node\",\"arguments\":{{\"node_id\":{},\"width\":120}}}}]}}", id.0);
        finish_chat(&mut app, reply, rev, 0);
        let card = app.copilot.lines.iter().position(|l| l.speaker == Speaker::Applied).expect("a card");
        assert_eq!(app.copilot.lines[card].changes, vec!["Updated Box".to_string()]);
        assert_eq!(app.doc.get(id).unwrap().size.x, 120.0);
        undo_applied(&mut app, card);
        assert_eq!(app.doc.get(id).unwrap().size.x, 40.0);
        assert!(app.copilot.lines[card].undone);
    }

    #[test]
    fn an_answer_for_a_cleared_chat_is_dropped() {
        let (mut app, id) = app_with_box();
        let rev = design_rev(&app);
        let epoch = app.copilot.epoch;
        app.copilot.new_chat();
        finish_chat(
            &mut app,
            format!("{{\"message\":\"x\",\"operations\":[{{\"tool\":\"desigma_update_node\",\"arguments\":{{\"node_id\":{},\"width\":120}}}}]}}", id.0),
            rev,
            epoch,
        );
        assert_eq!(app.doc.get(id).unwrap().size.x, 40.0);
        assert!(app.copilot.lines.is_empty());
    }
}
