//! End-to-end checks for Codex rollouts under an isolated HOME.
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use assert_cmd::Command;
use serde_json::{Value, json};
use tempfile::TempDir;

const THREAD: &str = "01900001-0000-7000-8000-000000000001";
const SEGMENT: &str = "01900002-0000-7000-8000-000000000002";

fn cli(home: &Path) -> Command {
    let mut cmd = Command::cargo_bin("ai-history").unwrap();
    cmd.env("HOME", home).current_dir(home);
    for key in [
        "CODEX_HOME",
        "CLAUDE_CONFIG_DIR",
        "GEMINI_CLI_HOME",
        "COPILOT_HOME",
        "CURSOR_DATA_DIR",
        "GROK_HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
    ] {
        cmd.env_remove(key);
    }
    cmd
}

fn rows(home: &Path, args: &[&str]) -> Vec<Value> {
    let result = cli(home).args(args).arg("--json").assert().success();
    std::str::from_utf8(&result.get_output().stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn frame(bytes: &[u8]) -> Vec<u8> {
    zstd::stream::encode_all(bytes, 3).unwrap()
}

fn rollout(home: &Path, root: &str, id: &str, compressed: bool, text: &str) -> PathBuf {
    let dir = home.join(".codex").join(root);
    fs::create_dir_all(&dir).unwrap();
    let name = format!("rollout-2026-01-01T10-00-00-{id}.jsonl");
    if compressed {
        let path = dir.join(format!("{name}.zst"));
        fs::write(&path, frame(text.as_bytes())).unwrap();
        path
    } else {
        let path = dir.join(name);
        fs::write(&path, text).unwrap();
        path
    }
}

fn meta(base: Value) -> Value {
    let mut payload = json!({"id": THREAD, "cwd": "/demo/workspace"});
    if !base.is_null() {
        payload["history_base"] = base;
    }
    json!({"type": "session_meta", "payload": payload})
}

fn message(id: &str, role: &str, text: &str) -> Value {
    let part = if role == "user" {
        "input_text"
    } else {
        "output_text"
    };
    json!({"type":"response_item", "payload":{
        "type":"message", "id":id, "role":role, "content":[{"type":part, "text":text}]
    }})
}

fn jsonl(records: &[Value]) -> String {
    records.iter().map(|record| format!("{record}\n")).collect()
}

fn assert_hit(home: &Path, query: &str, expected: &str) {
    let hits = rows(home, &["search", "-a", "-p", query]);
    assert_eq!(hits.len(), 1, "query {query}: {hits:?}");
    assert_eq!(hits[0]["id"], THREAD);
    let position = hits[0]["position"].as_str().unwrap();
    let selected = rows(home, &["get", THREAD, "--at", position, "-C", "0"]);
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0]["selected"], true);
    assert_eq!(selected[0]["text"], expected);
}

// These homes have only one logical session, with at least one compressed
// segment. --index may initialize the cache, but must leave it empty.
fn assert_no_indexed_content(home: &Path) {
    let db = home.join(".ai-history/fts.db");
    if !db.exists() {
        return;
    }
    let conn =
        rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let count: i64 = conn
        .query_row(
            "SELECT (SELECT count(*) FROM files)
                  + (SELECT count(*) FROM msg)
                  + (SELECT count(*) FROM bi)",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn compressed_active_and_archived_rollouts_reach_list_search_and_raw() {
    let fixture = include_str!("fixtures/codex_session.jsonl");
    for (root, archived) in [("sessions/2026/01/01", false), ("archived_sessions", true)] {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path();
        let path = rollout(home, root, "codex-sess-001", true, fixture);
        let listed = rows(home, &["list", "-a", "-o", "id,project,archived,turns"]);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["id"], "codex-sess-001");
        assert_eq!(listed[0]["project"], "api-server");
        assert_eq!(listed[0]["archived"], archived.to_string());
        assert_eq!(listed[0]["turns"], "2");
        let first_last = rows(home, &["list", "-a", "-o", "first_prompt,last_prompt"]);
        let full = rows(home, &["get", "codex-sess-001", "--full"]);
        assert_eq!(first_last[0]["first_prompt"], full[0]["text"]);
        assert_eq!(first_last[0]["last_prompt"], full[2]["text"]);
        let active = rows(home, &["list", "-a", "--no-archived"]);
        assert_eq!(active.is_empty(), archived);
        assert_eq!(
            rows(home, &["list", "-a", "-p", "-q", "add redis"]).len(),
            1
        );

        let hits = rows(home, &["search", "-a", "redis"]);
        assert_eq!(hits.len(), 2);
        assert_eq!(rows(home, &["search", "-a", "-p", "redis"]).len(), 1);
        assert_eq!(rows(home, &["search", "-a", "--index", "redis"]), hits);
        assert_no_indexed_content(home);
        let raw = rows(
            home,
            &[
                "list",
                "-a",
                "--raw-search",
                "-q",
                "api-server",
                "-o",
                "matched",
            ],
        );
        assert_eq!(raw.len(), 1);
        assert!(raw[0]["matched"].as_str().unwrap().contains("api-server"));
        let multiline = rows(
            home,
            &[
                "list",
                "-a",
                "--raw-search",
                "-q",
                r"api-server[^\n]*\n.*response_item",
            ],
        );
        assert_eq!(multiline.len(), 1);
        cli(home)
            .args(["get", "codex-sess-001", "--raw"])
            .assert()
            .success()
            .stdout(fixture);
        assert!(!path.with_extension("").exists());
    }
}

