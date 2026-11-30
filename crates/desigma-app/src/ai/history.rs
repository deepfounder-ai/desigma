//! AI chat history, kept per design file next to the library (`<library>/ai-chats/<key>.json`) so
//! conversations survive restarts and updates. A file can hold several chats; the open one lives in
//! `AiState::entries` / `sessions` and is copied back into `chats` when saved or switched.

use super::{AiState, Entry, Status};
use crate::app::App;
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub const UNTITLED: &str = "New chat";

#[derive(Clone, Serialize, Deserialize)]
pub struct Chat {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub created: u64,
    #[serde(default)]
    pub updated: u64,
    #[serde(default)]
    pub entries: Vec<Entry>,
    /// Agent conversations to resume, one per backend; a list, so chats written by a build with
    /// fewer backends still load.
    #[serde(default)]
    pub sessions: Vec<Option<String>>,
}

impl Chat {
    fn new() -> Self {
        let now = now_secs();
        Self {
            id: format!("chat-{}", uuid::Uuid::new_v4().simple()),
            title: UNTITLED.into(),
            pinned: false,
            created: now,
            updated: now,
            entries: vec![],
            sessions: vec![],
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct ChatFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    file_name: String,
    #[serde(default)]
    current: Option<String>,
    #[serde(default)]
    chats: Vec<Chat>,
}

/// Where the open design file's chats are stored.
#[derive(Clone)]
pub struct FileKey {
    pub name: String,
    pub path: PathBuf,
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// "now", "5m", "3h", "2d", "6w".
pub fn ago(secs: u64) -> String {
    let d = now_secs().saturating_sub(secs);
    match d {
        0..=59 => "now".into(),
        60..=3599 => format!("{}m", d / 60),
        3600..=86_399 => format!("{}h", d / 3600),
        86_400..=1_209_599 => format!("{}d", d / 86_400),
        _ => format!("{}w", d / 604_800),
    }
}

/// The open file's chat store: library files by their id, other files by their path. A document
/// that was never saved has no key; its chats stay in memory.
pub fn file_key(app: &App) -> Option<FileKey> {
    let dir = app.lib.as_ref().map(|l| l.root().join("ai-chats")).or_else(|| dirs::data_dir().map(|d| d.join("desigma").join("ai-chats")))?;
    let name = if app.doc.name.is_empty() { "Untitled".to_string() } else { app.doc.name.clone() };
    let key = if let Some(f) = &app.lib_file {
        format!("lib-{}", f.id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect::<String>())
    } else if let Some(p) = &app.file_path {
        let canonical = p.canonicalize().unwrap_or_else(|_| p.clone());
        let mut h = std::collections::hash_map::DefaultHasher::new();
        canonical.to_string_lossy().to_lowercase().hash(&mut h);
        format!("file-{:016x}", h.finish())
    } else {
        return None;
    };
    Some(FileKey { path: dir.join(format!("{key}.json")), name })
}

/// A chat title from the first brief: its first line, cut at a word near 48 characters.
pub fn title_from(brief: &str) -> String {
    let line = brief.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or(UNTITLED).trim_start_matches(['#', '*', ' ']);
    if line.chars().count() <= 48 {
        return line.to_string();
    }
    let cut: String = line.chars().take(48).collect();
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(head, _)| head).trim_end_matches([',', '.', ':', ';', '-']);
    format!("{cut}\u{2026}")
}

impl AiState {
    /// Copies the open chat (log and agent sessions) back into the list.
    fn sync_current(&mut self) {
        let (entries, sessions) = (self.entries.clone(), self.sessions.to_vec());
        if let Some(c) = self.chats.iter_mut().find(|c| c.id == self.chat_id) {
            c.entries = entries;
            c.sessions = sessions;
        }
    }

    pub fn current_chat(&self) -> Option<&Chat> {
        self.chats.iter().find(|c| c.id == self.chat_id)
    }

    /// Chats for the menu: pinned first, then most recently used.
    pub fn sorted_chats(&self) -> Vec<&Chat> {
        let mut v: Vec<&Chat> = self.chats.iter().filter(|c| !c.entries.is_empty() || c.id == self.chat_id).collect();
        v.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.updated.cmp(&a.updated)));
        v
    }

