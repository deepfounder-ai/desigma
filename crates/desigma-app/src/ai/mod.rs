//! AI panel: a prompt box in the left sidebar that asks a coding agent to build a design.
//!
//! The agent (Claude Code, Codex or Gemini CLI) runs headless with desigma's MCP server
//! (`desigma-mcp` beside this executable) and edits the open document through the agent bridge,
//! so every change lands on the canvas and in Undo as it is made. Nothing runs until the user
//! presses Design; the agent is found on `PATH`; its tools are limited to desigma's own plus file
//! reading; and nothing is installed or registered: each run passes its own MCP configuration.

pub mod history;
pub mod panel;

use crate::app::{App, RailItem};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Backend {
    #[default]
    Claude,
    Codex,
    Gemini,
}

impl Backend {
    pub const ALL: [Backend; 3] = [Backend::Claude, Backend::Codex, Backend::Gemini];
    pub fn label(self) -> &'static str {
        match self {
            Backend::Claude => "Claude Code",
            Backend::Codex => "Codex",
            Backend::Gemini => "Gemini CLI",
        }
    }
    pub fn index(self) -> usize {
        match self {
            Backend::Claude => 0,
            Backend::Codex => 1,
            Backend::Gemini => 2,
        }
    }
    /// How to install the agent and sign in, shown when it is missing.
    pub fn install_hint(self) -> &'static str {
        match self {
            Backend::Claude => "Install it with npm i -g @anthropic-ai/claude-code and run claude once in a terminal to sign in.",
            Backend::Codex => "Install it with npm i -g @openai/codex and run codex login once in a terminal.",
            Backend::Gemini => "Install it with npm i -g @google/gemini-cli and run gemini once in a terminal to sign in.",
        }
    }
    /// Whether the agent's program is installed (checked once per session).
    pub fn installed(self) -> bool {
        static FOUND: std::sync::OnceLock<[bool; 3]> = std::sync::OnceLock::new();
        FOUND.get_or_init(|| [find_claude().is_some(), find_codex().is_some(), find_gemini().is_some()])[self.index()]
    }
}

/// Claude models the panel offers: label and the id passed to `claude --model` (empty = the CLI's
/// own default). Aliases always point at the newest of a family; exact ids pin one release.
const CLAUDE_MODELS: [(&str, &str); 9] = [
    ("Default", ""),
    ("Opus 5 (best)", "claude-opus-5"),
    ("Sonnet 5 (balanced)", "claude-sonnet-5"),
    ("Fable 5", "claude-fable-5"),
    ("Haiku 4.5 (fast)", "claude-haiku-4-5"),
    ("Opus 4.8", "claude-opus-4-8"),
    ("Opus 4.6", "claude-opus-4-6"),
    ("Sonnet 4.6", "claude-sonnet-4-6"),
    ("Sonnet 4.5", "claude-sonnet-4-5"),
];

/// Gemini models the panel offers (`gemini --model`).
const GEMINI_MODELS: [(&str, &str); 4] = [
    ("Default", ""),
    ("Gemini 2.5 Pro (best)", "gemini-2.5-pro"),
    ("Gemini 2.5 Flash (fast)", "gemini-2.5-flash"),
    ("Gemini 2.5 Flash-Lite", "gemini-2.5-flash-lite"),
];

/// Designer instructions given to the agent with every brief (`{{PREVIEWS}}` = where it renders
/// previews of its own work to check them).
const GUIDE: &str = include_str!("guide.md");

/// Format menu: label, and the line added to the brief.
pub const FORMATS: [(&str, &str); 11] = [
    ("Auto", ""),
    ("Mobile screen", "Mobile app screen, 390×844 frame"),
    ("Tablet", "Tablet screen, 834×1194 frame"),
    ("Web page", "Desktop web page, 1440 wide, height to fit"),
    ("Dashboard", "Desktop dashboard, 1440×1024 frame"),
    ("Social post", "Social media post, 1080×1080 frame"),
    ("Story", "Vertical story, 1080×1920 frame"),
    ("Slide", "Presentation slide, 1920×1080 frame"),
    ("Email", "Marketing email, 600 wide"),
    ("Components", "Component sheet showing every variant and state, sized to content"),
    ("Wireframe", "Low-fidelity grayscale wireframe"),
];

pub const STYLES: [&str; 10] = [
    "Auto",
    "Clean and minimal",
    "Bold and colourful",
    "Dark mode",
    "Playful and friendly",
    "Editorial",
    "Corporate",
    "Glassmorphism",
    "Neo-brutalist",
    "Retro 70s",
];

/// Quick actions: the label in the menu and the brief it fills in, to edit and then send.
pub const ACTIONS: [(&str, &str); 11] = [
    ("Rename layers", "Selection: rename every layer with clear, semantic names."),
    ("Rewrite text", "Selection: rewrite the text to be clearer and more persuasive, keeping the length."),
    ("Shorten text", "Selection: shorten the text by about half, keeping the meaning."),
    ("Translate", "Selection: translate all text into <language>."),
    ("Make variations", "Selection: make 3 variations of the selected frame beside it, each a different direction."),
    ("Suggest prototype links", "Selection: list which buttons and navigation items should link to which frames, so I can wire them in the Prototype tab."),
    ("Build design system", "Create a design system for this file: colour, type, spacing and radius tokens with Light and Dark modes, bind the existing layers to them, and a components frame with buttons, inputs, cards, navigation, modals and a type specimen as components."),
    ("Make responsive versions", "Selection: create tablet (834) and mobile (390) versions of the selected desktop frame beside it, re-composed for each screen, not shrunk."),
    ("Dark mode version", "Selection: make a dark-mode version of the selected frame beside it (switch the token mode if the file has Light/Dark tokens)."),
    ("Wireframe first", "Make a greyscale wireframe of: <describe the page or app screen>. Real labels, boxes for images, no colour; layout and hierarchy only."),
    ("Accessibility check", "Selection: check text contrast, text sizes and touch-target sizes; fix anything below WCAG AA and list what you changed."),
];