#[test]
fn frame_boundaries_do_not_split_json_records_or_add_a_final_newline() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let text = format!(
        "{}\n{}",
        meta(Value::Null),
        message("u", "user", "跨帧提问")
    );
    let split = text.find('帧').unwrap() + 1;
    let bytes = text.as_bytes();
    let plain = rollout(home, "sessions", THREAD, false, &text);
    let hits = rows(home, &["search", "-a", "跨帧"]);
    assert_eq!(hits.len(), 1);
    let position = hits[0]["position"].as_str().unwrap();
    let packed = [frame(&bytes[..split]), frame(&bytes[split..])].concat();
    fs::write(plain.with_extension("jsonl.zst"), packed).unwrap();
    fs::remove_file(plain).unwrap();
    let old_hit = rows(home, &["get", THREAD, "--at", position, "-C", "0"]);
    assert_eq!(old_hit[0]["text"], "跨帧提问");
    assert_hit(home, "跨帧", "跨帧提问");
    cli(home)
        .args(["get", THREAD, "--raw"])
        .assert()
        .success()
        .stdout(text);
}

#[test]
fn mixed_rollouts_cut_the_parent_at_a_decoded_byte_offset() {
    for (parent_zst, child_zst) in [(true, false), (false, true), (true, true)] {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path();
        let prefix = jsonl(&[
            meta(Value::Null),
            message("root", "user", "起点 parent prompt"),
            message("reply", "assistant", "parent reply"),
        ]);
        let parent = format!("{prefix}{}\n", message("old", "user", "discarded tail"));
        rollout(home, "archived_sessions", THREAD, parent_zst, &parent);

        let child = jsonl(&[
            meta(json!({"thread_id": THREAD, "end_byte_offset": prefix.len()})),
            message("child", "user", "second prompt"),
            json!({"type":"compacted","payload":{"replacement_history":[
                message("orphan", "user", "snapshot only")["payload"]
            ]}}),
            message("answer", "assistant", "second reply"),
        ]);
        let child_path = rollout(
            home,
            "sessions/2026/01/02",
            &format!("{THREAD}_{SEGMENT}"),
            child_zst,
            &child,
        );
        // Compressing an older segment can give it the newest mtime.
        fs::File::open(&child_path)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH)
            .unwrap();
        let listed = rows(home, &["list", "-a", "-o", "id,path,turns"]);
        assert_eq!(listed.len(), 1);
        let child_path = child_path.canonicalize().unwrap();
        assert_eq!(listed[0]["path"], child_path.to_str().unwrap());
        assert_eq!(listed[0]["turns"], "2");
        let all = rows(home, &["get", THREAD, "--full"]);
        let texts: Vec<_> = all.iter().map(|m| m["text"].as_str().unwrap()).collect();
        assert_eq!(
            texts,
            [
                "起点 parent prompt",
                "parent reply",
                "second prompt",
                "second reply"
            ]
        );
        assert_eq!(rows(home, &["get", THREAD, "--turn", "1"]), all[..2]);
        assert_eq!(rows(home, &["get", THREAD, "--turns", "1"]), all[2..]);
        assert_eq!(rows(home, &["get", THREAD, "--tail", "3"]), all[1..]);
        let outline = rows(home, &["get", THREAD, "--outline"]);
        assert_eq!(outline.len(), 2);
        assert_eq!(outline[0]["user"]["text"], "起点 parent prompt");
        assert_eq!(outline[1]["assistant"]["text"], "second reply");
        assert_hit(home, "起点", "起点 parent prompt");
        assert_hit(home, "second prompt", "second prompt");
        let scanned = rows(home, &["search", "-a", "prompt"]);
        assert_eq!(scanned.len(), 2);
        assert_eq!(rows(home, &["search", "-a", "--index", "prompt"]), scanned);
        assert_no_indexed_content(home);
        assert!(rows(home, &["search", "-a", "discarded tail|snapshot only"]).is_empty());
        assert!(rows(home, &["list", "-a", "-q", "discarded tail|snapshot only"]).is_empty());
    }
}

