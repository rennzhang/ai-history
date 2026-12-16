//! The CLI contract plus the Codex
//! rolled/compacted session model: a session's logical thread spans several
//! rollout files and the compaction history a file carries.

use assert_cmd::Command;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;
use tempfile::TempDir;

const SESSION_ID: &str = "01900001-0000-7000-8000-000000000001";
const COMPACTED_ROLLOUT: &str = "rollout-2026-10-09T14-30-03-01900001-0000-7000-8000-000000000001_01900002-0000-7000-8000-000000000002.jsonl";

fn test_tempdir() -> TempDir {
    // macOS exposes /var through /private/var; cwd uses the physical path.
    tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap()
}

fn ai_history(home: &Path) -> Command {
    let mut cmd = Command::cargo_bin("ai-history").unwrap();
    cmd.env("HOME", home).current_dir(home);
    for var in [
        "CLAUDE_CONFIG_DIR",
        "CODEX_HOME",
        "GEMINI_CLI_HOME",
        "COPILOT_HOME",
        "CURSOR_DATA_DIR",
        "GROK_HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "NO_COLOR",
        "AI_HISTORY_COLOR",
    ] {
        cmd.env_remove(var);
    }
    cmd
}

fn fixture_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// Write `lines` as a Codex rollout and return its path.
fn write_rollout(home: &Path, date: &str, file_name: &str, lines: &[Value]) -> PathBuf {
    let path = home.join(".codex/sessions").join(date).join(file_name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let body: String = lines
        .iter()
        .map(|line| format!("{}\n", line))
        .collect::<String>();
    fs::write(&path, body).unwrap();
    path
}

fn compacted_session(home: &Path) -> PathBuf {
    let path = home
        .join(".codex/sessions/2026/10/09")
        .join(COMPACTED_ROLLOUT);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::copy(fixture_path("codex_compacted.jsonl"), &path).unwrap();
    path
}

/// An omp session with two turns under a temporary HOME: the second provider
/// `smoke` reads (`~/.omp/agent/sessions/*/*.jsonl`).
fn omp_session(home: &Path) -> PathBuf {
    let path = home.join(".omp/agent/sessions/proj/2026-10-09T08-47-52-532Z_uuid.jsonl");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let lines = [
        json!({"type":"session","version":3,"id":"0a1b2c3d-4e5f-6789-abcd-ef0123456789",
               "timestamp":"2026-10-09T08:47:52.532Z","cwd":"/tmp/proj"}),
        json!({"type":"message","id":"m1","timestamp":"2026-10-09T08:49:15.943Z",
               "message":{"role":"user","content":[{"type":"text","text":"omp question one"}]}}),
        json!({"type":"message","id":"m2","timestamp":"2026-10-09T08:49:16.943Z",
               "message":{"role":"assistant","content":[{"type":"text","text":"omp answer one"}]}}),
        json!({"type":"message","id":"m3","timestamp":"2026-10-09T08:50:15.943Z",
               "message":{"role":"user","content":[{"type":"text","text":"omp question two"}]}}),
        json!({"type":"message","id":"m4","timestamp":"2026-10-09T08:50:16.943Z",
               "message":{"role":"assistant","content":[{"type":"text","text":"omp answer two"}]}}),
    ];
    let body: String = lines.iter().map(|line| format!("{line}\n")).collect();
    fs::write(&path, body).unwrap();
    path
}

fn json_lines(output: &[u8]) -> Vec<Value> {
    String::from_utf8(output.to_vec())
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn get_json(home: &Path, args: &[&str]) -> Vec<Value> {
    let out = ai_history(home)
        .arg("get")
        .args(args)
        .arg("--json")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    json_lines(&out)
}

fn stdout_json(output: &[u8]) -> Value {
    serde_json::from_str(String::from_utf8(output.to_vec()).unwrap().trim())
        .expect("stdout must be a single JSON object")
}

/// A Codex `session_meta` line; `history_base` is added when given.
fn session_meta_line(history_base: Value) -> Value {
    let mut payload = json!({
        "id": SESSION_ID,
        "session_id": SESSION_ID,
        "cwd": "/tmp/proj",
        "history_mode": "paginated",
    });
    if !history_base.is_null() {
        payload["history_base"] = history_base;
    }
    json!({"type": "session_meta", "payload": payload})
}

/// A Codex `response_item` message line.
fn message_line(id: &str, role: &str, text: &str) -> Value {
    let part = if role == "user" {
        "input_text"
    } else {
        "output_text"
    };
    json!({"type": "response_item", "payload": {
        "type": "message",
        "id": id,
        "role": role,
        "content": [{"type": part, "text": text}],
    }})
}

/// A Codex `compacted` line whose replacement history holds `entries` as
/// user prompts, in order.
fn compacted_line(entries: &[(&str, &str)]) -> Value {
    let replacement_history: Vec<Value> = entries
        .iter()
        .map(|(id, text)| {
            json!({"type": "message", "id": id, "role": "user",
                   "content": [{"type": "input_text", "text": text}]})
        })
        .collect();
    json!({"type": "compacted", "payload": {"message": "", "replacement_history": replacement_history}})
}

/// A rolled (no-compaction) session: the root writes
/// `root question` / `root answer` / `shared tail question`, and the child took
/// over at the byte offset just past `root answer`, so it re-emits the shared
/// tail. Returns `(root_path, child_path)`; the child is the merged thread.
fn rolled_chain(home: &Path) -> (PathBuf, PathBuf) {
    let root_name = format!("rollout-2026-01-01T10-00-00-{SESSION_ID}.jsonl");
    let child_seg = "01900002-0000-7000-8000-000000000002";
    let child_name = format!("rollout-2026-02-02T10-00-00-{SESSION_ID}_{child_seg}.jsonl");

    let root_lines = vec![
        session_meta_line(Value::Null),
        message_line("root-1", "user", "root question"),
        message_line("root-2", "assistant", "root answer"),
    ];
    let root = write_rollout(home, "2026/01/01", &root_name, &root_lines);
    let cut = fs::read_to_string(&root).unwrap().len();
    let root = {
        let mut lines = root_lines.clone();
        lines.push(message_line("root-3", "user", "shared tail question"));
        write_rollout(home, "2026/01/01", &root_name, &lines)
    };

    let child = write_rollout(
        home,
        "2026/02/02",
        &child_name,
        &[
            session_meta_line(json!({
                "thread_id": SESSION_ID,
                "end_ordinal_exclusive": 3,
                "end_byte_offset": cut,
            })),
            message_line("child-1", "user", "shared tail question"),
            message_line("child-2", "assistant", "shared tail answer"),
        ],
    );
    (root, child)
}

// ─── Presentation: turns, outline, truncation, budget ───────────────

/// A Codex `response_item` message line that carries a timestamp, like a real
/// rollout does (the trimmed fixtures drop them).
fn timestamped_message_line(id: &str, role: &str, text: &str, ts: &str) -> Value {
    let mut line = message_line(id, role, text);
    line["timestamp"] = json!(ts);
    line
}

/// `prefix` padded with `x` to exactly `total` characters.
fn padded(prefix: &str, total: usize) -> String {
    let mut text = prefix.to_string();
    while text.chars().count() < total {
        text.push('x');
    }
    text.chars().take(total).collect()
}

/// A session of `turns` turns at `home`, each turn one user prompt plus a
/// leaving `assistants` replies (`body_chars` characters each). Returns the
/// path of the newest rollout file.
fn session_with_turns(home: &Path, turns: usize, assistants: usize, body_chars: usize) -> PathBuf {
    let name = format!("rollout-2026-03-03T10-00-00-{SESSION_ID}.jsonl");
    let mut lines = vec![session_meta_line(Value::Null)];
    for turn in 1..=turns {
        lines.push(timestamped_message_line(
            &format!("u{turn}"),
            "user",
            &format!("question {turn}"),
            &format!("2026-03-03T0{}:00:00.000Z", turn % 9),
        ));
        for reply in 1..=assistants {
            lines.push(timestamped_message_line(
                &format!("a{turn}-{reply}"),
                "assistant",
                &padded(&format!("reply {turn}.{reply} "), body_chars),
                &format!("2026-03-03T0{}:1{reply}:00.000Z", turn % 9),
            ));
        }
    }
    write_rollout(home, "2026/03/03", &name, &lines)
}

#[path = "spec/budget.rs"]
mod budget;
#[path = "spec/commands.rs"]
mod commands;
#[path = "spec/filters.rs"]
mod filters;
#[path = "spec/history.rs"]
mod history;
#[path = "spec/transcript.rs"]
mod transcript;
#[path = "spec/windows.rs"]
mod windows;