/// Starting points on the empty panel: tag, brief, format index.
pub const EXAMPLES: [(&str, &str, usize); 4] = [
    ("Mobile", "Onboarding for a plant-care app: welcome, pick your plants, watering reminders", 1),
    ("Web", "Pricing page for a team notes app called Ledgerly: 3 tiers, FAQ and footer", 3),
    ("Dashboard", "Operations dashboard for a 12-store coffee chain: sales today, busiest hours, low stock", 4),
    ("Components", "Buttons: primary, secondary, ghost and destructive in 3 sizes with hover and disabled states", 9),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Menu {
    Chats,
    ChatActions,
    Action,
    Format,
    Style,
    Backend,
    Model,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Step {
    pub id: String,
    pub verb: String,
    pub detail: String,
    pub ok: Option<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Status {
    Running,
    Done,
    Failed,
    Stopped,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Reply {
    /// Shown under the header, e.g. a fast model picked for a big brief.
    #[serde(default)]
    pub note: Option<String>,
    /// The model the agent reported for this run.
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub steps: Vec<Step>,
    #[serde(default)]
    pub text: String,
    pub status: Status,
    #[serde(default)]
    pub error: Option<String>,
    /// App clock when the run began (meaningless after a restart; `seconds` is kept instead).
    #[serde(default, skip_serializing)]
    pub started: f64,
    #[serde(default)]
    pub seconds: Option<f64>,
}

#[derive(Clone, Serialize, Deserialize)]
pub enum Entry {
    /// A brief, and the options it was sent with (shown under it).
    Brief {
        text: String,
        opts: String,
    },
    Reply(Reply),
}

#[derive(Default)]
pub struct AiState {
    pub prompt: String,
    pub format: usize,
    pub style: usize,
    /// Extra variations beyond the first (0 = one design).
    pub more: u8,
    pub backend: Backend,
    /// Selected model per backend.
    pub model: [usize; 3],
    pub entries: Vec<Entry>,
    /// Conversation to resume per backend, so follow-ups edit the same design.
    pub sessions: [Option<String>; 3],
    pub scroll: f32,
    pub stick_bottom: bool,
    pub focus_prompt: bool,
    pub menu: Option<(Menu, egui::Rect)>,
    /// All chats of the open design file (see `history`); the open one is `chat_id`.
    pub chats: Vec<history::Chat>,
    pub chat_id: String,
    pub loaded: Option<history::FileKey>,
    /// Identity of the file whose chats are loaded (library file id or path).
    loaded_ident: Option<String>,
    history_ready: bool,
    dirty: bool,
    last_save: f64,
    pub renaming: bool,
    pub rename_text: String,
    pub confirm_delete: bool,
    /// Height of the log content last frame (for scrolling).
    pub log_h: f32,
    run: Option<Run>,
    codex_models: Option<Vec<(String, String)>>,
    /// Tests: run this program instead of the agent's CLI, with the same arguments.
    #[cfg(test)]
    pub fake_agent: Option<PathBuf>,
}

enum Event {
    Session(String),
    Model(String),
    Text(String),
    Tool { id: String, name: String, input: Value },
    ToolResult { id: String, ok: bool },
    Done { ok: bool, text: String },
    Failed(String),
    Eof,
}

struct Run {
    child: Child,
    rx: Receiver<Event>,
    reply: usize,
    backend: Backend,
    stderr: Arc<Mutex<String>>,
    eof: bool,
}

impl Drop for Run {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            kill_tree(&mut self.child);
        }
    }
}

impl AiState {
    pub fn running(&self) -> bool {
        self.run.is_some()
    }

    pub fn variations(&self) -> u8 {
        self.more + 1
    }

    /// The brief sent to the agent, with the chosen format, style and variations, and the chips
    /// shown under it in the log.
    fn compose(&self, brief: &str) -> (String, String) {
        let (format_label, format_line) = FORMATS[self.format];
        let mut lines = vec![brief.to_string()];
        let mut opts: Vec<String> = vec![];
        if !format_line.is_empty() {
            lines.push(format!("Format: {format_line}."));
            opts.push(format_label.into());
        }
        if self.style > 0 {
            lines.push(format!("Style direction: {}.", STYLES[self.style]));
            opts.push(STYLES[self.style].into());
        }
        let n = self.variations();
        if n > 1 {
            lines.push(format!("Make {n} variations as separate frames side by side, each a clearly different direction."));
            opts.push(format!("{n} variations"));
        }
        (lines.join("\n"), opts.join(" \u{b7} "))
    }

    /// Models for the current backend: (label, id passed to the CLI; empty = its default).
    pub fn models(&mut self) -> Vec<(String, String)> {
        match self.backend {
            Backend::Claude => CLAUDE_MODELS.iter().map(|(l, m)| (l.to_string(), m.to_string())).collect(),
            Backend::Gemini => GEMINI_MODELS.iter().map(|(l, m)| (l.to_string(), m.to_string())).collect(),
            Backend::Codex => {
                // The account may not support the config default, so offer what Codex lists for it.
                let listed = self.codex_models.get_or_insert_with(codex_models);
                if listed.is_empty() {
                    vec![("Default".into(), String::new())]
                } else {
                    listed.clone()
                }
            }
        }
    }

    pub fn model_choice(&mut self) -> (String, String) {
        let models = self.models();
        let i = self.model[self.backend.index()].min(models.len() - 1);
        models[i].clone()
    }

    /// Whether the selected agent can run here (a test's stand-in agent always can).
    pub fn agent_ready(&self) -> bool {
        #[cfg(test)]
        if self.fake_agent.is_some() {
            return true;
        }
        self.backend.installed()
    }

    /// Starts a new chat in this file; earlier chats stay in the chat menu.
    pub fn new_chat(&mut self) {
        if self.run.is_none() {
            self.start_chat();
            self.save();
        }
    }
}

impl App {
    pub fn open_ai(&mut self) {
        self.ui.rail = Some(RailItem::Ai);
        self.ui.left_collapsed = false;
        self.ai_panel.focus_prompt = true;
    }

    /// Sends the prompt box to the selected agent. Nothing runs before this: it is only called
    /// for an explicit Design (button or Ctrl+Enter).
    pub fn ai_panel_submit(&mut self, ctx: &egui::Context) {
        let brief = self.ai_panel.prompt.trim().to_string();
        if brief.is_empty() || self.ai_panel.run.is_some() {
            return;
        }
        let (prompt, opts) = self.ai_panel.compose(&brief);
        self.ai_panel.title_if_new(&brief);
        let (model_label, _) = self.ai_panel.model_choice();
        let note = (model_label.ends_with("(fast)") && brief.chars().count() > 400)
            .then(|| "Fast model: good for quick edits, but full pages come out simpler. Pick a larger model for big briefs.".to_string());
        self.ai_panel.entries.push(Entry::Brief { text: brief, opts });
        self.ai_panel.entries.push(Entry::Reply(Reply {
            note,
            model: None,
            steps: vec![],
            text: String::new(),
            status: Status::Running,
            error: None,
            started: self.now,
            seconds: None,
        }));
        let reply = self.ai_panel.entries.len() - 1;
        self.ai_panel.stick_bottom = true;
        self.ai_panel.touch();
        match self.ai_panel_start(ctx, &prompt, reply) {
            Ok(run) => {
                self.ai_panel.run = Some(run);
                self.ai_panel.prompt.clear();
                self.ai_panel.save();
            }
            Err(e) => {
                if let Some(Entry::Reply(r)) = self.ai_panel.entries.get_mut(reply) {
                    r.status = Status::Failed;
                    r.error = Some(e);
                    r.seconds = Some(0.0);
                }
            }
        }
    }

    fn ai_panel_start(&mut self, ctx: &egui::Context, prompt: &str, reply: usize) -> Result<Run, String> {
        let backend = self.ai_panel.backend;
        let found = match backend {
            Backend::Claude => find_claude().map(|p| (p, vec![])),
            Backend::Codex => find_codex(),
            Backend::Gemini => find_gemini(),
        };
        let mcp = crate::mcp_link::mcp_program();
        #[cfg(test)]
        let (found, mcp) = match self.ai_panel.fake_agent.clone() {
            Some(fake) => (Some((fake, vec![])), mcp.or_else(|| Some(PathBuf::from("desigma-mcp")))),
            None => (found, mcp),
        };
        let (program, lead) = found.ok_or_else(|| format!("{} was not found on PATH. {}", backend.label(), backend.install_hint()))?;
        let mcp = mcp.ok_or("desigma-mcp was not found next to desigma. Reinstall desigma.")?;
        // The agent edits this document live, so the bridge must be on, and it stays on: the
        // preference is saved so it is on at every launch.
        if self.bridge.bridge.is_none() {
            self.start_bridge(ctx)?;
        }
        if let Some(lib) = &self.lib {
            let _ = crate::comments::settings::save_flag(lib.root(), crate::bridge::FLAG, true);
        }
        let workspace = crate::mcp_link::workspace_dir(self);
        let bridge_file = self.lib.as_ref().map(|l| l.root().join(crate::bridge::DISCOVERY_FILE));
        let (_, model) = self.ai_panel.model_choice();
        let session = self.ai_panel.sessions[backend.index()].clone();
        let dir = std::env::temp_dir().join("desigma-ai");
        std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot prepare {}: {e}", dir.display()))?;
        // The agent renders previews of its own work here to check them: in the library, where
        // desigma-mcp may write. A launch always has a library; without one (tests), a scratch folder.
        let previews = match &self.lib {
            Some(lib) => lib.root().join("ai-previews"),
            None => dir.join("previews"),
        };
        let _ = std::fs::create_dir_all(&previews);
        let guide = GUIDE.replace("{{PREVIEWS}}", &previews.to_string_lossy().replace('\\', "/"));
        // The guide goes with the first brief of a conversation; a resumed session already has it.
        let with_guide = format!("{guide}\n\n# The user's brief\n\n{prompt}");

        let mut cmd = Command::new(program);
        cmd.args(lead);
        let input = match backend {
            Backend::Claude => {
                let guide_path = dir.join("guide.md");
                std::fs::write(&guide_path, &guide).map_err(|e| e.to_string())?;
                let mcp_path = dir.join("mcp.json");
                let mut server = json!({ "command": mcp.to_string_lossy(), "args": ["--workspace", workspace.to_string_lossy()] });
                if let Some(f) = &bridge_file {
                    server["env"] = json!({ "DESIGMA_BRIDGE_FILE": f.to_string_lossy() });
                }
                std::fs::write(&mcp_path, json!({ "mcpServers": { "desigma": server } }).to_string()).map_err(|e| e.to_string())?;
                // desigma's tools and file reading only: no shell, no edits outside the document.
                cmd.args(["-p", "--output-format", "stream-json", "--verbose", "--strict-mcp-config", "--mcp-config"])
                    .arg(&mcp_path)
                    .arg("--append-system-prompt-file")
                    .arg(&guide_path)
                    .args(["--tools", "Read", "--allowedTools", "mcp__desigma", "Read"]);
                if !model.is_empty() {
                    cmd.args(["--model", model.as_str()]);
                }
                if let Some(id) = &session {
                    cmd.args(["--resume", id.as_str()]);
                }
                prompt.to_string()
            }
            Backend::Codex => {
                let lit = |s: &str| format!("'{s}'");
                cmd.args(["exec", "--json", "--skip-git-repo-check", "-s", "read-only", "-C"])
                    .arg(&dir)
                    .arg("-c")
                    .arg(format!("mcp_servers.desigma.command={}", lit(&mcp.to_string_lossy())))
                    .arg("-c")
                    .arg(format!("mcp_servers.desigma.args=[{}, {}]", lit("--workspace"), lit(&workspace.to_string_lossy())))
                    // Unattended runs cannot answer approval prompts: pre-approve desigma's tools for this run.
                    .args(["-c", "mcp_servers.desigma.default_tools_approval_mode='approve'", "-c", "approval_policy='never'"]);
                if let Some(f) = &bridge_file {
                    cmd.arg("-c").arg(format!("mcp_servers.desigma.env.DESIGMA_BRIDGE_FILE={}", lit(&f.to_string_lossy())));
                }
                if !model.is_empty() {
                    cmd.args(["-m", model.as_str()]);
                }
                if let Some(id) = &session {
                    cmd.args(["resume", id.as_str()]);
                }
                cmd.arg("-");
                if session.is_some() {
                    prompt.to_string()
                } else {
                    with_guide
                }
            }
            Backend::Gemini => {
                // Gemini reads MCP servers from the workspace's own .gemini/settings.json, so the
                // panel's scratch folder gets one: the user's own Gemini settings stay untouched.
                let mut server = json!({ "command": mcp.to_string_lossy(), "args": ["--workspace", workspace.to_string_lossy()] });
                if let Some(f) = &bridge_file {
                    server["env"] = json!({ "DESIGMA_BRIDGE_FILE": f.to_string_lossy() });
                }
                let settings_dir = dir.join(".gemini");
                std::fs::create_dir_all(&settings_dir).map_err(|e| e.to_string())?;
                // desigma's tools and file reading only: no shell, web, file writing or memory.
                let excluded = ["run_shell_command", "web_fetch", "google_web_search", "write_file", "replace", "save_memory"];
                let settings = json!({ "mcpServers": { "desigma": server }, "excludeTools": excluded });
                std::fs::write(settings_dir.join("settings.json"), settings.to_string()).map_err(|e| e.to_string())?;
                cmd.args(["--output-format", "stream-json", "--allowed-mcp-server-names", "desigma"]);
                if !model.is_empty() {
                    cmd.args(["--model", model.as_str()]);
                }
                // Gemini has no resume for one-shot runs: the guide goes with every brief.
                with_guide
            }
        };
        cmd.current_dir(&dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        // The agents start their own tools (the MCP server, node): give them the complete PATH.
        if let Ok(path) = std::env::join_paths(search_dirs()) {
            cmd.env("PATH", path);
        }
        for key in ["CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT", "CLAUDE_CODE_SSE_PORT"] {
            cmd.env_remove(key);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().map_err(|e| format!("Could not start {}: {e}", backend.label()))?;

        if let Some(mut stdin) = child.stdin.take() {
            std::thread::spawn(move || {
                let _ = stdin.write_all(input.as_bytes());
            });
        }
        let stderr = Arc::new(Mutex::new(String::new()));
        if let Some(mut err) = child.stderr.take() {
            let tail = stderr.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while let Ok(n) = err.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let mut t = tail.lock().unwrap_or_else(|e| e.into_inner());
                    t.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if t.len() > 4000 {
                        let cut = t.len() - 4000;
                        let cut = (cut..t.len()).find(|i| t.is_char_boundary(*i)).unwrap_or(t.len());
                        t.drain(..cut);
                    }
                }
            });
        }
        let (tx, rx) = channel();
        let stdout = child.stdout.take().ok_or("No output from the agent")?;
        let repaint = ctx.clone();
        std::thread::spawn(move || read_events(stdout, backend, tx, repaint));
        Ok(Run { child, rx, reply, backend, stderr, eof: false })
    }

    /// Stops the running agent and everything it started.
    pub fn ai_panel_stop(&mut self) {
        if let Some(mut run) = self.ai_panel.run.take() {
            kill_tree(&mut run.child);
            if let Some(Entry::Reply(r)) = self.ai_panel.entries.get_mut(run.reply) {
                r.status = Status::Stopped;
                r.seconds = Some(self.now - r.started);
            }
            self.ai_panel.touch();
            self.ai_panel.save();
        }
    }

    /// Loads the chats of the file now open; saves progress every few seconds and at the end of a run.
    fn sync_history(&mut self) {
        let ident = self.lib_file.as_ref().map(|f| format!("lib:{}", f.id)).or_else(|| self.file_path.as_ref().map(|p| format!("path:{}", p.display())));
        if !self.ai_panel.history_ready || ident != self.ai_panel.loaded_ident {
            if self.ai_panel.run.is_some() {
                self.ai_panel_stop();
            }
            if self.ai_panel.history_ready {
                self.ai_panel.save();
            }
            let key = history::file_key(self);
            self.ai_panel.load(key);
            self.ai_panel.loaded_ident = ident;
        }
        if self.ai_panel.dirty && (self.ai_panel.run.is_none() || self.now - self.ai_panel.last_save > 3.0) {
            self.ai_panel.touch();
            self.ai_panel.save();
            self.ai_panel.last_save = self.now;
        }
    }

    /// Applies the agent's progress; called every frame (also while the window is minimized).
    pub fn poll_ai(&mut self, ctx: &egui::Context) {
        self.sync_history();
        // A run needs live editing: if it was switched off mid-run, switch it back on.
        if self.ai_panel.run.is_some() && self.bridge.bridge.is_none() && self.home.is_none() {
            let _ = self.start_bridge(ctx);
        }
        let now = self.now;
        let ai = &mut self.ai_panel;
        let Some(run) = ai.run.as_mut() else { return };
        let Some(Entry::Reply(reply)) = ai.entries.get_mut(run.reply) else {
            ai.run = None;
            return;
        };
        while let Ok(event) = run.rx.try_recv() {
            match event {
                Event::Session(id) => ai.sessions[run.backend.index()] = Some(id),
                Event::Model(m) => reply.model = Some(m),
                Event::Text(t) => {
                    if run.backend == Backend::Gemini {
                        reply.text.push_str(&t);
                    } else {
                        reply.text = t;
                    }
                }
                Event::Tool { id, name, input } => {
                    let (verb, detail) = describe(&name, &input);
                    reply.steps.push(Step { id, verb, detail, ok: None });
                    if reply.steps.len() > 400 {
                        reply.steps.remove(0);
                    }
                }
                Event::ToolResult { id, ok } => {
                    if let Some(s) = reply.steps.iter_mut().rev().find(|s| s.id == id) {
                        s.ok = Some(ok);
                    }
                }
                Event::Done { ok, text } => {
                    if !text.is_empty() {
                        reply.text = text;
                    }
                    if reply.status == Status::Running {
                        reply.status = if ok { Status::Done } else { Status::Failed };
                    }
                }
                Event::Failed(msg) => {
                    reply.status = Status::Failed;
                    reply.error = Some(msg);
                }
                Event::Eof => run.eof = true,
            }
            ai.stick_bottom = true;
            ai.dirty = true;
        }
        if !run.eof {
            return;
        }
        let success = match run.child.try_wait() {
            Ok(Some(status)) => status.success(),
            Ok(None) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
                return;
            }
            Err(_) => false,
        };
        if reply.status == Status::Running {
            reply.status = if success { Status::Done } else { Status::Failed };
        }
        if reply.status == Status::Failed && reply.error.is_none() {
            let tail = run.stderr.lock().map(|t| t.trim().to_string()).unwrap_or_default();
            let last = tail.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
            reply.error = Some(if last.is_empty() { "The agent stopped before finishing.".into() } else { last });
        }
        reply.seconds = Some(now - reply.started);
        ai.run = None;
        // Save the finished run right away; no further frame may come until the user moves.
        ai.touch();
        ai.save();
        ai.last_save = now;
    }
}