#[test]
fn compressed_compaction_restores_only_missing_prompts() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let retained = message("kept", "user", "retained prompt");
    let body = jsonl(&[
        meta(json!({"thread_id": THREAD, "end_byte_offset": 1000})),
        json!({"type":"compacted","payload":{"replacement_history":[
            message("superseded", "user", "stale prompt")["payload"]
        ]}}),
        retained.clone(),
        json!({"type":"compacted","payload":{"replacement_history":[
            message("missing", "user", "recovered prompt")["payload"],
            retained["payload"],
            message("dropped", "assistant", "snapshot answer")["payload"]
        ]}}),
        message("answer", "assistant", "real answer"),
    ]);
    rollout(
        home,
        "sessions",
        &format!("{THREAD}_{SEGMENT}"),
        true,
        &body,
    );
    let all = rows(home, &["get", THREAD, "--full"]);
    let texts: Vec<_> = all.iter().map(|m| m["text"].as_str().unwrap()).collect();
    assert_eq!(
        texts,
        ["recovered prompt", "retained prompt", "real answer"]
    );
    assert_eq!(rows(home, &["get", THREAD, "--tail", "3"]), all);
    assert!(rows(home, &["search", "-a", "stale prompt"]).is_empty());
    assert_hit(home, "recovered prompt", "recovered prompt");
    assert_hit(home, "retained prompt", "retained prompt");
}

#[test]
fn a_later_compressed_copy_does_not_hide_or_duplicate_the_plain_rollout() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let body = include_str!("fixtures/codex_session.jsonl");
    let plain = rollout(home, "sessions", "codex-sess-001", false, body);
    fs::File::open(&plain)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH)
        .unwrap();
    rollout(home, "sessions", "codex-sess-001", true, body);
    let path = plain.canonicalize().unwrap().to_string_lossy().into_owned();
    for args in [
        vec!["list", "-a", "-o", "path"],
        vec!["search", "-a", "add redis"],
    ] {
        let found = rows(home, &args);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["path"], path);
    }
    cli(home)
        .args(["get", "codex-sess-001", "-o", "path"])
        .assert()
        .success()
        .stdout(format!("{path}\n"));

    // The plain file may exist before the first complete line has been written.
    fs::write(plain, b"").unwrap();
    let listed = rows(home, &["list", "-a", "-o", "path"]);
    assert_eq!(listed, [json!({"path":format!("{path}.zst")})]);
    let restored = rows(home, &["search", "-a", "add redis"]);
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0]["path"], format!("{path}.zst"));
}

#[test]
fn corrupt_zstd_is_isolated_and_explicit_reads_fail() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let body = include_str!("fixtures/codex_session.jsonl");
    let good = rollout(home, "sessions", "codex-sess-001", true, body);
    let bad = good.with_file_name("damaged.jsonl.zst");
    fs::write(&bad, b"not a zstd frame").unwrap();
    let listed = rows(home, &["list", "-a", "-o", "id"]);
    assert_eq!(listed, [json!({"id":"codex-sess-001"})]);
    assert_eq!(rows(home, &["search", "-a", "add redis"]).len(), 1);
    for format in ["--raw", "--json"] {
        cli(home)
            .arg("get")
            .arg(&bad)
            .arg(format)
            .assert()
            .failure();
    }
}

