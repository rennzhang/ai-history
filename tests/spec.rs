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
const COMPACTED_ROLLOUT: &str =
    "rollout-2026-10-09T14-30-03-01900001-0000-7000-8000-000000000001_01900002-0000-7000-8000-000000000002.jsonl";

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
    let path = home.join(".codex/sessions/2026/10/09").join(COMPACTED_ROLLOUT);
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

// ─── Codex compaction history ───────────────────────────────────────

/// The records of a rollout are the conversation. A `compacted` record only
/// stands in for the prompts of a rollout file that is missing: this
/// fixture's `history_base` names a file that is not on disk, so its
/// replacement history supplies the prompts that file held, in front of the
/// records this file still has — including the one from before the
/// compaction.
#[test]
fn compaction_history_fills_in_prompts_of_a_missing_ancestor() {
    let tmp = test_tempdir();
    let path = compacted_session(tmp.path());
    let path = path.to_str().unwrap();

    let messages = get_json(tmp.path(), &[path]);
    let texts: Vec<(&str, &str)> = messages
        .iter()
        .map(|m| {
            (
                m["role"].as_str().unwrap(),
                m["text"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        texts,
        vec![
            ("user", "[https://example.org/reading-demo]"),
            ("user", "请检查阅读器布局。\n标题需要换行。"),
            ("user", "缩小窗口后书签按钮还在吗？"),
            ("user", "PRE-COMPACTION-RECORD kept from the rollout file"),
            ("assistant", "TAIL assistant 1"),
            ("assistant", "TAIL assistant 2"),
        ],
        "the missing ancestor's prompts, then this file's records in order"
    );

    // The developer notice, the image part and the encrypted compaction
    // entry of the base are not message bodies.
    let body = String::from_utf8(
        ai_history(tmp.path())
            .args(["get", path])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    for absent in [
        "image_resize_notice",
        "ENCRYPTEDBLOB",
        "not a response item",
    ] {
        assert!(!body.contains(absent), "{absent} must not be a message");
    }

    // `turns` counts the merged user turns: three from the missing ancestor
    // and the one prompt this file holds itself.
    let turns = ai_history(tmp.path())
        .args(["get", path, "-o", "turns,id", "--tsv"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert_eq!(
        String::from_utf8(turns).unwrap().trim(),
        format!("4\t{SESSION_ID}")
    );
}

/// A rollout file keeps the records that came before its compaction, so an
/// intact chain is the conversation: those records — including the assistant
/// replies — are part of the session, and nothing is taken from the snapshot
/// on top of them.
#[test]
fn an_intact_chain_keeps_the_records_before_a_compaction() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let child_seg = "01900002-0000-7000-8000-000000000002";
    let root_name = format!("rollout-2026-01-01T10-00-00-{SESSION_ID}.jsonl");
    let child_name = format!("rollout-2026-02-02T10-00-00-{SESSION_ID}_{child_seg}.jsonl");

    let root_lines = vec![
        session_meta_line(Value::Null),
        message_line("root-1", "user", "root question"),
        message_line("root-2", "assistant", "root answer"),
    ];
    let root = write_rollout(home, "2026/01/01", &root_name, &root_lines);
    let cut = fs::read_to_string(&root).unwrap().len();
    let child = write_rollout(
        home,
        "2026/02/02",
        &child_name,
        &[
            session_meta_line(json!({"thread_id": SESSION_ID, "end_byte_offset": cut})),
            message_line("pre-1", "user", "pre question"),
            message_line("pre-2", "assistant", "pre answer"),
            compacted_line(&[
                ("pre-1", "pre question"),
                ("snap-1", "prompt only the snapshot has"),
            ]),
            message_line("post-1", "user", "post question"),
            message_line("post-2", "assistant", "post answer"),
        ],
    );

    let texts: Vec<(String, String)> = get_json(home, &[child.to_str().unwrap()])
        .into_iter()
        .map(|m| {
            (
                m["role"].as_str().unwrap().to_string(),
                m["text"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        texts,
        vec![
            ("user".to_string(), "root question".to_string()),
            ("assistant".to_string(), "root answer".to_string()),
            ("user".to_string(), "pre question".to_string()),
            ("assistant".to_string(), "pre answer".to_string()),
            ("user".to_string(), "post question".to_string()),
            ("assistant".to_string(), "post answer".to_string()),
        ],
        "the chain's own records, the pre-compaction ones included"
    );

    // The snapshot is not a second source for an intact chain: search does
    // not find what only it holds, and `turns` counts the three user
    // messages of the chain.
    let found = String::from_utf8(
        ai_history(home)
            .args(["search", "prompt only the snapshot has", "-a", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    assert!(found.trim().is_empty(), "snapshot-only text is not part of the thread: {found}");
    let turns = ai_history(home)
        .args(["get", child.to_str().unwrap(), "-o", "turns", "--tsv"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert_eq!(String::from_utf8(turns).unwrap().trim(), "3");
}

/// A snapshot stands in only for what the chain no longer holds: a prompt
/// the records still carry under the same id is not repeated, while a prompt
/// only the snapshot has is added in front of the records that remain.
#[test]
fn compaction_fallback_skips_prompts_the_records_still_hold() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let name = format!("rollout-2026-03-03T10-00-00-{SESSION_ID}_01900003-0000-7000-8000-000000000003.jsonl");
    let path = write_rollout(
        home,
        "2026/03/03",
        &name,
        &[
            session_meta_line(json!({
                "thread_id": "00000000-0000-0000-0000-000000000000",
                "end_byte_offset": 4096,
            })),
            message_line("kept-1", "user", "prompt the file keeps"),
            compacted_line(&[
                ("kept-1", "prompt the file keeps"),
                ("kept-1", "the snapshot rewrote this prompt"),
                ("snap-1", "prompt only the snapshot has"),
            ]),
            message_line("after-1", "assistant", "after the compaction"),
        ],
    );

    let texts: Vec<(String, String)> = get_json(home, &[path.to_str().unwrap()])
        .into_iter()
        .map(|m| {
            (
                m["role"].as_str().unwrap().to_string(),
                m["text"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        texts,
        vec![
            ("user".to_string(), "prompt only the snapshot has".to_string()),
            ("user".to_string(), "prompt the file keeps".to_string()),
            ("assistant".to_string(), "after the compaction".to_string()),
        ],
        "the prompt the file no longer has, then the records it holds"
    );
    let turns = ai_history(home)
        .args(["get", path.to_str().unwrap(), "-o", "turns", "--tsv"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert_eq!(String::from_utf8(turns).unwrap().trim(), "2");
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
    let part = if role == "user" { "input_text" } else { "output_text" };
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

/// Without a compaction, a rolled session is the concatenation of its
/// rollout files (oldest first), each truncated where the next file says it
/// took over — the child re-emits that tail, so reading it twice would
/// duplicate messages.
#[test]
fn history_base_chain_concatenates_rolled_files_without_duplicates() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let (root, child) = rolled_chain(home);

    let texts = |messages: Vec<Value>| -> Vec<(String, String)> {
        messages
            .into_iter()
            .map(|m| {
                (
                    m["role"].as_str().unwrap().to_string(),
                    m["text"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    };

    assert_eq!(
        texts(get_json(home, &[child.to_str().unwrap()])),
        vec![
            ("user".to_string(), "root question".to_string()),
            ("assistant".to_string(), "root answer".to_string()),
            ("user".to_string(), "shared tail question".to_string()),
            ("assistant".to_string(), "shared tail answer".to_string()),
        ],
        "the chain, with the re-emitted tail read once"
    );

    // The root file on its own is the thread up to that file.
    assert_eq!(
        texts(get_json(home, &[root.to_str().unwrap()])),
        vec![
            ("user".to_string(), "root question".to_string()),
            ("assistant".to_string(), "root answer".to_string()),
            ("user".to_string(), "shared tail question".to_string()),
        ]
    );

    // `log` keeps one row per session id and reports the merged turn count.
    let rows = ai_history(home)
        .args(["list", "-a", "-o", "id,path,turns", "--tsv"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let rows = String::from_utf8(rows).unwrap();
    let row = rows
        .lines()
        .find(|line| line.contains(SESSION_ID))
        .expect("the session is listed");
    let columns: Vec<&str> = row.split('\t').collect();
    assert_eq!(columns.len(), 3);
    assert_eq!(columns[2], "2", "root + shared tail user turns");
    assert!(
        columns[1].ends_with(child.file_name().unwrap().to_str().unwrap()),
        "the row points at the newest file: {row}"
    );
}

// ─── --head / --tail ────────────────────────────────────────────────

#[test]
fn head_and_tail_select_message_windows() {
    let tmp = test_tempdir();
    let path = compacted_session(tmp.path());
    let path = path.to_str().unwrap();
    let all = get_json(tmp.path(), &[path]);
    assert_eq!(all.len(), 6);

    let head: Vec<String> = get_json(tmp.path(), &[path, "--head", "2"])
        .iter()
        .map(|m| m["text"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        head,
        vec![
            "[https://example.org/reading-demo]".to_string(),
            "请检查阅读器布局。\n标题需要换行。".to_string(),
        ]
    );

    let tail: Vec<String> = get_json(tmp.path(), &[path, "--tail", "2"])
        .iter()
        .map(|m| m["text"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        tail,
        vec![
            "TAIL assistant 1".to_string(),
            "TAIL assistant 2".to_string(),
        ]
    );

    // 0 and an oversized window mean every message, as before --tail existed.
    assert_eq!(get_json(tmp.path(), &[path, "--tail", "0"]).len(), all.len());
    assert_eq!(get_json(tmp.path(), &[path, "--head", "0"]).len(), all.len());
    assert_eq!(get_json(tmp.path(), &[path, "--tail", "99"]).len(), all.len());

    // Markdown honours the window too.
    let md = ai_history(tmp.path())
        .args(["get", path, "--tail", "2", "--md"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let md = String::from_utf8(md).unwrap();
    assert_eq!(md.matches("### 轮").count(), 1);
    assert_eq!(md.matches("**Assistant**").count(), 2);
    assert_eq!(md.matches("**User**").count(), 0);

    // Both windows at once is a parameter error, not a silent choice.
    let assert = ai_history(tmp.path())
        .args(["get", path, "--head", "2", "--tail", "2"])
        .assert()
        .failure()
        .code(2);
    let envelope = stdout_json(&assert.get_output().stdout);
    assert_eq!(envelope["ok"], json!(false));
    assert_eq!(envelope["error"]["type"], json!("param_error"));
    assert!(
        envelope["error"]["message"]
            .as_str()
            .unwrap()
            .contains("--tail"),
        "{envelope}"
    );
}

// ─── --turns ───────────────────────────────────────────────────────

/// A turn starts at a user message and runs to the message before the next
/// user message, so `--turns N` must print exactly the suffix of the merged
/// history that starts at the Nth-from-last user message (every message when
/// there are fewer than N user messages, and `--turns 0` = all).
fn assert_turns_windows_are_user_suffixes(home: &Path, path: &str) {
    let all = get_json(home, &[path]);
    let user_indices: Vec<usize> = all
        .iter()
        .enumerate()
        .filter(|(_, m)| m["role"] == json!("user"))
        .map(|(i, _)| i)
        .collect();
    assert!(!user_indices.is_empty(), "fixture needs user messages");

    for n in 0..=user_indices.len() + 1 {
        let window = get_json(home, &[path, "--turns", &n.to_string()]);
        if n == 0 || n > user_indices.len() {
            assert_eq!(window, all, "--turns {n} must print every message");
            continue;
        }
        let start = user_indices[user_indices.len() - n];
        assert_eq!(
            window.as_slice(),
            &all[start..],
            "--turns {n} must be the suffix starting at the Nth-from-last user message"
        );
        assert_eq!(
            window[0]["role"],
            json!("user"),
            "--turns {n} must start at a user message"
        );
        assert_eq!(
            window.iter().filter(|m| m["role"] == json!("user")).count(),
            n,
            "--turns {n} must hold exactly N user messages"
        );
    }
}

/// The prompts of the missing ancestor come first, then this file's records:
/// three snapshot prompts, the record the file holds from before the
/// compaction, and two trailing assistant replies. `--turns` counts over
/// that merged sequence.
#[test]
fn turns_window_spans_the_fallback_and_the_files_records() {
    let tmp = test_tempdir();
    let path = compacted_session(tmp.path());
    let path = path.to_str().unwrap();

    let all = get_json(tmp.path(), &[path]);
    assert_eq!(all.len(), 6);
    assert_turns_windows_are_user_suffixes(tmp.path(), path);

    // The last turn is the prompt this file holds itself plus both trailing
    // assistant replies.
    let last = get_json(tmp.path(), &[path, "--turns", "1"]);
    assert_eq!(last.len(), 3);
    assert_eq!(last[0], all[3], "the turn starts at the file's own prompt");
    assert_eq!(last[0]["role"], json!("user"));
    assert_eq!(last[1]["text"], json!("TAIL assistant 1"));
    assert_eq!(last[2]["text"], json!("TAIL assistant 2"));

    // Two turns start at the third prompt of the snapshot.
    let two = get_json(tmp.path(), &[path, "--turns", "2"]);
    assert_eq!(two.as_slice(), &all[2..]);

    // Markdown honours the window too.
    let md = ai_history(tmp.path())
        .args(["get", path, "--turns", "1", "--md"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let md = String::from_utf8(md).unwrap();
    assert_eq!(md.matches("### 轮").count(), 1);
    assert_eq!(md.matches("**User**").count(), 1);
    assert_eq!(md.matches("**Assistant**").count(), 2);
}

/// A rolled session without a compaction is a chain of rollout files; `--turns`
/// must count over the concatenated chain (the child re-emits the shared tail
/// only once).
#[test]
fn turns_window_spans_a_rolled_chain_without_compaction() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let (root, child) = rolled_chain(home);

    let all = get_json(home, &[child.to_str().unwrap()]);
    assert_eq!(
        all.iter().map(|m| m["text"].clone()).collect::<Vec<_>>(),
        vec![
            json!("root question"),
            json!("root answer"),
            json!("shared tail question"),
            json!("shared tail answer"),
        ]
    );
    assert_turns_windows_are_user_suffixes(home, child.to_str().unwrap());

    // Two turns over the chain: both user messages, from the root file.
    assert_eq!(
        get_json(home, &[child.to_str().unwrap(), "--turns", "2"]).len(),
        4
    );
    let last = get_json(home, &[child.to_str().unwrap(), "--turns", "1"]);
    assert_eq!(last.len(), 2);
    assert_eq!(last[0]["text"], json!("shared tail question"));
    assert_eq!(last[1]["text"], json!("shared tail answer"));

    // The root file alone is a shorter thread with the same boundary rule:
    // its last turn is the shared tail question, with no reply after it.
    let root_last = get_json(home, &[root.to_str().unwrap(), "--turns", "1"]);
    assert_eq!(root_last.len(), 1);
    assert_eq!(root_last[0]["text"], json!("shared tail question"));
    assert_eq!(get_json(home, &[root.to_str().unwrap(), "--turns", "9"]).len(), 3);
}

// ─── Windowed reads ─────────────────────────────────────────────────

/// A windowed read fills its window from the end of the session, so the
/// files before the newest one are not parsed at all: `--tail` / `--turns`
/// on a long rolled session costs about as much as its newest file.
#[test]
fn windowed_reads_do_not_parse_the_earlier_rollout_files() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let child_seg = "01900002-0000-7000-8000-000000000002";
    let root_name = format!("rollout-2026-01-01T10-00-00-{SESSION_ID}.jsonl");
    let child_name = format!("rollout-2026-02-02T10-00-00-{SESSION_ID}_{child_seg}.jsonl");

    // The root file holds most of the session: reading it all is
    // unmistakably slower than the handful of records a window needs.
    let mut root_lines = vec![session_meta_line(Value::Null)];
    for n in 0..80_000 {
        root_lines.push(message_line(&format!("fill-{n}"), "user", "filler prompt"));
    }
    let root = write_rollout(home, "2026/01/01", &root_name, &root_lines);
    let cut = fs::read_to_string(&root).unwrap().len();
    let child = write_rollout(
        home,
        "2026/02/02",
        &child_name,
        &[
            session_meta_line(json!({"thread_id": SESSION_ID, "end_byte_offset": cut})),
            message_line("child-1", "user", "child question"),
            message_line("child-2", "assistant", "child answer"),
            message_line("child-3", "assistant", "child answer 2"),
        ],
    );
    let child = child.to_str().unwrap();

    // A window-less read would page to the last 20 turns (stdout is a pipe),
    // so the full merged session is asked for explicitly.
    let all = get_json(home, &[child, "--turns", "0"]);
    assert_eq!(all.len(), 80_003);
    assert_eq!(
        get_json(home, &[child, "--tail", "3"]).as_slice(),
        &all[all.len() - 3..],
        "--tail must be the end of the merged session"
    );
    assert_eq!(get_json(home, &[child, "--turns", "1"]).len(), 3);
    assert_eq!(get_json(home, &[child, "--head", "1"]).len(), 1);

    let run = |args: &[&str]| {
        let started = Instant::now();
        ai_history(home)
            .arg("get")
            .arg(child)
            .args(args)
            .assert()
            .success();
        started.elapsed()
    };
    let window = run(&["--tail", "3", "--json"]);
    let whole = run(&["--turns", "0", "--json"]);
    assert!(
        window * 3 < whole,
        "--tail {window:?} must not pay for the whole session ({whole:?})"
    );
}

/// A `get` without any window flag and with stdout not a terminal shows the
/// last 20 turns and says so on stderr, so a pipe never receives a whole
/// transcript by accident. `--turns 0` and `--full` still mean everything,
/// `--budget` replaces the implicit window with its own cap, and any window
/// flag replaces it outright.
#[test]
fn a_get_without_a_window_shows_the_last_turns_and_says_so() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let name = format!("rollout-2026-04-04T10-00-00-{SESSION_ID}.jsonl");
    let mut lines = vec![session_meta_line(Value::Null)];
    for turn in 0..25 {
        lines.push(message_line(
            &format!("u-{turn}"),
            "user",
            &format!("question {turn}"),
        ));
        lines.push(message_line(
            &format!("a-{turn}"),
            "assistant",
            &format!("answer {turn}"),
        ));
    }
    let path = write_rollout(home, "2026/04/04", &name, &lines);
    let path = path.to_str().unwrap();

    // The implicit newest session and an explicit one behave the same way:
    // the window depends on stdout, not on how the session was named.
    for args in [
        vec!["get", "-a", "--json"],
        vec!["get", path, "--json"],
        vec!["get", path, "--md"],
    ] {
        let output = ai_history(home)
            .args(&args)
            .assert()
            .success()
            .get_output()
            .clone();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains("last 20 turns"), "{args:?}: {stderr}");
        assert!(stderr.contains("--turns 0"), "{args:?}: {stderr}");
        if args.contains(&"--json") {
            let window = json_lines(&output.stdout);
            assert_eq!(window.len(), 40, "{args:?}: 20 turns");
            assert_eq!(window[0]["text"], json!("question 5"), "{args:?}");
        } else {
            let md = String::from_utf8(output.stdout).unwrap();
            assert!(md.starts_with("[ai-history] "), "{args:?}");
            assert!(md.contains("轮 6–25/25"), "{md}");
        }
    }

    for (args, expected) in [
        (vec!["get", "-a", "--turns", "0", "--json"], 50),
        (vec!["get", "-a", "--head", "5", "--json"], 5),
        (vec!["get", "-a", "--tail", "2", "--json"], 2),
        (vec!["get", "-a", "--from-turn", "24", "--json"], 4),
        (vec!["get", "-a", "--full", "--json"], 50),
        (vec!["get", "-a", "--budget", "1000000", "--json"], 50),
    ] {
        let output = ai_history(home)
            .args(&args)
            .assert()
            .success()
            .get_output()
            .clone();
        assert_eq!(
            String::from_utf8(output.stderr).unwrap().trim(),
            "",
            "{args:?} must not print a window notice"
        );
        assert_eq!(json_lines(&output.stdout).len(), expected, "{args:?}");
    }
}

/// `--turns` is exclusive with `--head` / `--tail` (clap) and with `-o`
/// metadata mode (checked at dispatch), all as `param_error` + exit 2.
#[test]
fn turns_conflicts_with_head_tail_and_metadata_output() {
    let tmp = test_tempdir();
    let path = compacted_session(tmp.path());
    let path = path.to_str().unwrap();

    for args in [
        vec!["--turns", "1", "--tail", "1"],
        vec!["--turns", "1", "--head", "1"],
        vec!["--turns", "1", "-o", "id"],
    ] {
        let assert = ai_history(tmp.path())
            .arg("get")
            .arg(path)
            .args(&args)
            .assert()
            .failure()
            .code(2);
        let envelope = stdout_json(&assert.get_output().stdout);
        assert_eq!(envelope["ok"], json!(false), "{args:?}");
        assert_eq!(envelope["error"]["type"], json!("param_error"), "{args:?}");
        assert!(
            envelope["error"]["message"]
                .as_str()
                .unwrap()
                .contains("--turns"),
            "{args:?} must name --turns: {envelope}"
        );
    }
}

// ─── --format alias ─────────────────────────────────────────────────

#[test]
fn format_alias_matches_legacy_flags_and_rejects_impossible_values() {
    let tmp = test_tempdir();
    let path = compacted_session(tmp.path());
    let path = path.to_str().unwrap();

    for (alias, legacy) in [
        (vec!["list", "-a", "--format", "json"], vec!["list", "-a", "--json"]),
        (vec!["list", "-a", "--format", "tsv"], vec!["list", "-a", "--tsv"]),
        (
            vec!["get", path, "--format", "json"],
            vec!["get", path, "--json"],
        ),
        (
            vec!["get", path, "--format", "md"],
            vec!["get", path, "--md"],
        ),
        (
            vec!["get", path, "--format", "pretty"],
            vec!["get", path, "--pretty"],
        ),
    ] {
        let with_alias = ai_history(tmp.path())
            .args(&alias)
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let with_flag = ai_history(tmp.path())
            .args(&legacy)
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        assert_eq!(
            String::from_utf8(with_alias).unwrap(),
            String::from_utf8(with_flag).unwrap(),
            "{alias:?} must match {legacy:?}"
        );
    }

    // A piped `list` keeps TSV, but an explicit `--format pretty` forces the
    // git-log blocks (the TTY check must not override the flag).
    let piped = ai_history(tmp.path())
        .args(["list", "-a", "--format", "tsv"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let piped = String::from_utf8(piped).unwrap();
    assert!(piped.contains('\t'), "{piped:?}");
    let pretty = ai_history(tmp.path())
        .args(["list", "-a", "--format", "pretty"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let pretty = String::from_utf8(pretty).unwrap();
    assert!(pretty.contains("Agent:    codex"), "{pretty:?}");
    assert!(!pretty.contains('\t'), "must not be TSV: {pretty:?}");

    // `table` is not a `get` output: the error names the values that are.
    let assert = ai_history(tmp.path())
        .args(["get", path, "--format", "table"])
        .assert()
        .failure()
        .code(2);
    let envelope = stdout_json(&assert.get_output().stdout);
    assert_eq!(envelope["error"]["type"], json!("param_error"));
    assert_eq!(
        envelope["error"]["message"],
        json!("`get --format table` is not supported; valid values: json, tsv, md, pretty")
    );

    // An unknown value lists the legal ones (clap rejects it before dispatch).
    let assert = ai_history(tmp.path())
        .args(["list", "--format", "csv"])
        .assert()
        .failure()
        .code(2);
    let envelope = stdout_json(&assert.get_output().stdout);
    assert_eq!(envelope["error"]["type"], json!("param_error"));
    let message = envelope["error"]["message"].as_str().unwrap();
    assert!(message.contains("possible values: json, table, tsv, ltsv, md, pretty"), "{message}");
}

#[test]
fn smoke_skips_recent_single_turn_runs_without_accepting_them() {
    let tmp = test_tempdir();
    compacted_session(tmp.path());
    let older = omp_session(tmp.path());
    fs::File::open(&older).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
    let one_turn = fs::read_to_string(&older).unwrap().lines().take(3).collect::<Vec<_>>().join("\n");
    for index in 0..12 {
        fs::write(older.with_file_name(format!("single-{index}.jsonl")), &one_turn).unwrap();
    }
    let result = ai_history(tmp.path()).args(["smoke", "--json"]).assert().success();
    let report = stdout_json(&result.get_output().stdout);
    assert_eq!(report["sample"]["omp"]["turns"], json!(2));
    fs::remove_file(older).unwrap();
    ai_history(tmp.path()).args(["smoke", "--json"]).assert().code(1);
}

/// Both reports are JSON on stdout with `ok` first. `doctor` describes the
/// roots it found with file and session counts; `smoke` reads one fixed
/// sample per provider — a Codex chain and an omp session — and really counts
/// their turns, so an empty transcript can never pass as a healthy probe.
#[test]
fn doctor_and_smoke_report_the_json_contract() {
    let tmp = test_tempdir();
    compacted_session(tmp.path());
    omp_session(tmp.path());

    let doctor = ai_history(tmp.path())
        .args(["doctor", "--format", "json"])
        .assert()
        .success();
    let report = stdout_json(&doctor.get_output().stdout);
    assert_eq!(report["ok"], json!(true));
    assert_eq!(report["domain"], json!("ai-history"));
    assert_eq!(report["version"], json!(env!("CARGO_PKG_VERSION")));
    assert!(report["binary"].as_str().unwrap().ends_with("ai-history"));
    let roots = report["session_roots"].as_array().unwrap();
    let codex = roots
        .iter()
        .find(|root| root["agent"] == json!("codex"))
        .expect("the codex root is reported");
    assert_eq!(codex["files"], json!(1));
    assert_eq!(codex["sessions"], json!(1));
    assert!(
        codex["path"].as_str().unwrap().ends_with(".codex/sessions"),
        "{codex}"
    );
    for root in roots {
        for key in ["agent", "path", "files", "sessions"] {
            assert!(root.get(key).is_some(), "root lacks {key}: {root}");
        }
    }
    let checks = report["checks"].as_array().unwrap();
    assert!(checks.iter().any(|check| check["name"] == json!("session files")));
    for check in checks {
        for key in ["name", "ok", "detail"] {
            assert!(check.get(key).is_some(), "check lacks {key}: {check}");
        }
    }

    let smoke = ai_history(tmp.path())
        .args(["smoke", "--format", "json"])
        .assert()
        .success();
    let report = stdout_json(&smoke.get_output().stdout);
    assert_eq!(report["ok"], json!(true));
    // The Codex sample is the chained session: its four prompts only exist
    // when the compacted history is merged into the rollout's own records.
    let codex = &report["sample"]["codex"];
    assert_eq!(codex["agent"], json!("codex"));
    assert_eq!(codex["id"], json!(SESSION_ID));
    assert_eq!(codex["turns"], json!(4));
    assert_eq!(codex["messages"], json!(6));
    assert!(codex["path"].as_str().unwrap().contains(SESSION_ID));
    let omp = &report["sample"]["omp"];
    assert_eq!(omp["agent"], json!("omp"));
    assert_eq!(omp["id"], json!("0a1b2c3d-4e5f-6789-abcd-ef0123456789"));
    assert_eq!(omp["turns"], json!(2));
    assert_eq!(omp["messages"], json!(4));
    let checks = report["checks"].as_array().unwrap();
    assert!(checks.iter().any(|check| check["name"] == json!("list sessions")));
    assert!(checks.iter().any(|check| check["name"] == json!("read codex session")));
    assert!(checks.iter().any(|check| check["name"] == json!("read omp session")));
    assert!(checks.iter().all(|check| check["ok"] == json!(true)));

    // Only `json` is available: another value is a parameter error naming it.
    let assert = ai_history(tmp.path())
        .args(["doctor", "--format", "table"])
        .assert()
        .failure()
        .code(2);
    let envelope = stdout_json(&assert.get_output().stdout);
    assert_eq!(envelope["error"]["type"], json!("param_error"));
    assert!(
        envelope["error"]["message"]
            .as_str()
            .unwrap()
            .contains("[possible values: json]"),
        "{envelope}"
    );

    // An empty home cannot be healthy: doctor reports an error envelope.
    let empty = test_tempdir();
    let assert = ai_history(empty.path())
        .args(["doctor", "--format", "json"])
        .assert()
        .failure()
        .code(1);
    let envelope = stdout_json(&assert.get_output().stdout);
    assert_eq!(envelope["ok"], json!(false));
    assert_eq!(envelope["error"]["type"], json!("unavailable"));
    assert!(!envelope["error"]["suggestion"].as_str().unwrap().is_empty());
}

// ─── Machine-mode failures ──────────────────────────────────────────

/// stdout always parses as JSON in machine mode, and the exit code follows
/// `error.type`.
#[test]
fn failures_keep_stdout_json_and_use_the_contract_exit_codes() {
    let tmp = test_tempdir();
    let path = compacted_session(tmp.path());
    let path = path.to_str().unwrap();

    // param_error → 2 (a clap-level conflict) …
    let assert = ai_history(tmp.path())
        .args(["get", path, "--head", "1", "--tail", "1"])
        .assert()
        .failure()
        .code(2);
    let envelope = stdout_json(&assert.get_output().stdout);
    assert_eq!(envelope["ok"], json!(false));
    assert_eq!(envelope["error"]["type"], json!("param_error"));
    assert_eq!(envelope["error"]["retryable"], json!(false));

    // … a command-level parameter error …
    let assert = ai_history(tmp.path())
        .args(["get", path, "--format", "table"])
        .assert()
        .failure()
        .code(2);
    assert_eq!(
        stdout_json(&assert.get_output().stdout)["error"]["type"],
        json!("param_error")
    );

    // … and an unknown argument.
    let assert = ai_history(tmp.path())
        .args(["get", path, "--nope"])
        .assert()
        .failure()
        .code(2);
    assert_eq!(
        stdout_json(&assert.get_output().stdout)["error"]["type"],
        json!("param_error")
    );

    // not_found → 3, with a suggestion that says what to do next.
    let assert = ai_history(tmp.path())
        .args(["get", "00000000-0000-0000-0000-000000000000"])
        .assert()
        .failure()
        .code(3);
    let envelope = stdout_json(&assert.get_output().stdout);
    assert_eq!(envelope["ok"], json!(false));
    assert_eq!(envelope["error"]["type"], json!("not_found"));
    assert_eq!(envelope["error"]["retryable"], json!(true));
    assert!(
        envelope["error"]["suggestion"]
            .as_str()
            .unwrap()
            .contains("ai-history list")
    );

    // `--json` and `--format json` both keep stdout machine-readable.
    let assert = ai_history(tmp.path())
        .args(["get", "00000000-0000-0000-0000-000000000000", "--json"])
        .assert()
        .failure()
        .code(3);
    assert_eq!(
        stdout_json(&assert.get_output().stdout)["error"]["type"],
        json!("not_found")
    );
    let assert = ai_history(tmp.path())
        .args(["get", "00000000-0000-0000-0000-000000000000", "--format", "json"])
        .assert()
        .failure()
        .code(3);
    assert_eq!(
        stdout_json(&assert.get_output().stdout)["error"]["type"],
        json!("not_found")
    );
}

/// `--help` stays on stdout with code 0 even though every other failure in
/// machine mode writes an envelope there.
#[test]
fn help_is_not_an_error() {
    let tmp = test_tempdir();
    for args in [vec!["--help"], vec!["get", "--help"], vec!["doctor", "--help"]] {
        let output = ai_history(tmp.path())
            .args(&args)
            .assert()
            .success()
            .get_output()
            .clone();
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.contains("Usage:"), "{args:?} must print usage");
        assert!(
            stdout.contains("ai-history "),
            "{args:?} must name the binary"
        );
        assert!(
            serde_json::from_str::<Value>(&stdout).is_err(),
            "{args:?} must print prose, not a JSON envelope"
        );
        assert!(
            stdout.lines().count() <= 62,
            "{args:?} help is {} lines, over the 62-line budget",
            stdout.lines().count()
        );
        assert!(
            stdout.matches("  ai-history ").count() >= 2,
            "{args:?} must show usage examples"
        );
    }
}

// ─── Merged history is searchable ───────────────────────────────────

/// `search`, `list -q` and `get --at` share the merged record stream: the
/// prompts of the missing ancestor are found, and so is the record this file
/// holds from before its compaction.
#[test]
fn merged_history_is_searchable_and_openable() {
    let tmp = test_tempdir();
    let path = compacted_session(tmp.path());
    let path = path.to_str().unwrap();

    let hits = json_lines(
        &ai_history(tmp.path())
            .args(["search", "reading-demo", "-a", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    assert_eq!(hits.len(), 1, "one occurrence in the missing ancestor's prompts");
    assert_eq!(hits[0]["id"], json!(SESSION_ID));
    assert_eq!(hits[0]["kind"], json!("user"));
    assert_eq!(hits[0]["text_index"], json!(1));

    let listed = ai_history(tmp.path())
        .args(["list", "-a", "-q", "reading-demo", "-o", "id", "--tsv"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert_eq!(String::from_utf8(listed).unwrap().trim(), SESSION_ID);

    // The position search reported opens in the same stream.
    let position = hits[0]["position"].as_str().unwrap();
    let opened = json_lines(
        &ai_history(tmp.path())
            .args(["get", path, "--at", position, "-C", "1", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    let selected: Vec<&Value> = opened.iter().filter(|hit| hit["selected"] == json!(true)).collect();
    assert_eq!(selected.len(), 1, "{opened:?}");
    assert_eq!(selected[0]["kind"], json!("user"));
    assert_eq!(selected[0]["text"], hits[0]["snippet"]);

    // The record the file holds before the compaction is part of the stream
    // and opens the same way.
    let own = json_lines(
        &ai_history(tmp.path())
            .args(["search", "PRE-COMPACTION-RECORD", "-a", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    assert_eq!(own.len(), 1, "the file's own record is one occurrence");
    assert_eq!(own[0]["id"], json!(SESSION_ID));
    assert_eq!(own[0]["kind"], json!("user"));
    let position = own[0]["position"].as_str().unwrap();
    let opened = json_lines(
        &ai_history(tmp.path())
            .args(["get", path, "--at", position, "-C", "1", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    let selected: Vec<&Value> = opened.iter().filter(|hit| hit["selected"] == json!(true)).collect();
    assert_eq!(selected.len(), 1, "{opened:?}");
    assert_eq!(selected[0]["text"], own[0]["snippet"]);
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

/// A transcript is grouped into turns, a turn's non-concluding assistant
/// messages fold to one "过程" line, and the meta header opens the body.
#[test]
fn turns_group_messages_and_fold_process_replies() {
    let tmp = test_tempdir();
    let path = session_with_turns(tmp.path(), 2, 3, 20);
    let path = path.to_str().unwrap();

    let md = String::from_utf8(
        ai_history(tmp.path())
            .args(["get", path, "--turns", "0", "--md"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    let header = md.lines().next().unwrap();
    assert!(header.starts_with("[ai-history] "), "{header}");
    assert!(header.contains(" · codex · "), "{header}");
    assert!(header.contains("轮 1–2/2 · 显示 "), "{header}");
    assert!(header.ends_with(" 字符"), "{header}");
    // One title per turn, numbered through the whole session.
    assert_eq!(md.matches("### 轮 1").count(), 1);
    assert_eq!(md.matches("### 轮 2").count(), 1);
    // The process replies fold, the conclusion does not.
    assert!(md.contains("**Assistant** 1/3 · 20 字符 · 过程 — reply 1.1 xxxxxxxxxx…"));
    assert!(md.contains("**Assistant** 2/3 · 20 字符 · 过程 — reply 1.2 xxxxxxxxxx…"));
    assert!(md.contains("**Assistant**\n\n> reply 1.3 xxxxxxxxxx"));
    // Session markdown cannot be mistaken for the document's structure.
    assert!(md.contains("> question 1"));

    let pretty = String::from_utf8(
        ai_history(tmp.path())
            .args(["get", path, "--turns", "1"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    assert!(pretty.contains(">>> 轮 2"), "{pretty}");
    assert!(!pretty.contains(">>> 轮 1"), "a one-turn window keeps one turn");
    assert!(pretty.contains("轮 2–2/2"), "{pretty}");
    let title = pretty.lines().find(|l| l.starts_with(">>> ")).unwrap();
    let stamped = title.trim_start_matches(">>> 轮 2 · ");
    // A real timestamp is printed (local time; the zone is not fixed here).
    assert_eq!(stamped.len(), 16, "{title}");
    assert_eq!(stamped.as_bytes()[4], b'-', "{title}");
}

/// `--full` prints every message whole: no folding, no truncation, no budget.
#[test]
fn full_disables_folding_truncation_and_budget() {
    let tmp = test_tempdir();
    let path = session_with_turns(tmp.path(), 3, 2, 3000);
    let path = path.to_str().unwrap();

    let folded = String::from_utf8(
        ai_history(tmp.path())
            .args(["get", path, "--md"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    assert!(folded.contains("· 过程 — "), "{folded}");
    assert!(folded.contains("[省略 "), "{folded}");

    let full = String::from_utf8(
        ai_history(tmp.path())
            .args(["get", path, "--md", "--full"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    assert!(!full.contains("· 过程 — "), "no folding under --full");
    assert!(!full.contains("[省略 "), "no truncation under --full");
    assert_eq!(
        full.matches("**Assistant**\n").count(),
        6,
        "every reply is its own block"
    );
    assert!(full.contains(&"x".repeat(2900)), "the whole body is printed");

    let json = get_json(tmp.path(), &[path, "--full"]);
    assert!(json.iter().all(|m| m["truncated"] == json!(false)));
    assert!(json.iter().all(|m| m["omitted_chars"] == json!(0)));
}

/// A body longer than `--max-chars` keeps both ends around a marker that
/// names the window printing it whole; the JSON reports the omission.
#[test]
fn long_messages_keep_both_ends_and_a_retrieval_marker() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let name = format!("rollout-2026-04-04T10-00-00-{SESSION_ID}.jsonl");
    let text = format!("{}{}{}", "H".repeat(1200), "MIDDLE", "T".repeat(1200));
    let path = write_rollout(
        home,
        "2026/04/04",
        &name,
        &[
            session_meta_line(Value::Null),
            timestamped_message_line("u1", "user", "long one", "2026-04-04T01:00:00.000Z"),
            timestamped_message_line("a1", "assistant", &text, "2026-04-04T01:00:01.000Z"),
        ],
    );
    let path = path.to_str().unwrap();

    // 2406 characters, 700 kept at each end.
    let marker = "[省略 1006 字符 · 展开：--turn 1 --full]";
    let md = String::from_utf8(
        ai_history(home)
            .args(["get", path, "--md"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    assert!(md.contains(marker), "{md}");
    assert!(md.contains(&format!("> {}", "H".repeat(700))), "head is kept");
    assert!(md.contains(&"T".repeat(700)), "tail is kept");
    assert!(!md.contains(&"H".repeat(701)), "only the head budget is kept");

    // A smaller budget halves the kept ends so something is always omitted.
    let small = String::from_utf8(
        ai_history(home)
            .args(["get", path, "--max-chars", "300", "--md"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    assert!(
        small.contains("[省略 2106 字符 · 展开：--turn 1 --full]"),
        "{small}"
    );
    assert!(!small.contains(&"H".repeat(151)));

    let json = get_json(home, &[path]);
    assert_eq!(json[1]["truncated"], json!(true));
    assert_eq!(json[1]["omitted_chars"], json!(1006));
    let json_text = json[1]["text"].as_str().unwrap();
    assert!(json_text.contains(marker), "{json_text}");
    assert!(json_text.starts_with(&"H".repeat(700)));
    assert!(json_text.ends_with(&"T".repeat(700)));

    // Messages under the limit keep the old shape, with the new fields added.
    assert_eq!(json[0]["role"], json!("user"));
    assert_eq!(json[0]["text"], json!("long one"));
    assert_eq!(json[0]["truncated"], json!(false));
    assert_eq!(json[0]["omitted_chars"], json!(0));
    assert!(json[0].get("ts").is_some(), "a stamped record carries ts");

    // A record without a timestamp is never given one.
    let plain = get_json(home, &[compacted_session(home).to_str().unwrap()]);
    assert!(
        plain.iter().all(|m| m.get("ts").is_none()),
        "no fabricated timestamps: {plain:?}"
    );
}

/// `--budget` is a hard cap on the printed output: whole turns are dropped
/// from the old end until it fits, the placeholder names the dropped range
/// *and the command that prints it back*, and the newest turn is never
/// dropped — an overshoot is reported instead of hidden.
#[test]
fn budget_drops_whole_turns_from_the_old_end() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let name = format!("rollout-2026-04-05T10-00-00-{SESSION_ID}.jsonl");
    let mut lines = vec![session_meta_line(Value::Null)];
    for turn in 1..=5 {
        lines.push(message_line(&format!("u{turn}"), "user", &"q".repeat(2)));
        // 100 characters of body → 102 printed characters per turn.
        lines.push(message_line(&format!("a{turn}"), "assistant", &"a".repeat(100)));
    }
    let path = write_rollout(home, "2026/04/05", &name, &lines);
    let path = path.to_str().unwrap();

    let run_md = |args: &[&str]| -> String {
        String::from_utf8(
            ai_history(home)
                .arg("get")
                .arg(path)
                .args(args)
                .arg("--md")
                .assert()
                .success()
                .get_output()
                .stdout
                .clone(),
        )
        .unwrap()
    };

    // A budget the whole transcript does not fit under: the oldest turns are
    // dropped and everything that is printed stays inside the cap.
    let md = run_md(&["--budget", "600"]);
    assert!(
        md.chars().count() <= 600,
        "the printed output must fit the budget: {} chars\n{md}",
        md.chars().count()
    );
    let header = md.lines().next().unwrap();
    assert!(header.contains("轮 4–5/5"), "{header}");
    assert!(header.contains("显示 204/510 字符"), "{header}");
    assert!(!md.contains("budget_exceeded"), "{md}");
    assert!(md.contains("### 轮 4") && md.contains("### 轮 5"), "{md}");
    assert!(!md.contains("### 轮 3"), "{md}");

    // The placeholder names the dropped range and the command that prints it
    // back — and that command really reproduces exactly that range.
    let placeholder = md
        .lines()
        .find(|line| line.contains("未显示"))
        .unwrap_or_else(|| panic!("no placeholder in {md}"));
    assert!(
        placeholder.starts_with("[轮 1–3 未显示 · 共 306 字符 · 取回：ai-history get "),
        "{placeholder}"
    );
    let command = placeholder
        .split("取回：")
        .nth(1)
        .unwrap()
        .trim_end_matches(']');
    let command = command
        .strip_prefix("ai-history ")
        .unwrap_or_else(|| panic!("not a runnable command: {command}"));
    let args: Vec<String> = command
        .split(' ')
        .map(|part| part.trim_matches('\'').to_string())
        .collect();
    assert_eq!(args[0], "get", "{command}");
    let restored = String::from_utf8(
        ai_history(home)
            .args(&args)
            .arg("--md")
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    let restored_header = restored.lines().next().unwrap();
    assert!(
        restored_header.contains("轮 1–3/5"),
        "the printed command must return the dropped range: {restored_header}"
    );
    assert!(restored_header.contains("显示 306/306 字符"), "{restored_header}");

    // The same budget in `--json` drops the same turns and leads the stream
    // with one notice object instead of a placeholder line.
    let raw = ai_history(home)
        .args(["get", path, "--budget", "600", "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let printed = String::from_utf8(raw.clone()).unwrap();
    assert!(
        printed.chars().count() <= 600,
        "the whole JSON stream must fit the budget: {} chars\n{printed}",
        printed.chars().count()
    );
    let json = json_lines(&raw);
    let notice = &json[0];
    assert_eq!(notice["budget_exceeded"], json!(false), "{notice}");
    assert_eq!(notice["omitted_turns"], json!([1, 4]), "{notice}");
    assert_eq!(notice["omitted_chars"], json!(408), "{notice}");
    assert_eq!(notice["budget"], json!(600), "{notice}");
    assert!(
        notice["retrieve"]
            .as_str()
            .unwrap()
            .contains("--from-turn 1 --to-turn 4"),
        "{notice}"
    );
    assert_eq!(
        json[1..]
            .iter()
            .map(|message| message["role"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["user", "assistant"],
        "{json:?}"
    );
    assert_eq!(json[1]["text"], json!("qq"));
    assert!(json.len() < 6, "the dropped turns are gone: {json:?}");

    // A budget smaller than the newest turn alone keeps it and says so.
    let tiny = run_md(&["--budget", "300"]);
    assert!(tiny.contains("轮 5–5/5"), "{tiny}");
    assert!(tiny.contains("[budget_exceeded · 正文 "), "{tiny}");
    assert!(tiny.contains("> 预算 300 · 超出 "), "{tiny}");
    assert!(
        tiny.contains("原因：single_message_exceeds_budget"),
        "{tiny}"
    );
    assert!(tiny.contains("[轮 1–4 未显示 · 共 408 字符 · 取回：ai-history get "), "{tiny}");
    assert!(tiny.contains("### 轮 5"), "{tiny}");
    assert!(!tiny.contains("### 轮 4"), "{tiny}");
    // The turn's own user message went with the fallback: only its last
    // message is printed, and the whole turn is one `--turn 5 --full` away.
    assert!(!tiny.contains("> qq"), "{tiny}");

    // A budget the whole transcript already fits changes nothing.
    let roomy = run_md(&["--budget", "10000"]);
    assert!(!roomy.contains("未显示"), "{roomy}");
    assert!(!roomy.contains("budget_exceeded"), "{roomy}");
    assert!(roomy.contains("轮 1–5/5"), "{roomy}");
}

/// `--outline` numbers turns through the whole session, pages with `--turns`,
/// and every row expands to exactly its own turn with `--turn N`.
#[test]
fn outline_rows_expand_to_the_turn_they_number() {
    let tmp = test_tempdir();
    let path = session_with_turns(tmp.path(), 5, 2, 30);
    let path = path.to_str().unwrap();

    let rows = json_lines(
        &ai_history(tmp.path())
            .args(["get", path, "--outline", "--json", "--turns", "0"])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    assert_eq!(rows.len(), 5);
    for (index, row) in rows.iter().enumerate() {
        let turn = index + 1;
        assert_eq!(row["turn"], json!(turn));
        assert_eq!(row["total_turns"], json!(5));
        assert_eq!(row["user"]["text"], json!(format!("question {turn}")));
        assert_eq!(row["assistant"]["messages"], json!(2));
        assert_eq!(row["assistant"]["process"], json!(1));
        assert_eq!(row["tools"], json!([]));
        assert_eq!(
            row["assistant"]["text"],
            json!(format!("reply {turn}.2 {}", "x".repeat(20)))
        );

        // The row's numbers describe exactly the turn `--turn N` prints.
        let messages = get_json(tmp.path(), &[path, "--turn", &turn.to_string()]);
        assert_eq!(messages[0]["role"], json!("user"));
        assert_eq!(row["user"]["chars"], json!(messages[0]["text"].as_str().unwrap().chars().count()));
        assert_eq!(
            row["assistant"]["chars"],
            json!(messages[1..]
                .iter()
                .map(|m| m["text"].as_str().unwrap().chars().count())
                .sum::<usize>())
        );
        assert_eq!(messages.len(), 1 + row["assistant"]["messages"].as_u64().unwrap() as usize);
    }

    // The first line names the printed range and the session's total, and
    // `--turns N` takes the newest N turns — the same direction as the
    // transcript windows.
    let page = String::from_utf8(
        ai_history(tmp.path())
            .args(["get", path, "--outline", "--turns", "3"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    let lines: Vec<&str> = page.lines().filter(|line| !line.is_empty()).collect();
    assert_eq!(lines.len(), 4, "{page}");
    assert!(
        lines[0].starts_with("[ai-history] ") && lines[0].ends_with("轮 3–5/5"),
        "{page}"
    );
    for (index, line) in lines[1..].iter().enumerate() {
        assert!(line.starts_with(&format!("[{}] ", index + 3)), "{line}");
    }
    assert!(lines[1].contains("user 10 · ai 2条/60 · "), "{page}");
    assert!(!page.contains("[2] "), "only the newest turns are paged: {page}");

    let md = String::from_utf8(
        ai_history(tmp.path())
            .args(["get", path, "--outline", "--md", "--turns", "2"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    let md_lines: Vec<&str> = md.lines().filter(|line| !line.is_empty()).collect();
    assert!(md_lines[0].starts_with("[ai-history] "), "{md}");
    assert!(md_lines[0].ends_with("轮 4–5/5"), "{md}");
    assert!(md_lines[1].starts_with("- [4] "), "{md}");
    assert!(md_lines[2].starts_with("- [5] "), "{md}");
    assert_eq!(md_lines.len(), 3, "{md}");

    // The default page is the newest 40 rows, and a session that has fewer
    // prints all of them, under the same header.
    let all = String::from_utf8(
        ai_history(tmp.path())
            .args(["get", path, "--outline"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    assert_eq!(
        all.lines().filter(|line| !line.is_empty()).count(),
        6,
        "{all}"
    );
    assert!(all.starts_with("[ai-history] "), "{all}");
    assert!(all.contains("轮 1–5/5"), "{all}");
    assert!(all.contains("[1] ") && all.contains("[5] "), "{all}");
}

/// `--kind` hides a conversation side without renumbering turns: turn 2 is
/// still turn 2 when only the assistant is printed.
#[test]
fn get_kind_filters_roles_without_renumbering_turns() {
    let tmp = test_tempdir();
    let path = session_with_turns(tmp.path(), 3, 2, 20);
    let path = path.to_str().unwrap();

    let user_only = get_json(tmp.path(), &[path, "--turns", "0", "--kind", "user"]);
    assert!(user_only.iter().all(|m| m["role"] == "user"), "{user_only:?}");
    assert_eq!(user_only.len(), 3);

    let ai_only = get_json(tmp.path(), &[path, "--turn", "2", "--kind", "assistant"]);
    assert!(
        ai_only.iter().all(|m| m["role"] == "assistant"),
        "{ai_only:?}"
    );
    assert_eq!(ai_only.len(), 2);
    assert!(
        ai_only[1]["text"].as_str().unwrap().starts_with("reply 2.2"),
        "{ai_only:?}"
    );

    let md = String::from_utf8(
        ai_history(tmp.path())
            .args(["get", path, "--turn", "2", "--kind", "assistant", "--md"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    assert!(md.contains("### 轮 2"), "{md}");
    assert!(!md.contains("**User**"), "{md}");
    assert!(md.contains("**Assistant**"), "{md}");

    let outline = json_lines(
        &ai_history(tmp.path())
            .args([
                "get",
                path,
                "--outline",
                "--json",
                "--turns",
                "0",
                "--kind",
                "assistant",
            ])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    assert_eq!(outline.len(), 3);
    assert_eq!(outline[1]["turn"], json!(2));
    assert!(outline[1].get("user").is_none(), "{:?}", outline[1]);
    assert_eq!(outline[1]["assistant"]["messages"], json!(2));

    let pretty = String::from_utf8(
        ai_history(tmp.path())
            .args(["get", path, "--outline", "--turns", "1", "--kind", "assistant"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    assert!(pretty.contains("A: reply 3.2"), "{pretty}");
    assert!(!pretty.contains("U:"), "{pretty}");

    let both = String::from_utf8(
        ai_history(tmp.path())
            .args(["get", path, "--outline", "--turns", "1"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    assert!(both.contains("U: question 3"), "{both}");
    assert!(both.contains("A: reply 3.2"), "{both}");

    for args in [
        vec!["--raw", "--kind", "user"],
        vec!["-o", "title", "--kind", "user"],
    ] {
        let assert = ai_history(tmp.path())
            .arg("get")
            .arg(path)
            .args(&args)
            .assert()
            .failure()
            .code(2);
        let envelope = stdout_json(&assert.get_output().stdout);
        assert_eq!(envelope["error"]["type"], json!("param_error"), "{args:?}");
    }
}

/// The window and budget flags reject impossible combinations as
/// `param_error` + exit 2, and a turn beyond the session names its range.
#[test]
fn transcript_flag_combinations_are_parameter_errors() {
    let tmp = test_tempdir();
    let path = session_with_turns(tmp.path(), 2, 1, 10);
    let path = path.to_str().unwrap();

    for args in [
        vec!["--full", "--max-chars", "100"],
        vec!["--full", "--budget", "100"],
        vec!["--outline", "--head", "1"],
        vec!["--outline", "--turn", "1"],
        vec!["--turn", "1", "--turns", "1"],
        vec!["--turn", "1", "--tail", "1"],
        vec!["--max-chars", "100", "-o", "id"],
        vec!["--budget", "100", "--tsv"],
    ] {
        let assert = ai_history(tmp.path())
            .arg("get")
            .arg(path)
            .args(&args)
            .assert()
            .failure()
            .code(2);
        let envelope = stdout_json(&assert.get_output().stdout);
        assert_eq!(envelope["ok"], json!(false), "{args:?}");
        assert_eq!(envelope["error"]["type"], json!("param_error"), "{args:?}");
    }

    // A turn past the last one is a parameter error naming the valid range.
    let assert = ai_history(tmp.path())
        .args(["get", path, "--turn", "9"])
        .assert()
        .failure()
        .code(2);
    let envelope = stdout_json(&assert.get_output().stdout);
    assert_eq!(envelope["error"]["type"], json!("param_error"));
    assert!(
        envelope["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Invalid turn 9"),
        "{envelope}"
    );
}

/// `--at` and the transcript windows stay compatible with the new flags; the
/// JSON contract keeps its per-message lines and old keys.
#[test]
fn json_transcript_keeps_one_message_per_line_and_old_keys() {
    let tmp = test_tempdir();
    let path = session_with_turns(tmp.path(), 2, 2, 20);
    let path = path.to_str().unwrap();

    let messages = get_json(tmp.path(), &[path]);
    assert_eq!(messages.len(), 6);
    for message in &messages {
        let object = message.as_object().unwrap();
        assert!(object.contains_key("role"), "{message}");
        assert!(object.contains_key("text"), "{message}");
        assert_eq!(object["truncated"], json!(false));
        assert_eq!(object["omitted_chars"], json!(0));
        // role, text, ts, truncated, omitted_chars — no extra lines, no
        // separate header object.
        assert_eq!(object.len(), 5, "{message}");
    }
    let roles: Vec<&str> = messages
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["user", "assistant", "assistant", "user", "assistant", "assistant"]);

    // The windows keep selecting the same messages they did before.
    assert_eq!(get_json(tmp.path(), &[path, "--turns", "1"]).len(), 3);
    assert_eq!(get_json(tmp.path(), &[path, "--tail", "2"]).len(), 2);
    assert_eq!(get_json(tmp.path(), &[path, "--head", "2"]).len(), 2);
    assert_eq!(get_json(tmp.path(), &[path, "--turn", "1"]).len(), 3);
}

// ─── Scan cap vs row limit, and activity time ───────────────────────

/// `--scan` (`-n`) and `--limit` are different things: the scan cap bounds how
/// many session files are looked at (never how many rows come back), the row
/// limit caps the rows after filtering, and an empty result under a scan cap
/// points at `--scan` instead of only at the filters.
#[test]
fn scan_caps_files_while_limit_caps_rows() {
    let tmp = test_tempdir();
    let home = tmp.path();
    for (date, id) in [
        ("2026/01/01", "01aaaaaa-0000-0000-0000-00000000000a"),
        ("2026/02/02", "01aaaaaa-0000-0000-0000-00000000000b"),
        ("2026/03/03", "01aaaaaa-0000-0000-0000-00000000000c"),
    ] {
        let mut meta = session_meta_line(Value::Null);
        meta["payload"]["id"] = json!(id);
        meta["payload"]["session_id"] = json!(id);
        write_rollout(
            home,
            date,
            &format!(
                "rollout-{}T10-00-00-{id}.jsonl",
                date.replace('/', "-")
            ),
            &[
                meta,
                message_line(&format!("u-{id}"), "user", "hello"),
                message_line(&format!("a-{id}"), "assistant", "hi"),
            ],
        );
    }

    let rows = |args: &[&str]| -> Vec<Value> {
        json_lines(
            &ai_history(home)
                .args(["list", "-a"])
                .args(args)
                .args(["--json", "-o", "id"])
                .assert()
                .success()
                .get_output()
                .stdout,
        )
    };
    assert_eq!(rows(&[]).len(), 3, "every session, no cap");
    assert_eq!(rows(&["--limit", "2"]).len(), 2, "--limit caps rows");
    assert_eq!(rows(&["-n", "1"]).len(), 1, "-n is the scan cap");
    assert_eq!(
        rows(&["--scan", "1", "--limit", "2"]).len(),
        1,
        "the scan cap bounds the files a row limit can draw from"
    );
    assert_eq!(
        rows(&["--scan", "2", "--limit", "5"]).len(),
        2,
        "and the row limit never invents rows"
    );

    // An empty result is a success (`search`'s contract): no rows on stdout,
    // and a stderr hint that names the filters plus the scan cap, whose
    // tightening would not help on its own.
    let capped = ai_history(home)
        .args(["list", "-a", "--scan", "1", "--agent", "omp", "--json"])
        .assert()
        .success();
    let output = capped.get_output();
    assert!(output.stdout.is_empty(), "{:?}", String::from_utf8_lossy(&output.stdout));
    let hint = String::from_utf8_lossy(&output.stderr);
    assert!(hint.contains("No sessions matched"), "{hint}");
    assert!(hint.contains("--agent omp"), "{hint}");
    assert!(hint.contains("--scan 1"), "{hint}");
    assert!(hint.contains("raising --scan (-n)"), "{hint}");

    let uncapped = ai_history(home)
        .args(["list", "-a", "--agent", "omp", "--json"])
        .assert()
        .success();
    let output = uncapped.get_output();
    assert!(output.stdout.is_empty(), "{:?}", String::from_utf8_lossy(&output.stdout));
    let hint = String::from_utf8_lossy(&output.stderr);
    assert!(hint.contains("--agent omp"), "{hint}");
    assert!(!hint.contains("--scan"), "{hint}");
}

/// The empty-result contract, side by side: a listing or search that matches
/// nothing succeeds with empty stdout (a hint goes to stderr), while a
/// reference that cannot be resolved is `not_found`.
#[test]
fn empty_results_succeed_but_unresolvable_references_do_not() {
    let tmp = test_tempdir();
    let home = tmp.path();
    session_with_turns(home, 1, 1, 10);

    for args in [
        vec!["list", "-a", "--agent", "no-such-agent", "--json"],
        vec!["list", "-a", "--project", "no-such-project", "--json"],
        vec!["list", "-a", "--since", "2099-01-01", "--json"],
        vec!["search", "no-such-token-zzz", "-a", "--json"],
    ] {
        let output = ai_history(home)
            .args(&args)
            .assert()
            .success()
            .get_output()
            .clone();
        assert!(
            output.stdout.is_empty(),
            "{args:?} must print no rows: {}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
    // `search` says nothing; `list` explains why nothing matched.
    let hinted = ai_history(home)
        .args(["list", "-a", "--since", "2099-01-01", "--agent", "no-such-agent", "--json"])
        .assert()
        .success();
    let hint = String::from_utf8_lossy(&hinted.get_output().stderr).to_string();
    assert!(hint.contains("No sessions matched"), "{hint}");
    assert!(hint.contains("--since 2099-01-01"), "{hint}");
    assert!(hint.contains("a wider window"), "{hint}");
    assert!(hint.contains("dropping --agent"), "{hint}");

    // An unresolvable reference is still `not_found` (exit 3).
    let missing = ai_history(home)
        .args(["get", "00000000-0000-0000-0000-000000000000", "--json"])
        .assert()
        .failure()
        .code(3);
    assert_eq!(
        stdout_json(&missing.get_output().stdout)["error"]["type"],
        json!("not_found")
    );
}

/// `--since`/`--until` follow the session activity time the listing prints as
/// `modified_at` — for Codex the date in the rollout's path — not the file's
/// own mtime. `file_mtime` reports that file time and never filters.
#[test]
fn time_filters_follow_modified_at_not_the_file_mtime() {
    let tmp = test_tempdir();
    let home = tmp.path();
    // Written now, dated 2026-03-03 by its path.
    session_with_turns(home, 1, 1, 10);

    let rows = |args: &[&str]| -> Vec<Value> {
        // An empty result is `not_found` (exit 3) with the error envelope on
        // stdout, so the rows are what is left after dropping that envelope.
        let output = ai_history(home)
            .args(["list", "-a"])
            .args(args)
            .args(["--json", "-o", "id,modified_at,file_mtime"])
            .assert()
            .get_output()
            .stdout
            .clone();
        json_lines(&output)
            .into_iter()
            .filter(|row| row.get("ok").is_none())
            .collect()
    };
    let listed = rows(&[]);
    assert_eq!(listed.len(), 1);
    let modified_at = listed[0]["modified_at"].as_str().unwrap();
    assert!(modified_at.starts_with("2026-03-03"), "{listed:?}");
    let file_mtime = listed[0]["file_mtime"].as_str().unwrap();
    assert_ne!(
        file_mtime, modified_at,
        "the file was written today, the session dates from 2026-03-03"
    );
    assert_eq!(file_mtime.len(), modified_at.len(), "{listed:?}");

    assert_eq!(
        rows(&["--since", "1d"]).len(),
        0,
        "--since uses the session's own time, not the file mtime"
    );
    assert_eq!(rows(&["--since", "2026-01-01"]).len(), 1);
    assert_eq!(rows(&["--until", "2026-01-01"]).len(), 0);
    assert_eq!(rows(&["--until", "2026-03-04"]).len(), 1);
}

/// `--no-color`, `NO_COLOR=1` and a piped (non-TTY) stdout all mean zero ANSI
/// escapes in the data: the pretty path must not style bodies behind the
/// caller's back, while `--color` still styles.
#[test]
fn no_color_paths_emit_no_escapes() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let path = session_with_turns(home, 2, 3, 40);
    let path = path.to_str().unwrap();

    let run = |args: &[&str], env: &[(&str, &str)]| -> Vec<u8> {
        let mut cmd = ai_history(home);
        for (key, value) in env {
            cmd.env(key, value);
        }
        cmd.args(args)
            .assert()
            .success()
            .get_output()
            .stdout
            .clone()
    };
    for (args, env) in [
        (vec!["get", path, "--turns", "0", "--no-color"], vec![]),
        (vec!["get", path, "--turns", "0", "--pretty"], vec![("NO_COLOR", "1")]),
        // No TTY when piped: color is off without any flag.
        (vec!["get", path, "--turns", "0"], vec![]),
        (vec!["get", path, "--outline", "--no-color"], vec![]),
        (vec!["list", "-a", "--table"], vec![]),
        (vec!["list", "-a", "--table", "--no-color"], vec![]),
        (vec!["list", "-a", "--format", "pretty"], vec![]),
        (vec!["search", "question", "-a", "--format", "pretty"], vec![]),
        (
            vec!["search", "question", "-a", "--format", "pretty", "--no-color"],
            vec![],
        ),
    ] {
        let stdout = run(&args, &env);
        assert!(
            !stdout.contains(&0x1b),
            "{args:?} {env:?} leaked ANSI: {}",
            String::from_utf8_lossy(&stdout)
        );
    }

    // The forced-color path still styles, so the checks above are not vacuous.
    let colored = run(&["get", path, "--turns", "0", "--color"], &[]);
    assert!(
        colored.contains(&0x1b),
        "--color must still style the transcript"
    );
}

/// A response whose tail is a provider metadata shell keeps its own ending:
/// the shell is dropped before `--max-chars`, and its characters are counted
/// as omitted instead of silently disappearing.
#[test]
fn provider_tail_shells_do_not_eat_the_kept_tail() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let name = format!("rollout-2026-05-05T10-00-00-{SESSION_ID}.jsonl");
    let shell = format!(
        "<oai-mem-citation>\n<citation_entries>\nMEMORY.md:1-6|note=[{}]\n</citation_entries>\n<rollout_ids>\n{}\n</rollout_ids>\n</oai-mem-citation>\n",
        "x".repeat(900),
        "y".repeat(400),
    );
    let conclusion = "结论：改的是子集字符集。";
    let prose = format!("{}{}", "正文段落。".repeat(120), conclusion);
    let message = format!("{prose}\n\n{shell}");
    let path = write_rollout(
        home,
        "2026/05/05",
        &name,
        &[
            session_meta_line(Value::Null),
            message_line("u1", "user", "开个长回复"),
            message_line("a1", "assistant", &message),
        ],
    );
    let path = path.to_str().unwrap();
    let raw = message.chars().count();
    let prose_chars = prose.chars().count();

    let md = |max_chars: &str| -> String {
        String::from_utf8(
            ai_history(home)
                .args(["get", path, "--max-chars", max_chars, "--md", "--turns", "0"])
                .assert()
                .success()
                .get_output()
                .stdout
                .clone(),
        )
        .unwrap()
    };

    // The body fits the cap on its own: it is printed whole (real ending
    // included) and the marker reports exactly what the shells took away.
    let roomy = md("2000");
    assert!(roomy.contains(conclusion), "{roomy}");
    assert!(!roomy.contains("<oai-mem-citation>"), "{roomy}");
    assert!(!roomy.contains("MEMORY.md"), "{roomy}");
    assert!(
        roomy.contains(&format!(
            "[省略 {} 字符 · 展开：--turn 1 --full]",
            raw - prose_chars
        )),
        "{roomy}"
    );
    let roomy_json = get_json(home, &[path, "--max-chars", "2000", "--turns", "0"]);
    assert_eq!(roomy_json[1]["truncated"], json!(true));
    assert_eq!(roomy_json[1]["omitted_chars"], json!(raw - prose_chars));
    let roomy_text = roomy_json[1]["text"].as_str().unwrap();
    assert!(roomy_text.starts_with("正文段落。"), "{roomy_text}");
    assert!(!roomy_text.contains("rollout_ids"), "{roomy_text}");

    // Too long even without the shells: the kept tail is the message's own
    // ending, and the omitted count still includes everything that went away.
    let tight = md("400");
    assert!(tight.contains(conclusion), "{tight}");
    assert!(!tight.contains("oai-mem-citation"), "{tight}");
    let tight_json = get_json(home, &[path, "--max-chars", "400", "--turns", "0"]);
    assert_eq!(tight_json[1]["omitted_chars"], json!(raw - 400));
    assert!(
        tight_json[1]["text"]
            .as_str()
            .unwrap()
            .contains(conclusion),
        "{}",
        tight_json[1]["text"]
    );

    // `--full` keeps the record as written, shells included.
    let full = String::from_utf8(
        ai_history(home)
            .args(["get", path, "--turns", "0", "--full", "--md"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    assert!(full.contains("<oai-mem-citation>"), "{full}");
    assert!(full.contains("MEMORY.md"), "{full}");
    assert!(!full.contains("[省略 "), "{full}");

    // A message that is nothing but shells has no conversation text to keep:
    // it is left exactly as it was written.
    let only_name = "rollout-2026-05-06T10-00-00-01aaaaaa-0000-0000-0000-0000000000ff.jsonl";
    let only_id = "01aaaaaa-0000-0000-0000-0000000000ff";
    let mut meta = session_meta_line(Value::Null);
    meta["payload"]["id"] = json!(only_id);
    meta["payload"]["session_id"] = json!(only_id);
    let only = write_rollout(
        home,
        "2026/05/06",
        only_name,
        &[
            meta,
            message_line("u1", "user", "shells only"),
            message_line("a1", "assistant", &shell),
        ],
    );
    let only_json = get_json(home, &[only.to_str().unwrap(), "--turns", "0"]);
    assert_eq!(only_json[1]["truncated"], json!(false));
    assert_eq!(only_json[1]["omitted_chars"], json!(0));
    assert!(
        only_json[1]["text"]
            .as_str()
            .unwrap()
            .contains("<oai-mem-citation>"),
        "{}",
        only_json[1]["text"]
    );
}

// ─── Budget accounting, `--at` windows, heavy fields ────────────────

/// `--budget` measures real stdout: every line's newline and the diagnostic
/// line itself are counted, and `budget_exceeded` matches the actual size.
#[test]
fn budget_accounts_for_newlines_and_the_diagnostic_line() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let path = session_with_turns(home, 8, 2, 300);
    let path = path.to_str().unwrap();

    for budget in [4000usize, 2000, 900] {
        let stdout = ai_history(home)
            .args([
                "get",
                path,
                "--budget",
                &budget.to_string(),
                "--turns",
                "0",
                "--json",
            ])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let printed = String::from_utf8(stdout.clone()).unwrap();
        let first = printed.lines().next().unwrap();
        assert!(
            first.contains("\"type\":\"diagnostic\""),
            "budget {budget}: {first}"
        );
        let diagnostic: Value = serde_json::from_str(first).unwrap();
        let _ = &diagnostic;
        assert_eq!(
            diagnostic["chars"].as_u64().unwrap() as usize,
            printed.chars().count(),
            "budget {budget}: chars must be the whole stdout, newlines included"
        );
        assert_eq!(
            diagnostic["bytes"].as_u64().unwrap() as usize,
            stdout.len(),
            "budget {budget}: bytes must be the whole stdout"
        );
        let exceeded = diagnostic["budget_exceeded"].as_bool().unwrap();
        assert_eq!(
            exceeded,
            printed.chars().count() > budget,
            "budget {budget}: budget_exceeded must match what was printed"
        );
        if exceeded {
            assert!(diagnostic["over_by"].as_u64().unwrap() > 0, "{diagnostic}");
            assert_eq!(
                diagnostic["reason"],
                json!("single_message_exceeds_budget"),
                "{diagnostic}"
            );
        }
        assert!(diagnostic["window"].is_string(), "{diagnostic}");
    }
}

/// The diagnostic object appears when (and only when) `--budget` had to drop
/// turns or could not honour the cap: a plain window (`--turn N`) keeps the
/// data stream pure.
#[test]
fn the_budget_diagnostic_only_leads_the_stream_when_it_has_something_to_say() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let path = session_with_turns(home, 6, 2, 200);
    let path = path.to_str().unwrap();

    let roomy = json_lines(
        &ai_history(home)
            .args(["get", path, "--turn", "4", "--budget", "60000", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    assert!(
        roomy[0].get("role").is_some(),
        "a budget that drops nothing keeps the data first: {roomy:?}"
    );

    let dropped = json_lines(
        &ai_history(home)
            .args(["get", path, "--budget", "1500", "--turns", "0", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    let diagnostic = &dropped[0];
    assert_eq!(diagnostic["type"], json!("diagnostic"), "{diagnostic}");
    assert!(diagnostic["omitted_turns"].is_array(), "{diagnostic}");
    assert!(diagnostic["retrieve"].as_str().unwrap().contains("--from-turn"));
    assert_eq!(diagnostic["window"], json!("6-6"), "{diagnostic}");
    assert!(dropped[1].get("role").is_some(), "{dropped:?}");

    // A stream that never budgets has no diagnostic at all.
    let plain = get_json(home, &[path, "--turns", "2"]);
    assert!(plain.iter().all(|line| line.get("role").is_some()), "{plain:?}");
}

/// A newest turn larger than the whole budget falls back to its last message;
/// only a single message larger than the budget may overshoot, and it says so.
#[test]
fn an_oversized_newest_turn_falls_back_to_its_last_message() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let path = session_with_turns(home, 2, 3, 400);
    let path = path.to_str().unwrap();

    let lines = json_lines(
        &ai_history(home)
            .args(["get", path, "--budget", "1000", "--turns", "1", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    let diagnostic = &lines[0];
    assert_eq!(diagnostic["type"], json!("diagnostic"), "{diagnostic}");
    assert_eq!(
        diagnostic["reason"],
        json!("turn_trimmed_to_last_message"),
        "{diagnostic}"
    );
    assert_eq!(diagnostic["budget_exceeded"], json!(false), "{diagnostic}");
    assert_eq!(diagnostic["over_by"], json!(0), "{diagnostic}");
    assert_eq!(
        lines.len(),
        2,
        "only the turn's last message is printed: {lines:?}"
    );
    assert_eq!(lines[1]["role"], json!("assistant"), "{lines:?}");
    // Its body is still capped by --max-chars…
    assert!(lines[1]["text"].as_str().unwrap().chars().count() <= 2000);
    // …and the whole turn is one `--turn N --full` away (`retrieve` stays for
    // whole turns dropped from the old end, `trimmed.retrieve` for this).
    assert!(diagnostic["retrieve"].is_null(), "{diagnostic}");
    assert!(
        diagnostic["trimmed"]["retrieve"]
            .as_str()
            .unwrap()
            .contains("--turn 2 --full"),
        "{diagnostic}"
    );

    // A single message larger than the budget is the only overshoot allowed.
    let tiny = json_lines(
        &ai_history(home)
            .args(["get", path, "--budget", "100", "--turns", "1", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    assert_eq!(tiny[0]["budget_exceeded"], json!(true), "{tiny:?}");
    assert_eq!(
        tiny[0]["reason"],
        json!("single_message_exceeds_budget"),
        "{tiny:?}"
    );
    assert!(tiny[0]["over_by"].as_u64().unwrap() > 0, "{tiny:?}");
}

/// `--max-chars` on `--at` keeps the match and reports offsets relative to the
/// text it prints, so a caller can highlight the returned string directly.
#[test]
fn at_truncation_keeps_the_match_and_reports_relative_offsets() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let long = format!("{}NEEDLE_TOKEN{}", "甲".repeat(400), "乙".repeat(400));
    let path = write_rollout(
        home,
        "2026/06/06",
        &format!("rollout-2026-06-06T10-00-00-{SESSION_ID}.jsonl"),
        &[
            session_meta_line(Value::Null),
            message_line("u1", "user", "look at this"),
            message_line("a1", "assistant", &long),
        ],
    );
    let path = path.to_str().unwrap();
    let hit = json_lines(
        &ai_history(home)
            .args(["search", "NEEDLE_TOKEN", "-a", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    )
    .remove(0);

    let rows = json_lines(
        &ai_history(home)
            .args([
                "get",
                path,
                "--at",
                hit["position"].as_str().unwrap(),
                "-C",
                "0",
                "--json",
                "--max-chars",
                "60",
            ])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    let row = rows
        .iter()
        .find(|row| row["selected"] == json!(true))
        .unwrap_or_else(|| panic!("no selected record in {rows:?}"));
    assert_eq!(row["kind"], json!("assistant"), "{row}");
    assert_eq!(row["truncated"], json!(true), "{row}");
    let text = row["text"].as_str().unwrap();
    assert!(text.contains("NEEDLE_TOKEN"), "{text}");
    assert!(row["omitted_before"].as_u64().unwrap() > 0, "{row}");
    assert!(row["omitted_after"].as_u64().unwrap() > 0, "{row}");
    let start = row["match_start"].as_u64().unwrap() as usize;
    let end = row["match_end"].as_u64().unwrap() as usize;
    assert_eq!(
        &text[start..end], "NEEDLE_TOKEN",
        "the offsets must index the printed text: {text}"
    );
    assert!(
        text.chars().count() <= 60,
        "the window stays inside the cap: {}",
        text.chars().count()
    );
}

/// `--outline` takes neither a body cap nor a budget: both are parameter
/// errors with a suggestion that names `--turns`.
#[test]
fn outline_rejects_body_caps_and_budgets() {
    let tmp = test_tempdir();
    let path = session_with_turns(tmp.path(), 3, 1, 20);
    let path = path.to_str().unwrap();

    for args in [
        vec!["--outline", "--budget", "100"],
        vec!["--outline", "--max-chars", "100"],
    ] {
        let assert = ai_history(tmp.path())
            .arg("get")
            .arg(path)
            .args(&args)
            .assert()
            .failure()
            .code(2);
        let envelope = stdout_json(&assert.get_output().stdout);
        assert_eq!(envelope["error"]["type"], json!("param_error"), "{args:?}");
        assert!(
            envelope["error"]["suggestion"]
                .as_str()
                .unwrap()
                .contains("--turns N"),
            "{args:?}: {envelope}"
        );
    }
}

/// The whole-session metadata fields are opt-in: `-o messages` (and
/// `prompts` / `responses`) needs `--full`, and says so.
#[test]
fn whole_session_metadata_fields_need_full() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let path = session_with_turns(home, 2, 1, 30);
    let path = path.to_str().unwrap();

    for field in ["messages", "prompts", "responses"] {
        let assert = ai_history(home)
            .args(["get", path, "-o", field])
            .assert()
            .failure()
            .code(2);
        let envelope = stdout_json(&assert.get_output().stdout);
        assert_eq!(envelope["error"]["type"], json!("param_error"), "{field}");
        assert!(
            envelope["error"]["message"].as_str().unwrap().contains("--full"),
            "{field}: {envelope}"
        );
        assert!(
            envelope["error"]["suggestion"]
                .as_str()
                .unwrap()
                .contains("--full"),
            "{field}: {envelope}"
        );
        // With --full it goes through (and prints the whole session body).
        let out = ai_history(home)
            .args(["get", path, "-o", field, "--full", "--tsv"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let printed = String::from_utf8(out).unwrap();
        let expected = match field {
            "messages" | "prompts" => "question 1",
            _ => "reply 1.1",
        };
        assert!(printed.contains(expected), "{field}: {printed}");
    }
    // Lighter fields keep working without it.
    ai_history(home)
        .args(["get", path, "-o", "title,id"])
        .assert()
        .success();
}

/// `search` reports the copy of a session `list` and `get` would open, so a
/// hit's date and position always belong to a file the user can reach.
#[test]
fn search_reports_the_copy_get_would_open() {
    let tmp = test_tempdir();
    let home = tmp.path();
    // The token lives in an old copy only; the newer copy (what `list`/`get`
    // show) does not hold it.
    let older = write_rollout(
        home,
        "2026/01/01",
        &format!("rollout-2026-01-01T10-00-00-{SESSION_ID}.jsonl"),
        &[
            session_meta_line(Value::Null),
            message_line("u1", "user", "only-in-the-old-copy-zzz"),
            message_line("a1", "assistant", "old answer"),
        ],
    );
    let past = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    fs::File::options()
        .write(true)
        .open(&older)
        .unwrap()
        .set_modified(past)
        .unwrap();
    session_with_turns(home, 2, 1, 20);

    let listed = json_lines(
        &ai_history(home)
            .args(["list", "-a", "--json", "-o", "id,modified_at,path"])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    assert_eq!(listed.len(), 1, "one row per id: {listed:?}");
    let listed = &listed[0];
    assert!(
        listed["path"].as_str().unwrap().contains("2026/03/03"),
        "{listed}"
    );
    let opened = ai_history(home)
        .args(["get", SESSION_ID, "-o", "modified_at", "--tsv"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert_eq!(
        String::from_utf8(opened).unwrap().trim(),
        listed["modified_at"].as_str().unwrap(),
        "get and list agree on the session's activity time"
    );

    // The old copy is not searched: a hit there would carry a date and a
    // position `get <id>` cannot reproduce.
    let output = ai_history(home)
        .args(["search", "only-in-the-old-copy-zzz", "-a", "--json"])
        .assert()
        .success()
        .get_output()
        .clone();
    assert!(
        output.stdout.is_empty(),
        "search must skip copies list/get do not open: {}",
        String::from_utf8_lossy(&output.stdout)
    );
}

/// A rolled Codex thread is searched as the whole chain: text that `get`
/// prints from an ancestor segment must be found by `search` and `list -q`.
/// (The single-file byte prefilters cannot stand in for the chain — that was
/// a real miss: `get --turn N` showed the record, `search` found nothing.)
#[test]
fn search_finds_ancestor_segments_of_a_rolled_codex_thread() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let child_seg = "01900002-0000-7000-8000-000000000002";
    let root_name = format!("rollout-2026-01-01T10-00-00-{SESSION_ID}.jsonl");
    let child_name = format!("rollout-2026-02-02T10-00-00-{SESSION_ID}_{child_seg}.jsonl");
    let phrase = "ancestor-only-needle-zzz";
    let root = write_rollout(
        home,
        "2026/01/01",
        &root_name,
        &[
            session_meta_line(Value::Null),
            message_line("root-1", "user", phrase),
            message_line("root-2", "assistant", "root answer"),
        ],
    );
    let cut = fs::read_to_string(&root).unwrap().len();
    let child = write_rollout(
        home,
        "2026/02/02",
        &child_name,
        &[
            session_meta_line(json!({"thread_id": SESSION_ID, "end_byte_offset": cut})),
            message_line("child-1", "user", "child question"),
            message_line("child-2", "assistant", "child answer"),
        ],
    );
    let child = child.to_str().unwrap();

    // `get` prints the ancestor's record…
    let printed = get_json(home, &[child, "--turns", "0"]);
    assert!(
        printed.iter().any(|message| message["text"] == json!(phrase)),
        "get must show the ancestor's record: {printed:?}"
    );

    // …and both query paths find it.
    let probe = ai_history(home)
        .args(["search", phrase, "-a", "--json"])
        .assert()
        .success()
        .get_output()
        .clone();
    let hits = json_lines(&probe.stdout);
    assert_eq!(
        hits.len(),
        1,
        "search must find what get prints: {hits:?}\n{}",
        String::from_utf8_lossy(&probe.stderr)
    );
    assert_eq!(hits[0]["kind"], json!("user"), "{hits:?}");
    assert_eq!(hits[0]["id"], json!(SESSION_ID), "{hits:?}");

    let listed = json_lines(
        &ai_history(home)
            .args(["list", "-q", phrase, "-a", "--json", "-o", "id"])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    assert_eq!(listed.len(), 1, "list -q must find it too: {listed:?}");
    assert_eq!(listed[0]["id"], json!(SESSION_ID), "{listed:?}");
}

/// A budget that both drops old turns and cuts the newest one names **both**
/// omissions, and following the two commands recovers the whole window.
#[test]
fn combined_budget_omissions_are_recoverable() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let path = session_with_turns(home, 8, 2, 200);
    let path = path.to_str().unwrap();
    let md = |args: &[&str]| -> String {
        String::from_utf8(
            ai_history(home)
                .args(["get", path])
                .args(args)
                .arg("--md")
                .assert()
                .success()
                .get_output()
                .stdout
                .clone(),
        )
        .unwrap()
    };

    let window = md(&["--turns", "6"]);
    // A budget that both drops old turns and cuts the newest one.
    let lines = [600usize, 800, 1000, 1200, 1500]
        .into_iter()
        .find_map(|budget| {
            let lines = json_lines(
                &ai_history(home)
                    .args([
                        "get",
                        path,
                        "--turns",
                        "6",
                        "--budget",
                        &budget.to_string(),
                        "--json",
                    ])
                    .assert()
                    .success()
                    .get_output()
                    .stdout,
            );
            (lines[0]["omitted_turns"].is_array() && lines[0]["trimmed"].is_object())
                .then_some(lines)
        })
        .unwrap_or_else(|| panic!("no budget forces both omissions on this session"));
    let diagnostic = &lines[0];
    assert_eq!(diagnostic["type"], json!("diagnostic"), "{diagnostic}");
    let omitted = diagnostic["omitted_turns"]
        .as_array()
        .unwrap_or_else(|| panic!("both omissions are named: {diagnostic}"));
    let trimmed = diagnostic["trimmed"]
        .as_object()
        .unwrap_or_else(|| panic!("the trimmed turn is named: {diagnostic}"));
    let (from, to) = (
        omitted[0].as_u64().unwrap(),
        omitted[1].as_u64().unwrap(),
    );
    let turn = trimmed["turn"].as_u64().unwrap();
    assert!(
        diagnostic["retrieve"]
            .as_str()
            .unwrap()
            .contains(&format!("--from-turn {from} --to-turn {to}")),
        "{diagnostic}"
    );
    assert!(
        trimmed["retrieve"]
            .as_str()
            .unwrap()
            .contains(&format!("--turn {turn} --full")),
        "{diagnostic}"
    );
    assert!(
        trimmed["chars"].as_u64().unwrap() > 0,
        "the trimmed turn reports what it lost: {diagnostic}"
    );

    // Following both commands brings the window back, in full.
    let recovered_dropped = md(&["--from-turn", &from.to_string(), "--to-turn", &to.to_string()]);
    let recovered_trimmed = md(&["--turn", &turn.to_string(), "--full"]);
    assert!(
        recovered_trimmed.contains(&format!("question {turn}")),
        "the cut part of the newest turn comes back: {recovered_trimmed}"
    );
    let total = recovered_dropped.chars().count() + recovered_trimmed.chars().count();
    assert!(
        total >= window.chars().count(),
        "the two commands recover the whole window ({total} < {} chars)",
        window.chars().count()
    );
}