/// Reads the agent's JSON lines into events until it closes its output.
fn read_events(stdout: impl Read, backend: Backend, tx: Sender<Event>, ctx: egui::Context) {
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        let events = match backend {
            Backend::Claude => claude_events(&v),
            Backend::Codex => codex_events(&v),
            Backend::Gemini => gemini_events(&v),
        };
        for e in events {
            if tx.send(e).is_err() {
                return;
            }
        }
        ctx.request_repaint();
    }
    let _ = tx.send(Event::Eof);
    ctx.request_repaint();
}

fn s(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// Claude Code `--output-format stream-json`.
fn claude_events(m: &Value) -> Vec<Event> {
    let mut out = vec![];
    let content = || m.pointer("/message/content").and_then(Value::as_array).cloned().unwrap_or_default();
    match m.get("type").and_then(Value::as_str) {
        Some("system") if s(m, "subtype") == "init" => {
            out.push(Event::Session(s(m, "session_id")));
            if !s(m, "model").is_empty() {
                out.push(Event::Model(s(m, "model")));
            }
        }
        Some("assistant") => {
            for c in content() {
                match c.get("type").and_then(Value::as_str) {
                    Some("text") if !s(&c, "text").trim().is_empty() => out.push(Event::Text(s(&c, "text"))),
                    Some("tool_use") => out.push(Event::Tool { id: s(&c, "id"), name: s(&c, "name"), input: c.get("input").cloned().unwrap_or(Value::Null) }),
                    _ => {}
                }
            }
        }
        Some("user") => {
            for c in content() {
                if c.get("type").and_then(Value::as_str) == Some("tool_result") {
                    let failed = c.get("is_error").and_then(Value::as_bool).unwrap_or(false);
                    out.push(Event::ToolResult { id: s(&c, "tool_use_id"), ok: !failed });
                }
            }
        }
        Some("result") => {
            let ok = s(m, "subtype") == "success" && !m.get("is_error").and_then(Value::as_bool).unwrap_or(false);
            out.push(Event::Done { ok, text: s(m, "result") });
        }
        _ => {}
    }
    out
}

/// Gemini `--output-format stream-json`: init / message / tool_use / tool_result / error / result.
fn gemini_events(m: &Value) -> Vec<Event> {
    match m.get("type").and_then(Value::as_str) {
        Some("init") => {
            let mut out = vec![Event::Session(s(m, "session_id"))];
            if !s(m, "model").is_empty() {
                out.push(Event::Model(s(m, "model")));
            }
            out
        }
        Some("message") if s(m, "role") == "assistant" => {
            let text = s(m, "content");
            if text.trim().is_empty() {
                vec![]
            } else {
                vec![Event::Text(text)]
            }
        }
        Some("tool_use") => vec![Event::Tool { id: s(m, "tool_id"), name: s(m, "tool_name"), input: m.get("parameters").cloned().unwrap_or(Value::Null) }],
        Some("tool_result") => vec![Event::ToolResult { id: s(m, "tool_id"), ok: s(m, "status") != "error" }],
        Some("error") => {
            let msg = s(m, "message");
            if s(m, "severity") == "warning" {
                vec![]
            } else {
                vec![Event::Failed(if msg.is_empty() { "Gemini reported an error".into() } else { msg })]
            }
        }
        Some("result") => vec![Event::Done { ok: s(m, "status") != "error", text: String::new() }],
        _ => vec![],
    }
}

/// Codex `exec --json`.
fn codex_events(m: &Value) -> Vec<Event> {
    let item = m.get("item").cloned().unwrap_or(Value::Null);
    let kind = s(&item, "type");
    match (m.get("type").and_then(Value::as_str), kind.as_str()) {
        (Some("thread.started"), _) => vec![Event::Session(s(m, "thread_id"))],
        (Some("item.started"), "mcp_tool_call") => {
            vec![Event::Tool { id: s(&item, "id"), name: s(&item, "tool"), input: item.get("arguments").cloned().unwrap_or(Value::Null) }]
        }
        (Some("item.completed"), "mcp_tool_call") => {
            let ok = s(&item, "status") != "failed" && item.get("error").is_none_or(Value::is_null);
            vec![Event::ToolResult { id: s(&item, "id"), ok }]
        }
        (Some("item.completed"), "agent_message") => vec![Event::Text(s(&item, "text"))],
        (Some("turn.failed"), _) | (Some("error"), _) => {
            let msg = m.pointer("/error/message").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| s(m, "message"));
            vec![Event::Failed(if msg.is_empty() { "Codex reported an error".into() } else { msg })]
        }
        (Some("turn.completed"), _) => vec![Event::Done { ok: true, text: String::new() }],
        _ => vec![],
    }
}

