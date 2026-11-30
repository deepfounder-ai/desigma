//! The AI panel against a stand-in agent: a script that prints what Claude Code prints and
//! records the arguments it was given, so the runner is tested without a real CLI (see `ai`).

use super::*;
use crate::ai::{Entry, Reply, Status};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// What the stand-in agent prints, line by line, like `claude -p --output-format stream-json`.
const BUILT_A_CARD: &str = r#"{"type":"system","subtype":"init","session_id":"s-1","model":"claude-test"}
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"mcp__desigma__desigma_create_node","input":{"kind":"frame","name":"Card","width":320,"height":200}}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":false}]}}
{"type":"assistant","message":{"content":[{"type":"text","text":"Built a card."}]}}
{"type":"result","subtype":"success","is_error":false,"result":"Built a card."}
"#;

/// A stand-in agent in its own folder: it writes its arguments to `args.txt` and what it reads on
/// stdin to `stdin.txt`, optionally waits, prints `out`, prints `err` on stderr and exits with
/// `code`. Returns (script, folder).
fn fake_agent(out: &str, err: &str, code: i32, wait: bool) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("desigma-ai-agent-{}", desigma_library::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let lines = dir.join("out.jsonl");
    std::fs::write(&lines, out).unwrap();
    let args = dir.join("args.txt");
    let stdin = dir.join("stdin.txt");
    #[cfg(windows)]
    let script = {
        let script = dir.join("agent.cmd");
        let mut body = format!("@echo off\r\necho %* > \"{}\"\r\nfindstr \"^\" > \"{}\"\r\n", args.display(), stdin.display());
        if wait {
            body.push_str("ping -n 30 127.0.0.1 >nul\r\n");
        }
        body.push_str(&format!("type \"{}\"\r\n", lines.display()));
        if !err.is_empty() {
            body.push_str(&format!("echo {err} 1>&2\r\n"));
        }
        body.push_str(&format!("exit /b {code}\r\n"));
        std::fs::write(&script, body).unwrap();
        script
    };
    #[cfg(not(windows))]
    let script = {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("agent.sh");
        let mut body = format!("#!/bin/sh\necho \"$@\" > '{}'\ncat > '{}'\n", args.display(), stdin.display());
        if wait {
            body.push_str("sleep 30\n");
        }
        body.push_str(&format!("cat '{}'\n", lines.display()));
        if !err.is_empty() {
            body.push_str(&format!("echo '{err}' >&2\n"));
        }
        body.push_str(&format!("exit {code}\n"));
        std::fs::write(&script, body).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script
    };
    (script, dir)
}

/// Sends `brief` to the stand-in agent, as pressing Design does.
fn design(s: &mut Sim, agent: &std::path::Path, brief: &str) {
    s.shell.app.ai_panel.fake_agent = Some(agent.to_path_buf());
    s.shell.app.open_ai();
    s.shell.app.ai_panel.prompt = brief.into();
    let ctx = s.ctx.clone();
    s.shell.app.ai_panel_submit(&ctx);
}