#[test]
fn damaged_later_frame_is_reported_instead_of_returning_a_partial_transcript() {
    let tmp = TempDir::new().unwrap();
    let body = jsonl(&[meta(Value::Null), message("u", "user", "first frame")]);
    let path = rollout(tmp.path(), "sessions", THREAD, true, &body);
    let mut bytes = fs::read(&path).unwrap();
    let mut suffix = frame(jsonl(&[message("a", "assistant", "last frame")]).as_bytes());
    suffix.pop();
    bytes.extend(suffix);
    fs::write(&path, bytes).unwrap();
    for args in [
        vec!["--json", "--full"],
        vec!["--pretty"],
        vec!["--outline", "--json"],
        vec!["-o", "turns"],
    ] {
        let failed = cli(tmp.path())
            .arg("get")
            .arg(&path)
            .args(&args)
            .assert()
            .failure();
        let stdout = &failed.get_output().stdout;
        // Piped failures always have one JSON envelope, even in pretty mode.
        let error: Value = serde_json::from_slice(stdout).unwrap();
        assert_eq!(error["ok"], false);
        assert!(
            error["error"]["message"]
                .as_str()
                .unwrap()
                .contains("incomplete frame")
        );
    }
    cli(tmp.path())
        .arg("get")
        .arg(&path)
        .arg("--raw")
        .assert()
        .failure();
}

#[test]
fn codex_wrapped_requests_are_searchable_without_their_instructions() {
    for compressed in [false, true] {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path();
        let body = jsonl(&[
            meta(Value::Null),
            message(
                "a",
                "user",
                "# AGENTS.md instructions\n<INSTRUCTIONS>privatehint</INSTRUCTIONS>",
            ),
            message(
                "b",
                "user",
                "<environment_context>privatehint</environment_context>",
            ),
            message(
                "c",
                "user",
                "<recommended_plugins>privatehint</recommended_plugins>",
            ),
            message("d", "user", "# 任务标题\n\n## 背景\n整理目录"),
            message(
                "e",
                "user",
                "<chat-source>privatehint</chat-source>\n<chat-transport>privatehint</chat-transport>\n核对目录",
            ),
            message("f", "user", "<system>privatehint</system>\n检查链接"),
            message(
                "g",
                "user",
                "<codex_delegation><role>privatehint</role><input>复核排版</input></codex_delegation>",
            ),
            message(
                "h",
                "user",
                "# Files mentioned by the user:\nprivatehint\n## My request for Codex:\n归档结果",
            ),
        ]);
        rollout(home, "sessions", THREAD, compressed, &body);
        let all = rows(home, &["get", THREAD, "--full"]);
        let prompts = [
            "# 任务标题\n\n## 背景\n整理目录",
            "核对目录",
            "检查链接",
            "复核排版",
            "归档结果",
        ];
        assert_eq!(
            all.iter()
                .map(|m| m["text"].as_str().unwrap())
                .collect::<Vec<_>>(),
            prompts
        );
        assert_eq!(
            rows(home, &["get", THREAD, "--outline"]).len(),
            prompts.len()
        );
        for (query, text) in ["整理目录", "核对目录", "检查链接", "复核排版", "归档结果"]
            .iter()
            .zip(prompts)
        {
            assert_hit(home, query, text);
            assert_eq!(rows(home, &["list", "-a", "-q", query]).len(), 1);
            assert_eq!(
                rows(home, &["search", "-a", "--index", "-p", query]).len(),
                1
            );
        }
        assert!(rows(home, &["search", "-a", "--index", "privatehint"]).is_empty());
        assert!(rows(home, &["list", "-a", "-p", "-q", "privatehint"]).is_empty());
    }
}