/// A step's verb and short detail for the log, e.g. ("Draw", "Hero card").
pub fn describe(name: &str, input: &Value) -> (String, String) {
    // Claude names MCP tools mcp__<server>__<tool>.
    let tool = name.strip_prefix("mcp__").and_then(|rest| rest.split_once("__")).map_or(name, |(_, t)| t);
    let verb = match tool {
        "desigma_get_document" => "Read document",
        "desigma_list_nodes" => "Scan layers",
        "desigma_get_node" => "Inspect layer",
        "desigma_get_selection" => "Read selection",
        "desigma_get_variables" => "Read variables",
        "desigma_create_node" => "Create",
        "desigma_import_svg" => "Draw",
        "desigma_set_appearance" => "Style",
        "desigma_set_text_style" => "Set type",
        "desigma_update_node" => "Adjust",
        "desigma_move_node" => "Move",
        "desigma_delete_node" => "Delete",
        "desigma_create_page" => "New page",
        "desigma_export_image" => "Render preview",
        "desigma_select_nodes" => "Reveal",
        "desigma_add_keyframe" => "Keyframe",
        "desigma_apply_animation_preset" => "Animate",
        "desigma_generate_code" => "Generate code",
        "desigma_batch" => "Build",
        "desigma_set_auto_layout" => "Lay out",
        "desigma_set_layout_child" => "Size",
        "desigma_set_effects" => "Effects",
        "desigma_duplicate_node" => "Duplicate",
        "desigma_create_component" => "Make component",
        "desigma_create_instance" => "Place instance",
        "desigma_create_variable_collection" => "Tokens",
        "desigma_create_variable" => "Token",
        "desigma_bind_variable" => "Bind token",
        "desigma_set_variable_mode" => "Switch mode",
        "desigma_create_style" => "New style",
        "desigma_apply_style" => "Apply style",
        "Read" => "Review preview",
        other => other.trim_start_matches("desigma_"),
    };
    let verb = verb.replace('_', " ");
    let get = |k: &str| input.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let file = |k: &str| get(k).rsplit(['\\', '/']).next().unwrap_or_default().to_string();
    let mut detail = if tool == "desigma_create_node" && !get("name").is_empty() {
        format!("{} · {}", get("kind"), get("name"))
    } else {
        [get("name"), get("text").chars().take(40).collect(), get("kind"), get("query"), file("path"), file("file_path")]
            .into_iter()
            .find(|t| !t.is_empty())
            .unwrap_or_default()
    };
    if let Some(ops) = input.get("operations").and_then(Value::as_array) {
        detail = format!("{} edit{}", ops.len(), if ops.len() == 1 { "" } else { "s" });
    }
    if let Some(ids) = input.get("node_ids").and_then(Value::as_array) {
        detail = format!("{} layer{}", ids.len(), if ids.len() == 1 { "" } else { "s" });
    }
    if let (Some(w), Some(h)) = (input.get("width").and_then(Value::as_f64), input.get("height").and_then(Value::as_f64)) {
        detail = format!("{detail}  {}×{}", w.round(), h.round()).trim().to_string();
    }
    (verb, detail)
}