/// Pumps frames until the run ends.
fn finish(s: &mut Sim) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while s.app().ai_panel.running() {
        assert!(Instant::now() < deadline, "the agent run did not finish");
        s.frame(vec![]);
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn last_reply(s: &Sim) -> Reply {
    match s.app().ai_panel.entries.last() {
        Some(Entry::Reply(r)) => r.clone(),
        _ => panic!("no reply in the panel"),
    }
}

fn args_of(dir: &std::path::Path) -> String {
    std::fs::read_to_string(dir.join("args.txt")).unwrap_or_default()
}

#[test]
fn agent_output_streams_into_the_reply() {
    let mut s = Sim::new();
    let (agent, dir) = fake_agent(BUILT_A_CARD, "", 0, false);
    design(&mut s, &agent, "A card");
    assert!(s.app().ai_panel.running(), "the run starts on Design");
    assert!(s.app().bridge.bridge.is_some(), "live editing is turned on for the run");
    finish(&mut s);

    let r = last_reply(&s);
    assert_eq!(r.status, Status::Done, "{:?}", r.error);
    assert_eq!(r.model.as_deref(), Some("claude-test"));
    assert_eq!(r.text, "Built a card.");
    assert_eq!(r.steps.len(), 1);
    assert_eq!((r.steps[0].verb.as_str(), r.steps[0].detail.as_str(), r.steps[0].ok), ("Create", "frame · Card  320×200", Some(true)));
    assert!(matches!(&s.app().ai_panel.entries[0], Entry::Brief { text, .. } if text == "A card"));
    assert!(s.app().ai_panel.prompt.is_empty(), "the brief leaves the box once sent");

    // Headless, streaming, with desigma's MCP server only and its tools limited to desigma's plus reading.
    let args = args_of(&dir);
    for expected in ["-p", "--output-format stream-json", "--strict-mcp-config", "--mcp-config", "--tools Read", "--allowedTools mcp__desigma Read"] {
        assert!(args.contains(expected), "missing {expected:?} in {args}");
    }
    assert!(!args.contains("--resume"), "a first brief starts a new session: {args}");
}

#[test]
fn a_follow_up_resumes_the_agents_session() {
    let mut s = Sim::new();
    let (agent, dir) = fake_agent(BUILT_A_CARD, "", 0, false);
    design(&mut s, &agent, "A card");
    finish(&mut s);
    design(&mut s, &agent, "Make it dark");
    finish(&mut s);
    assert!(args_of(&dir).contains("--resume s-1"), "{}", args_of(&dir));
    assert_eq!(s.app().ai_panel.entries.len(), 4, "two briefs and two replies");
}

#[test]
fn a_failing_agent_reports_its_own_words() {
    let mut s = Sim::new();
    let (agent, _) = fake_agent("", "Not logged in. Run claude once to sign in.", 1, false);
    design(&mut s, &agent, "A card");
    finish(&mut s);
    let r = last_reply(&s);
    assert_eq!(r.status, Status::Failed);
    assert!(r.error.as_deref().is_some_and(|e| e.contains("Not logged in")), "{:?}", r.error);
}

#[test]
fn stop_ends_a_running_agent() {
    let mut s = Sim::new();
    let (agent, _) = fake_agent(BUILT_A_CARD, "", 0, true);
    design(&mut s, &agent, "A card");
    for _ in 0..3 {
        s.frame(vec![]);
    }
    assert!(s.app().ai_panel.running());
    let started = Instant::now();
    s.shell.app.ai_panel_stop();
    assert!(started.elapsed() < Duration::from_secs(10), "stopping does not wait for the agent");
    assert!(!s.app().ai_panel.running());
    let r = last_reply(&s);
    assert_eq!(r.status, Status::Stopped);
    assert!(r.steps.is_empty(), "nothing from the stopped agent arrives");
}

#[test]
fn nothing_runs_without_a_brief() {
    let mut s = Sim::new();
    let (agent, dir) = fake_agent(BUILT_A_CARD, "", 0, false);
    design(&mut s, &agent, "   ");
    assert!(!s.app().ai_panel.running());
    assert!(s.app().ai_panel.entries.is_empty());
    assert!(!dir.join("args.txt").exists(), "the agent was not started");
}

#[test]
fn the_brief_goes_out_with_the_guide_and_the_chosen_options() {
    let mut s = Sim::new();
    let (agent, dir) = fake_agent(BUILT_A_CARD, "", 0, false);
    s.shell.app.ai_panel.format = 1;
    s.shell.app.ai_panel.style = 3;
    design(&mut s, &agent, "A card");
    finish(&mut s);
    let args = args_of(&dir);
    assert!(args.contains("--append-system-prompt-file"), "the designer guide goes with the brief: {args}");
    let sent = std::fs::read_to_string(dir.join("stdin.txt")).unwrap_or_default();
    assert!(sent.contains("A card") && sent.contains("Format: Mobile app screen") && sent.contains("Style direction: Dark mode."), "{sent}");
    assert!(matches!(&s.app().ai_panel.entries[0], Entry::Brief { text, opts } if text == "A card" && opts.contains("Mobile screen")));
}
