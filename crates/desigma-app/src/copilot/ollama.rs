//! Local Ollama (`/api/chat`, `/api/tags`). Blocking; callers run it off the UI thread.
//!
//! Only loopback hosts are accepted, so a design is never sent off this computer.

use serde_json::{json, Value};
use std::io::Read;
use std::time::Duration;

const CHAT_TIMEOUT: Duration = Duration::from_secs(180);
const TAGS_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_BODY: u64 = 1 << 20;
/// Enough for the page snapshot and a few turns; a model's default window can be 256k, which spills a big model onto the CPU.
const NUM_CTX: u32 = 16384;

/// `http://127.0.0.1:11434` with no path, user, query or fragment.
pub fn normalize_host(input: &str) -> Result<String, String> {
    let raw = input.trim().trim_end_matches('/');
    let bad = "Host must be a local Ollama URL, such as http://127.0.0.1:11434";
    if raw.is_empty() {
        return Err(bad.into());
    }
    let url = url::Url::parse(raw).map_err(|_| bad.to_string())?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(bad.into());
    }
    if !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
        return Err(bad.into());
    }
    if url.path() != "/" && !url.path().is_empty() {
        return Err(bad.into());
    }
    let host = url.host_str().unwrap_or("");
    let local = host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost") || host == "[::1]" || host == "::1";
    if !local {
        return Err("Copilot only talks to Ollama on this computer.".into());
    }
    let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
    Ok(format!("{}://{host}{port}", url.scheme()))
}

/// One chat turn. `history` is `(role, text)` with role `user` or `assistant`.
pub fn chat(host: &str, model: &str, system: &str, history: &[(String, String)], user: &str) -> Result<String, String> {
    let host = normalize_host(host)?;
    let mut messages = vec![json!({"role": "system", "content": system})];
    for (role, text) in history {
        messages.push(json!({"role": role, "content": text}));
    }
    messages.push(json!({"role": "user", "content": user}));
    let body = json!({
        "model": model,
        "stream": false,
        "format": "json",
        "think": false,
        "messages": messages,
        "options": {"temperature": 0.2, "num_ctx": NUM_CTX}
    });
    let value = post(&host, "/api/chat", &body, CHAT_TIMEOUT)?;
    let text = value["message"]["content"].as_str().unwrap_or("").trim().to_string();
    if text.is_empty() {
        return Err("Ollama returned an empty answer.".into());
    }
    Ok(text)
}

/// Model names reported by `/api/tags`, in the order Ollama lists them.
pub fn models(host: &str) -> Result<Vec<String>, String> {
    let host = normalize_host(host)?;
    let value = get(&host, "/api/tags", TAGS_TIMEOUT)?;
    let mut names = Vec::new();
    if let Some(list) = value["models"].as_array() {
        for m in list {
            if let Some(name) = m["name"].as_str().filter(|s| !s.is_empty()) {
                names.push(name.to_string());
            }
        }
    }
    Ok(names)
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(3)).timeout(timeout).build()
}

fn post(host: &str, path: &str, body: &Value, timeout: Duration) -> Result<Value, String> {
    let response =
        agent(timeout).post(&format!("{host}{path}")).set("Content-Type", "application/json").send_string(&body.to_string()).map_err(|e| failure(host, e))?;
    read_json(response)
}

fn get(host: &str, path: &str, timeout: Duration) -> Result<Value, String> {
    let response = agent(timeout).get(&format!("{host}{path}")).call().map_err(|e| failure(host, e))?;
    read_json(response)
}

fn read_json(response: ureq::Response) -> Result<Value, String> {
    let mut text = String::new();
    response.into_reader().take(MAX_BODY + 1).read_to_string(&mut text).map_err(|e| format!("Ollama's answer could not be read ({e})"))?;
    if text.len() as u64 > MAX_BODY {
        return Err("Ollama's answer is too large.".into());
    }
    serde_json::from_str(&text).map_err(|_| "Ollama's answer is not JSON.".to_string())
}

fn failure(host: &str, err: ureq::Error) -> String {
    match err {
        ureq::Error::Status(code, response) => {
            let detail = read_json(response).ok().and_then(|v| v["error"].as_str().map(str::to_string)).filter(|m| !m.is_empty());
            match detail {
                Some(d) => format!("Ollama answered with error {code}: {}", d.chars().take(240).collect::<String>()),
                None => format!("Ollama answered with error {code}."),
            }
        }
        ureq::Error::Transport(_) => format!("Could not reach Ollama at {host}. Start it with ollama serve."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_hosts_are_accepted() {
        assert_eq!(normalize_host("http://127.0.0.1:11434/").unwrap(), "http://127.0.0.1:11434");
        assert_eq!(normalize_host("http://localhost:11434").unwrap(), "http://localhost:11434");
        assert_eq!(normalize_host("http://[::1]:11434").unwrap(), "http://[::1]:11434");
        assert!(normalize_host("http://192.168.1.5:11434").is_err());
        assert!(normalize_host("https://example.com").is_err());
        assert!(normalize_host("http://127.0.0.1:11434/api").is_err());
        assert!(normalize_host("").is_err());
    }
}