fn kill_tree(child: &mut Child) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // The agent's own children (the MCP server) go with it.
        let _ = Command::new("taskkill")
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn on_path(file: &str) -> Option<PathBuf> {
    search_dirs().iter().map(|d| d.join(file)).find(|f| f.is_file())
}

/// Folders to look in for the agent programs, in order: this process's PATH, the saved user and
/// machine PATH (an app started from the Start Menu can receive a cut-off PATH when the saved one
/// is very long), npm's global prefix from ~/.npmrc, npm's default global folder and Node.js.
fn search_dirs() -> &'static [PathBuf] {
    static DIRS: std::sync::OnceLock<Vec<PathBuf>> = std::sync::OnceLock::new();
    DIRS.get_or_init(|| {
        let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
        #[cfg(windows)]
        for key in [r"HKCU\Environment", r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment"] {
            if let Some(saved) = saved_path(key) {
                dirs.extend(std::env::split_paths(&saved));
            }
        }
        if let Some(rc) = dirs::home_dir().and_then(|h| std::fs::read_to_string(h.join(".npmrc")).ok()) {
            for line in rc.lines() {
                let line = line.trim();
                if let Some(value) = line.strip_prefix("prefix").map(str::trim_start).and_then(|r| r.strip_prefix('=')) {
                    dirs.push(PathBuf::from(value.trim()));
                }
            }
        }
        if let Some(appdata) = std::env::var_os("APPDATA") {
            dirs.push(PathBuf::from(appdata).join("npm"));
        }
        if cfg!(windows) {
            dirs.push(PathBuf::from(r"C:\Program Files\nodejs"));
        }
        let mut seen = std::collections::HashSet::new();
        dirs.retain(|d| !d.as_os_str().is_empty() && seen.insert(d.to_string_lossy().to_lowercase().trim_end_matches(['\\', '/']).to_string()));
        dirs
    })
}