    /// Marks the open chat as just used and schedules a save.
    pub fn touch(&mut self) {
        let now = now_secs();
        if let Some(c) = self.chats.iter_mut().find(|c| c.id == self.chat_id) {
            c.updated = now;
        }
        self.dirty = true;
    }

    /// Writes this file's chats (empty chats are not kept).
    pub fn save(&mut self) {
        self.sync_current();
        self.dirty = false;
        let Some(k) = &self.loaded else { return };
        let chats: Vec<Chat> = self.chats.iter().filter(|c| !c.entries.is_empty()).cloned().collect();
        if chats.is_empty() {
            let _ = std::fs::remove_file(&k.path);
            return;
        }
        let file = ChatFile { version: 1, file_name: k.name.clone(), current: Some(self.chat_id.clone()), chats };
        if let Some(dir) = k.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(bytes) = serde_json::to_vec(&file) {
            let _ = desigma_library::write_atomic(&k.path, &bytes);
        }
    }

    /// Loads the chats of the file now open (or starts empty) and opens the last one used.
    pub fn load(&mut self, key: Option<FileKey>) {
        let file: ChatFile = key.as_ref().and_then(|k| std::fs::read(&k.path).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        self.chats = file.chats;
        // A run cut short by a crash or restart cannot continue.
        for c in &mut self.chats {
            for e in &mut c.entries {
                if let Entry::Reply(r) = e {
                    if r.status == Status::Running {
                        r.status = Status::Stopped;
                    }
                }
            }
        }
        self.loaded = key;
        self.history_ready = true;
        self.chat_id.clear();
        let last = file.current.filter(|id| self.chats.iter().any(|c| &c.id == id)).or_else(|| self.sorted_chats().first().map(|c| c.id.clone()));
        match last {
            Some(id) => self.open_chat(&id),
            None => self.start_chat(),
        }
    }

    pub fn open_chat(&mut self, id: &str) {
        if !self.chat_id.is_empty() {
            self.sync_current();
        }
        let Some(c) = self.chats.iter().find(|c| c.id == id) else { return };
        self.entries = c.entries.clone();
        self.sessions = std::array::from_fn(|i| c.sessions.get(i).cloned().flatten());
        self.chat_id = c.id.clone();
        self.scroll = 0.0;
        self.stick_bottom = true;
        self.renaming = false;
        self.confirm_delete = false;
    }

    /// Opens a fresh chat (reusing the open one if it is still empty).
    pub fn start_chat(&mut self) {
        if !self.chat_id.is_empty() {
            self.sync_current();
            if self.entries.is_empty() {
                return;
            }
        }
        let chat = Chat::new();
        let id = chat.id.clone();
        self.chats.push(chat);
        self.entries.clear();
        self.sessions = Default::default();
        self.chat_id = id;
        self.scroll = 0.0;
        self.renaming = false;
        self.confirm_delete = false;
    }

    pub fn rename_chat(&mut self, title: &str) {
        let title = title.trim();
        if let Some(c) = self.chats.iter_mut().find(|c| c.id == self.chat_id) {
            c.title = if title.is_empty() { UNTITLED.into() } else { title.chars().take(80).collect() };
        }
        self.save();
    }

    pub fn toggle_pin(&mut self) {
        if let Some(c) = self.chats.iter_mut().find(|c| c.id == self.chat_id) {
            c.pinned = !c.pinned;
        }
        self.save();
    }

    pub fn delete_chat(&mut self) {
        let id = self.chat_id.clone();
        self.chats.retain(|c| c.id != id);
        self.chat_id.clear();
        self.entries.clear();
        self.sessions = Default::default();
        let next = self.sorted_chats().first().map(|c| c.id.clone());
        match next {
            Some(next) => self.open_chat(&next),
            None => self.start_chat(),
        }
        self.save();
    }

    /// Names a new chat after its first brief.
    pub fn title_if_new(&mut self, brief: &str) {
        if let Some(c) = self.chats.iter_mut().find(|c| c.id == self.chat_id) {
            if c.title == UNTITLED {
                c.title = title_from(brief);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::{Reply, Step};

    fn key() -> FileKey {
        let dir = std::env::temp_dir().join(format!("desigma-ai-chats-{}", uuid::Uuid::new_v4().simple()));
        FileKey { name: "Design".into(), path: dir.join("lib-x.json") }
    }

    fn reply(status: Status) -> Entry {
        let step = Step { id: "1".into(), verb: "Create".into(), detail: "frame".into(), ok: Some(true) };
        Entry::Reply(Reply {
            note: None,
            model: Some("m".into()),
            steps: vec![step],
            text: "Built it.".into(),
            status,
            error: None,
            started: 0.0,
            seconds: Some(3.0),
        })
    }

    fn brief(text: &str) -> Entry {
        Entry::Brief { text: text.into(), opts: String::new() }
    }

    #[test]
    fn chats_survive_a_restart() {
        let k = key();
        let mut ai = AiState::default();
        ai.load(Some(k.clone()));
        ai.title_if_new("Pricing page for a notes app\nwith three tiers");
        ai.entries.push(brief("Pricing page"));
        ai.entries.push(reply(Status::Done));
        ai.sessions[0] = Some("s-1".into());
        ai.save();

        let mut again = AiState::default();
        again.load(Some(k.clone()));
        assert_eq!(again.entries.len(), 2);
        assert_eq!(again.sessions[0].as_deref(), Some("s-1"), "follow-ups resume the agent's session after a restart");
        assert_eq!(again.current_chat().unwrap().title, "Pricing page for a notes app");
        let _ = std::fs::remove_dir_all(k.path.parent().unwrap());
    }

    #[test]
    fn a_run_cut_short_reopens_as_stopped_and_chats_switch() {
        let k = key();
        let mut ai = AiState::default();
        ai.load(Some(k.clone()));
        ai.entries.push(brief("First"));
        ai.entries.push(reply(Status::Running));
        let first = ai.chat_id.clone();
        ai.save();
        ai.new_chat();
        assert_ne!(ai.chat_id, first);
        assert!(ai.entries.is_empty());
        ai.entries.push(brief("Second"));
        ai.save();

        let mut again = AiState::default();
        again.load(Some(k.clone()));
        assert_eq!(again.chats.len(), 2);
        assert!(matches!(&again.entries[0], Entry::Brief { text, .. } if text == "Second"), "the chat in use last reopens");
        again.open_chat(&first);
        assert!(matches!(&again.entries[1], Entry::Reply(r) if r.status == Status::Stopped));
        let _ = std::fs::remove_dir_all(k.path.parent().unwrap());
    }

    #[test]
    fn empty_chats_are_not_kept() {
        let k = key();
        let mut ai = AiState::default();
        ai.load(Some(k.clone()));
        ai.save();
        assert!(!k.path.exists(), "an empty chat writes nothing");
        ai.entries.push(brief("Keep"));
        ai.save();
        assert!(k.path.exists());
        ai.delete_chat();
        assert!(!k.path.exists(), "deleting the only chat removes the file");
        let _ = std::fs::remove_dir_all(k.path.parent().unwrap());
    }

    #[test]
    fn titles_come_from_the_first_line_of_the_brief() {
        assert_eq!(title_from("## Landing page\nmore"), "Landing page");
        let long = title_from("A very long brief that goes on and on about the many sections of a website");
        assert!(long.ends_with('\u{2026}') && long.chars().count() <= 49, "{long}");
    }
}