#[test]
fn repeated_snapshot_questions_do_not_collapse_into_an_answer() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let body = jsonl(&[
        meta(json!({"thread_id":"missing"})),
        json!({"type":"compacted","payload":{"replacement_history":[
            message("q1", "user", "repeatme")["payload"],
            message("q2", "user", "repeatme")["payload"],
            message("q3", "user", "oldwording")["payload"]
        ]}}),
        message("a1", "assistant", "repeatme"),
        message("q3", "user", "newwording"),
    ]);
    rollout(home, "sessions", THREAD, true, &body);
    assert_eq!(rows(home, &["get", THREAD, "--full"]).len(), 4);
    assert_eq!(rows(home, &["search", "-a", "-p", "repeatme"]).len(), 2);
    assert!(rows(home, &["search", "-a", "oldwording"]).is_empty());
    assert_hit(home, "newwording", "newwording");
}

#[test]
fn header_only_copy_does_not_mask_a_complete_segment() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let prefix = jsonl(&[meta(Value::Null), message("start", "user", "startpoint")]);
    rollout(home, "sessions", THREAD, true, &prefix);
    rollout(
        home,
        "sessions",
        THREAD,
        false,
        &jsonl(&[meta(Value::Null)]),
    );
    assert_hit(home, "startpoint", "startpoint");
    let body = jsonl(&[
        meta(json!({"thread_id":THREAD, "end_byte_offset":prefix.len()})),
        message("end", "user", "endpoint"),
    ]);
    rollout(
        home,
        "sessions",
        &format!("{THREAD}_{SEGMENT}"),
        false,
        &body,
    );
    assert_hit(home, "startpoint", "startpoint");
    assert_eq!(rows(home, &["search", "-a", "--index", "point"]).len(), 2);
    assert_no_indexed_content(home);
}

#[test]
fn context_only_plain_file_cannot_hide_packed_messages() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let mut records = vec![
        meta(Value::Null),
        message(
            "ctx",
            "user",
            "<environment_context>metadata</environment_context>",
        ),
        message("rules", "developer", "rules"),
    ];
    rollout(home, "sessions", THREAD, false, &jsonl(&records));
    records.push(message("request", "user", "packedrequest"));
    rollout(home, "sessions", THREAD, true, &jsonl(&records));
    assert_hit(home, "packedrequest", "packedrequest");
}

#[test]
fn escaped_json_discriminators_work_for_search_and_rendering() {
    for packed in [false, true] {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path();
        let body = jsonl(&[meta(Value::Null), message("u", "user", "escapedprobe")])
            .replace("response_item", r"response\u005fitem")
            .replace("user", r"us\u0065r");
        rollout(home, "sessions", THREAD, packed, &body);
        assert_hit(home, "escapedprobe", "escapedprobe");
        assert_eq!(rows(home, &["get", THREAD, "--turns", "1"]).len(), 1);
        assert_eq!(
            rows(home, &["list", "-a", "-p", "-q", "escapedprobe"]).len(),
            1
        );
    }
}

#[test]
fn human_views_keep_terminal_controls_out_of_headers_and_previews() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let mut header = meta(Value::Null);
    header["payload"]["id"] = json!("id\x1b[1J");
    let mut request = message("u", "user", "start\x1b[2Jfinish");
    request["timestamp"] = json!("time\x1b[3J");
    let body = jsonl(&[header, request]);
    let path = rollout(home, "sessions", THREAD, true, &body);
    let path = path.to_str().unwrap();
    for format in ["--md", "--pretty"] {
        for outline in [false, true] {
            let mut cmd = cli(home);
            cmd.args(["get", path, format, "--no-color"]);
            if outline {
                cmd.arg("--outline");
            }
            let result = cmd.assert().success();
            let text = std::str::from_utf8(&result.get_output().stdout).unwrap();
            assert!(!text.contains('\x1b'));
            assert!(text.contains("startfinish"));
        }
    }
    let transcript = rows(home, &["get", path]);
    assert_eq!(transcript[0]["text"], "start\x1b[2Jfinish");
}

#[test]
fn filtered_codex_context_requires_explicit_raw_output() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let body = jsonl(&[
        meta(Value::Null),
        message(
            "context",
            "user",
            "<environment_context>details</environment_context>",
        ),
    ]);
    rollout(home, "sessions", THREAD, true, &body);
    cli(home)
        .args(["get", THREAD, "--pretty"])
        .assert()
        .success()
        .stdout("");
    cli(home)
        .args(["get", THREAD, "--raw"])
        .assert()
        .success()
        .stdout(body);
}

#[path = "codex_compressed/search.rs"]
mod search;