/// The Path value stored under a registry environment key, with %VARIABLES% expanded.
#[cfg(windows)]
fn saved_path(key: &str) -> Option<String> {
    use std::os::windows::process::CommandExt;
    let out =
        Command::new("reg").args(["query", key, "/v", "Path"]).creation_flags(CREATE_NO_WINDOW).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    // "    Path    REG_EXPAND_SZ    C:\a;%USERPROFILE%\b"
    let line = text.lines().find(|l| l.trim_start().starts_with("Path"))?;
    let value = line.split_once("REG_")?.1.split_once("    ")?.1.trim();
    Some(expand_vars(value))
}

#[cfg(windows)]
fn expand_vars(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let Some(j) = after.find('%') else {
            out.push_str(&rest[i..]);
            return out;
        };
        let name = &after[..j];
        match std::env::var(name) {
            Ok(v) => out.push_str(&v),
            Err(_) => out.push_str(&rest[i..i + j + 2]),
        }
        rest = &after[j + 1..];
    }
    out.push_str(rest);
    out
}

/// npm installs put a .cmd/.ps1 shim on PATH; run the program behind it so arguments are not
/// re-parsed by a shell.
fn beside_shim(shims: &[&str], rel: &str) -> Option<PathBuf> {
    shims.iter().filter_map(|s| on_path(s)).filter_map(|s| s.parent().map(|d| d.join(rel))).find(|p| p.is_file())
}

fn find_claude() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("DESIGMA_CLAUDE").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    if !cfg!(windows) {
        return on_path("claude");
    }
    on_path("claude.exe")
        .or_else(|| beside_shim(&["claude.cmd", "claude.ps1", "claude"], "node_modules/@anthropic-ai/claude-code/bin/claude.exe"))
        .or_else(|| dirs::home_dir().map(|h| h.join(".local").join("bin").join("claude.exe")).filter(|p| p.is_file()))
}

/// The program to run for Codex and the arguments before its own.
fn find_codex() -> Option<(PathBuf, Vec<PathBuf>)> {
    if !cfg!(windows) {
        return on_path("codex").map(|p| (p, vec![]));
    }
    if let Some(js) = beside_shim(&["codex.cmd", "codex.ps1", "codex"], "node_modules/@openai/codex/bin/codex.js") {
        return on_path("node.exe").map(|node| (node, vec![js]));
    }
    on_path("codex.exe").map(|p| (p, vec![]))
}

/// The program to run for Gemini and the arguments before its own.
fn find_gemini() -> Option<(PathBuf, Vec<PathBuf>)> {
    if !cfg!(windows) {
        return on_path("gemini").map(|p| (p, vec![]));
    }
    if let Some(js) = beside_shim(&["gemini.cmd", "gemini.ps1", "gemini"], "node_modules/@google/gemini-cli/dist/index.js") {
        return on_path("node.exe").map(|node| (node, vec![js]));
    }
    on_path("gemini.exe").map(|p| (p, vec![]))
}

/// Models Codex lists for this account in its own cache, best first.
fn codex_models() -> Vec<(String, String)> {
    let Some(file) = dirs::home_dir().map(|h| h.join(".codex").join("models_cache.json")) else { return vec![] };
    let Ok(text) = std::fs::read_to_string(file) else { return vec![] };
    let Ok(v) = serde_json::from_str::<Value>(&text) else { return vec![] };
    let mut models: Vec<&Value> = v
        .get("models")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter(|m| m.get("visibility").and_then(Value::as_str) == Some("list")).collect())
        .unwrap_or_default();
    models.sort_by_key(|m| m.get("priority").and_then(Value::as_i64).unwrap_or(99));
    models
        .into_iter()
        .filter_map(|m| {
            let id = m.get("slug").and_then(Value::as_str)?;
            let label = m.get("display_name").and_then(Value::as_str).unwrap_or(id);
            // Say which one is the quick, lighter model so it is not picked for big briefs by accident.
            let fast = m.get("description").and_then(Value::as_str).is_some_and(|d| d.to_lowercase().contains("fast"));
            Some((if fast { format!("{label} (fast)") } else { label.to_string() }, id.to_string()))
        })
        .collect()
}

/// `--panel ai-agent`: the panel with a finished example run, for screenshots.
pub fn preset(app: &mut App) {
    app.open_ai();
    app.ai_panel.focus_prompt = false;
    if app.lib_file.is_some() || app.file_path.is_some() {
        // A real file: its saved chats load on the first frame.
        return;
    }
    app.ai_panel.format = 1;
    app.ai_panel.style = 3;
    app.ai_panel
        .entries
        .push(Entry::Brief { text: "Membership card screen for a climbing gym called Crux Hall".into(), opts: "Mobile screen \u{b7} Dark mode".into() });
    let steps = [
        ("desigma_get_document", json!({})),
        ("desigma_create_node", json!({"kind": "frame", "name": "Membership", "width": 390, "height": 844})),
        ("desigma_set_auto_layout", json!({})),
        ("desigma_import_svg", json!({"name": "Membership card"})),
        ("desigma_batch", json!({"operations": [{}, {}, {}, {}, {}, {}]})),
        ("desigma_export_image", json!({"path": "crux-hall.png"})),
        ("Read", json!({"file_path": "crux-hall.png"})),
    ];
    let steps = steps
        .iter()
        .enumerate()
        .map(|(i, (name, input))| {
            let (verb, detail) = describe(name, input);
            Step { id: i.to_string(), verb, detail, ok: Some(true) }
        })
        .collect();
    app.ai_panel.entries.push(Entry::Reply(Reply {
        note: None,
        model: Some("claude-opus-5".into()),
        steps,
        text: "Built a 390×844 Crux Hall membership screen: member card with QR code, visits this month, next class and a schedule button.".into(),
        status: Status::Done,
        error: None,
        started: 0.0,
        seconds: Some(48.0),
    }));
    app.ai_panel.prompt = "Now a class schedule screen in the same style".into();
    app.ai_panel.stick_bottom = true;
    // An unsaved document has no stored chats: keep the sample as this session's chat.
    let entries = std::mem::take(&mut app.ai_panel.entries);
    app.ai_panel.history_ready = true;
    app.ai_panel.start_chat();
    app.ai_panel.entries = entries;
    app.ai_panel.title_if_new("Membership card screen for a climbing gym called Crux Hall");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_stream_becomes_events() {
        let init = json!({"type": "system", "subtype": "init", "session_id": "abc", "model": "claude-opus-5"});
        assert!(matches!(claude_events(&init).as_slice(), [Event::Session(id), Event::Model(m)] if id == "abc" && m == "claude-opus-5"));
        let tool = json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "t1", "name": "mcp__desigma__desigma_import_svg", "input": {"name": "Hero"}}]}});
        assert!(matches!(claude_events(&tool).as_slice(), [Event::Tool { name, .. }] if name.ends_with("import_svg")));
        let result = json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "is_error": true}]}});
        assert!(matches!(claude_events(&result).as_slice(), [Event::ToolResult { ok: false, .. }]));
        let done = json!({"type": "result", "subtype": "success", "is_error": false, "result": "Made it"});
        assert!(matches!(claude_events(&done).as_slice(), [Event::Done { ok: true, text }] if text == "Made it"));
    }

    #[test]
    fn codex_stream_becomes_events() {
        let started = json!({"type": "thread.started", "thread_id": "th"});
        assert!(matches!(codex_events(&started).as_slice(), [Event::Session(id)] if id == "th"));
        let call = json!({"type": "item.completed", "item": {"id": "i1", "type": "mcp_tool_call", "tool": "desigma_create_node", "status": "completed"}});
        assert!(matches!(codex_events(&call).as_slice(), [Event::ToolResult { ok: true, .. }]));
        let failed = json!({"type": "turn.failed", "error": {"message": "model not supported"}});
        assert!(matches!(codex_events(&failed).as_slice(), [Event::Failed(m)] if m == "model not supported"));
    }

    #[test]
    fn gemini_stream_becomes_events() {
        let tool = json!({"type": "tool_use", "tool_id": "g1", "tool_name": "desigma_create_node", "parameters": {"kind": "frame"}});
        assert!(matches!(gemini_events(&tool).as_slice(), [Event::Tool { id, .. }] if id == "g1"));
        let text = json!({"type": "message", "role": "assistant", "content": "Done."});
        assert!(matches!(gemini_events(&text).as_slice(), [Event::Text(t)] if t == "Done."));
        assert!(gemini_events(&json!({"type": "error", "severity": "warning", "message": "slow"})).is_empty());
        assert!(matches!(gemini_events(&json!({"type": "result", "status": "error"})).as_slice(), [Event::Done { ok: false, .. }]));
    }

    #[test]
    fn steps_read_naturally() {
        assert_eq!(describe("mcp__desigma__desigma_import_svg", &json!({"name": "Hero card"})), ("Draw".into(), "Hero card".into()));
        let (verb, detail) = describe("desigma_create_node", &json!({"kind": "frame", "name": "Home", "width": 390.0, "height": 844.0}));
        assert_eq!((verb.as_str(), detail.as_str()), ("Create", "frame · Home  390×844"));
        assert_eq!(describe("desigma_batch", &json!({"operations": [{}, {}]})), ("Build".into(), "2 edits".into()));
    }

    #[test]
    fn brief_carries_the_chosen_options() {
        let ai = AiState { format: 1, style: 3, more: 2, ..Default::default() };
        let (prompt, opts) = ai.compose("A login screen");
        assert!(prompt.starts_with("A login screen\nFormat: Mobile app screen"), "{prompt}");
        assert!(prompt.contains("Style direction: Dark mode.") && prompt.contains("Make 3 variations"), "{prompt}");
        assert_eq!(opts, "Mobile screen \u{b7} Dark mode \u{b7} 3 variations");
        let plain = AiState::default().compose("A login screen");
        assert_eq!(plain, ("A login screen".to_string(), String::new()), "Auto adds nothing");
    }

    #[test]
    fn the_guide_needs_no_tools_outside_desigma() {
        // desigma is pure Rust: the guide may only name desigma's own tools and file reading.
        assert!(!GUIDE.contains("assets_"), "the guide names a tool desigma does not ship");
        assert!(GUIDE.contains("{{PREVIEWS}}"));
        for quick in ACTIONS {
            assert!(!quick.1.contains("ai-code"), "{}", quick.0);
        }
    }
}
