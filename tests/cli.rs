use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

fn ai_history() -> Command {
    let mut cmd = Command::cargo_bin("ai-history").unwrap();
    // Keep color behavior deterministic regardless of the developer's shell
    // (the repo's own NO_COLOR convention is exercised by tests/search.rs).
    cmd.env_remove("NO_COLOR");
    cmd.env_remove("AI_HISTORY_COLOR");
    cmd
}

fn fixture_path(name: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
        .display()
        .to_string()
}

fn codex_session_copy() -> (TempDir, String) {
    let tmp = TempDir::new().unwrap();
    let session_path = tmp
        .path()
        .join(".codex/sessions/2026/03/24/rollout-2026-03-24T20-43-12-codex-sess-001.jsonl");
    fs::create_dir_all(session_path.parent().unwrap()).unwrap();
    fs::copy(fixture_path("codex_session.jsonl"), &session_path).unwrap();
    (tmp, session_path.display().to_string())
}

// ─── Basic functionality ───────────────────────────────────────────

#[test]
fn version_flag() {
    ai_history()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::starts_with("ai-history "));
}

#[test]
fn help_flag() {
    ai_history()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("Usage"))
        .stdout(predicate::str::contains("list"));
}

#[test]
fn list_help() {
    ai_history()
        .args(["list", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("List sessions"));
}

#[test]
fn get_help() {
    ai_history()
        .args(["get", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Read one session transcript"));
}

#[test]
fn resume_help_includes_print() {
    ai_history()
        .args(["resume", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--print"))
        .stdout(predicate::str::contains("read-only"));
}

#[test]
fn agents_shows_builtin_agents() {
    ai_history()
        .arg("agents")
        .assert()
        .success()
        .stdout(predicate::str::contains("claude"))
        .stdout(predicate::str::contains("codex"))
        .stdout(predicate::str::contains("gemini"))
        .stdout(predicate::str::contains("copilot"))
        .stdout(predicate::str::contains("cursor"));
}

#[test]
fn agents_json() {
    let output = ai_history().args(["agents", "--json"]).assert().success();
    let stdout = String::from_utf8(output.get_output().stdout.clone()).unwrap();
    // Each line should be valid JSON
    for line in stdout.lines() {
        let parsed: serde_json::Value = serde_json::from_str(line)
            .unwrap_or_else(|e| panic!("Invalid JSON line: {e}\nLine: {line}"));
        assert!(parsed.get("id").is_some(), "JSON missing 'id' field");
        assert!(
            parsed.get("sessions").is_some(),
            "JSON missing 'sessions' field"
        );
        assert!(
            parsed.get("latest").is_some(),
            "JSON missing 'latest' field"
        );
    }
}

#[test]
fn agents_advertises_memory_for_builtin_agents_only() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    fs::write(
        home.join(".ai-historyrc"),
        "[agents.mybot]\nplugin = \"gemini\"\nfile_patterns = [\"~/.mybot/*.json\"]\n",
    )
    .unwrap();
    let output = ai_history()
        .env("HOME", &home)
        .args(["agents", "--json"])
        .assert()
        .success();
    let stdout = String::from_utf8(output.get_output().stdout.clone()).unwrap();
    let caps = |id: &str| -> Vec<String> {
        stdout
            .lines()
            .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
            .find(|v| v["id"] == id)
            .unwrap()["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c.as_str().unwrap().to_string())
            .collect()
    };
    assert!(caps("gemini").contains(&"memory".to_string()));
    assert!(!caps("mybot").contains(&"memory".to_string()));
}

#[test]
fn agents_tsv() {
    let output = ai_history().args(["agents", "--tsv"]).assert().success();
    let stdout = String::from_utf8(output.get_output().stdout.clone()).unwrap();
    for line in stdout.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        assert!(
            fields.len() >= 2,
            "TSV line should have at least 2 tab-separated fields, got: {line}"
        );
    }
}

// ─── Renamed verbs ─────────────────────────────────────────────────

#[test]
fn search_help_shows_passages() {
    ai_history()
        .args(["search", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Show matching passages"));
}

/// The fork renamed the verbs (`log`→`list`, `show`→`get`, `project`→
/// `projects`, `agent`+`list-agents`→`agents`) and kept no aliases, so the old
/// names are clap usage errors: `param_error` on stdout with exit code 2.
#[test]
fn old_command_names_are_rejected() {
    for old in ["log", "show", "project", "agent", "list-agents"] {
        let assert = ai_history()
            .args([old, "--help"])
            .assert()
            .failure()
            .code(2);
        let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
        let envelope: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap_or_else(|e| {
            panic!("`ai-history {old}` must print a JSON envelope ({e}): {stdout}")
        });
        assert_eq!(envelope["ok"], serde_json::json!(false));
        assert_eq!(envelope["error"]["type"], serde_json::json!("param_error"));
        assert!(
            envelope["error"]["message"]
                .as_str()
                .unwrap()
                .contains("unrecognized subcommand"),
            "`ai-history {old}` should name the unknown subcommand: {envelope}"
        );
    }
}

// ─── Output formats ───────────────────────────────────────────────

#[test]
fn list_tsv_output() {
    // May exit 0 (sessions found) or 1 (no sessions on CI), both are valid
    let output = ai_history()
        .args(["list", "-a", "-n", "1", "--tsv"])
        .output()
        .unwrap();
    assert!(
        output.status.success() || output.status.code() == Some(1),
        "unexpected exit code: {:?}",
        output.status
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    if !stdout.is_empty() {
        for line in stdout.lines() {
            assert!(
                line.contains('\t'),
                "TSV output should contain tabs: {line}"
            );
        }
    }
}

#[test]
fn list_json_output() {
    let output = ai_history()
        .args(["list", "-a", "-n", "1", "--json"])
        .output()
        .unwrap();
    assert!(
        output.status.success() || output.status.code() == Some(1),
        "unexpected exit code: {:?}",
        output.status
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    if !stdout.is_empty() {
        for line in stdout.lines() {
            let _: serde_json::Value = serde_json::from_str(line)
                .unwrap_or_else(|e| panic!("Invalid JSON: {e}\nLine: {line}"));
        }
    }
}

#[test]
fn list_ltsv_output() {
    let output = ai_history()
        .args(["list", "-a", "-n", "1", "--ltsv"])
        .output()
        .unwrap();
    assert!(
        output.status.success() || output.status.code() == Some(1),
        "unexpected exit code: {:?}",
        output.status
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    if !stdout.is_empty() {
        for line in stdout.lines() {
            // LTSV lines contain key:value pairs separated by tabs
            assert!(
                line.contains(':'),
                "LTSV output should contain key:value pairs: {line}"
            );
        }
    }
}

// ─── Filter options ───────────────────────────────────────────────

#[test]
fn list_nonexistent_agent_filter() {
    // An empty listing is a successful result: no rows, no envelope, and a
    // stderr hint that names the filter.
    let assert = ai_history()
        .args(["list", "-a", "--agent", "nonexistent", "-n", "1"])
        .assert()
        .success();
    let output = assert.get_output();
    assert!(
        output.stdout.is_empty(),
        "stdout must stay empty: {:?}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("No sessions matched"), "{stderr}");
    assert!(stderr.contains("--agent nonexistent"), "{stderr}");
}

#[test]
fn list_invalid_since_spec() {
    // "99y" is not a valid time spec (y suffix not supported)
    ai_history()
        .args(["list", "-a", "--since", "99y", "-n", "1"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Invalid time spec"));
}

// ─── Error handling ───────────────────────────────────────────────

#[test]
fn resume_print_outputs_command_without_executing() {
    let (_tmp, session_path) = codex_session_copy();
    ai_history()
        .args(["resume", "--print", &session_path])
        .assert()
        .success()
        .stdout(predicate::eq(
            "cd '/Users/test/api-server' && 'codex' 'resume' 'codex-sess-001'\n",
        ));
}

#[test]
fn resume_print_appends_extra_args() {
    let (_tmp, session_path) = codex_session_copy();
    ai_history()
        .args(["resume", "--print", &session_path, "--", "--model", "gpt-5"])
        .assert()
        .success()
        .stdout(predicate::eq(
            "cd '/Users/test/api-server' && 'codex' 'resume' 'codex-sess-001' '--model' 'gpt-5'\n",
        ));
}

#[test]
fn list_invalid_regex() {
    ai_history()
        .args(["list", "-a", "-q", "[invalid"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Invalid regex"));
}

// ─── Field list ───────────────────────────────────────────────────

#[test]
fn list_field_list() {
    ai_history()
        .args(["list", "--list-fields"])
        .assert()
        .success()
        .stdout(predicate::str::contains("agent"))
        .stdout(predicate::str::contains("path"))
        .stdout(predicate::str::contains("title"));
}

#[test]
fn projects_field_list() {
    ai_history()
        .args(["projects", "--list-fields"])
        .assert()
        .success()
        .stdout(predicate::str::contains("project"))
        .stdout(predicate::str::contains("agents"));
}

#[test]
fn memory_field_list() {
    ai_history()
        .args(["memory", "--list-fields"])
        .assert()
        .success()
        .stdout(predicate::str::contains("agent"))
        .stdout(predicate::str::contains("path"));
}

// ─── opencode (SQLite) ─────────────────────────────────────────────

/// Create `$HOME/.local/share/opencode/opencode.db` with one session.
fn opencode_home() -> TempDir {
    let tmp = TempDir::new().unwrap();
    // ai-history canonicalizes HOME (e.g. macOS /var -> /private/var).
    let db = fs::canonicalize(tmp.path())
        .unwrap()
        .join(".local/share/opencode/opencode.db");
    fs::create_dir_all(db.parent().unwrap()).unwrap();
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        r#"
        PRAGMA journal_mode = WAL;
        CREATE TABLE session (id TEXT PRIMARY KEY, parent_id TEXT, directory TEXT NOT NULL,
            title TEXT NOT NULL, time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL);
        CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT NOT NULL,
            time_created INTEGER NOT NULL, data TEXT NOT NULL);
        CREATE TABLE part (id TEXT PRIMARY KEY, message_id TEXT NOT NULL,
            session_id TEXT NOT NULL, data TEXT NOT NULL);
        INSERT INTO session VALUES
            ('ses_oc1', NULL, '/nonexistent/proj', 'Fix the parser', 1700000000000, 1700000100000);
        INSERT INTO message VALUES
            ('msg_1', 'ses_oc1', 1, '{"role":"user"}'),
            ('msg_2', 'ses_oc1', 2, '{"role":"assistant"}');
        INSERT INTO part VALUES
            ('prt_1', 'msg_1', 'ses_oc1', '{"type":"text","text":"please fix the parser"}'),
            ('prt_2', 'msg_2', 'ses_oc1', '{"type":"tool","state":{"output":"opencode-needle"}}'),
            ('prt_3', 'msg_2', 'ses_oc1', '{"type":"text","text":"done"}');
        "#,
    )
    .unwrap();
    tmp
}

fn ah_opencode(home: &Path) -> Command {
    let mut cmd = ai_history();
    cmd.env("HOME", home)
        .env_remove("XDG_DATA_HOME")
        .env("CLAUDE_CONFIG_DIR", "/nonexistent")
        .env("CODEX_HOME", "/nonexistent")
        .env("GEMINI_CLI_HOME", "/nonexistent")
        .env("COPILOT_HOME", "/nonexistent")
        .env("CURSOR_DATA_DIR", "/nonexistent")
        .env("GROK_HOME", "/nonexistent");
    cmd
}

// ─── Session reference from positional argument vs stdin ─────────────

#[test]
fn positional_session_ignores_piped_stdin() {
    let (_tmp, session_path) = codex_session_copy();
    ai_history()
        .args(["get", "-o", "path", &session_path])
        .write_stdin("/nonexistent/other.jsonl\n")
        .assert()
        .success()
        .stdout(format!("{session_path}\n"));
}

#[test]
fn dash_reads_session_from_stdin() {
    let (_tmp, session_path) = codex_session_copy();
    ai_history()
        .args(["get", "-o", "path", "-"])
        .write_stdin(format!("{session_path}\textra\n"))
        .assert()
        .success()
        .stdout(format!("{session_path}\n"));
}

#[test]
fn dash_with_empty_stdin_fails() {
    ai_history()
        .args(["resume", "--print", "-"])
        .write_stdin("")
        .assert()
        .failure()
        .stderr(predicate::str::contains("No session reference on stdin"));
}

#[test]
fn empty_positional_session_is_an_error() {
    for sub in [&["get", "-o", "path"][..], &["resume", "--print"][..]] {
        for empty in ["", "  "] {
            let (_tmp, session_path) = codex_session_copy();
            ai_history()
                .args(sub)
                .arg(empty)
                .write_stdin(format!("{session_path}\n"))
                .assert()
                .failure()
                .stderr(predicate::str::contains("SESSION is empty"));
        }
    }
}

// Shared-stdin tests need `sh` and the unbuffered Unix stdin reader.
#[cfg(unix)]
#[test]
fn overlong_stdin_line_is_rejected_and_fully_consumed() {
    let (_tmp, session_path) = codex_session_copy();
    let refs = TempDir::new().unwrap();
    let refs_path = refs.path().join("refs.txt");
    // A 70 KiB first line hides a valid path past the 64 KiB limit; the next
    // reader must see the second line, not the tail of the first.
    let long = format!("{}{session_path}", "x".repeat(70 * 1024));
    fs::write(&refs_path, format!("{long}\n{session_path}\n")).unwrap();

    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg("\"$0\" get -o path -; echo \"rc=$?\"; \"$0\" get -o path -")
        .arg(assert_cmd::cargo::cargo_bin("ai-history"))
        .stdin(fs::File::open(&refs_path).unwrap())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    // The first reader fails: its error envelope goes to stdout in machine
    // mode, and the second reader must still see the next line.
    assert!(
        stdout.ends_with(&format!("rc=1\n{session_path}\n")),
        "{out:?}"
    );
    assert!(stdout.contains("\"ok\":false"), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("longer than"));
}

#[test]
fn long_trailing_columns_do_not_count_against_the_ref_limit() {
    let (_tmp, session_path) = codex_session_copy();
    let transcript = "t".repeat(200 * 1024);
    ai_history()
        .args(["get", "-o", "path"])
        .write_stdin(format!("{session_path}\t{transcript}\n"))
        .assert()
        .success()
        .stdout(format!("{session_path}\n"));
}

#[test]
fn invalid_utf8_stdin_is_rejected() {
    ai_history()
        .args(["resume", "--print", "-"])
        .write_stdin(b"/tmp/rollout-\xff.jsonl\n".to_vec())
        .assert()
        .failure()
        .stderr(predicate::str::contains("not valid UTF-8"));
}

#[cfg(unix)]
#[test]
fn piped_session_ref_consumes_only_the_first_line() {
    let (_tmp1, first) = codex_session_copy();
    let (_tmp2, second) = codex_session_copy();
    let refs = TempDir::new().unwrap();
    let refs_path = refs.path().join("refs.txt");
    fs::write(&refs_path, format!("{first}\n{second}\n")).unwrap();

    // Two readers share one stdin; each must take exactly one line.
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg("\"$0\" get -o path; \"$0\" get -o path")
        .arg(assert_cmd::cargo::cargo_bin("ai-history"))
        .stdin(fs::File::open(&refs_path).unwrap())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("{first}\n{second}\n")
    );
}

#[test]
fn positional_session_does_not_wait_for_open_stdin() {
    let (_tmp, session_path) = codex_session_copy();
    let mut child = std::process::Command::new(assert_cmd::cargo::cargo_bin("ai-history"))
        .args(["get", "-o", "path", &session_path])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // Keep the write end open: a stdin-first lookup would block here.
    let _stdin = child.stdin.take();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if std::time::Instant::now() > deadline {
            child.kill().unwrap();
            panic!("ai-history get blocked on an open stdin despite a positional session");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert!(status.success());
}

fn write_codex_rollout(dir: &Path, stamp: &str, id: &str) -> String {
    fs::create_dir_all(dir).unwrap();
    let path = dir.join(format!("rollout-{stamp}-{id}.jsonl"));
    let body = format!(
        "{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\",\"cwd\":\"/tmp/proj\"}}}}\n\
         {{\"type\":\"response_item\",\"payload\":{{\"role\":\"user\",\"content\":[{{\"type\":\"input_text\",\"text\":\"hello {id}\"}}]}}}}\n"
    );
    fs::write(&path, body).unwrap();
    path.to_str().unwrap().to_string()
}

fn ah_codex(home: &Path) -> Command {
    let mut cmd = ah_opencode(home);
    cmd.env("CODEX_HOME", home.join(".codex"));
    cmd
}

fn set_mtime(path: &str, ago_secs: u64) {
    let when = std::time::SystemTime::now() - std::time::Duration::from_secs(ago_secs);
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(when)
        .unwrap();
}
#[path = "cli/memory.rs"]
mod memory;

#[test]
fn default_search_covers_tool_io_and_raw_search_covers_metadata() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let dir = home.join(".claude/projects/-tmp-proj");
    fs::create_dir_all(&dir).unwrap();
    let lines = [
        r#"{"type":"user","cwd":"/tmp/proj","message":{"role":"user","content":"run the tests"}}"#,
        r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_meta_only","name":"Bash","input":{"command":"cargo test arg-needle"}}]}}"#,
        r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_meta_only","content":"out-needle: ok"}]}}"#,
    ];
    fs::write(dir.join("s1.jsonl"), lines.join("\n") + "\n").unwrap();
    let hits = |args: &[&str]| {
        let output = ah_opencode(&home)
            .env("CLAUDE_CONFIG_DIR", home.join(".claude"))
            .args(["list", "-a", "-o", "id"])
            .args(args)
            .output()
            .unwrap();
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .any(|line| {
                // A failure writes an `ok:false` envelope to stdout in machine
                // mode; a hit is a session row.
                !line.contains("\"ok\":false") && !line.trim().is_empty()
            })
    };
    // default: messages, tool arguments and tool output, not metadata
    assert!(hits(&["-q", "run the tests"]));
    assert!(hits(&["-q", "arg-needle"]));
    assert!(hits(&["-q", "out-needle"]));
    assert!(!hits(&["-q", "toolu_meta_only"]));
    assert!(!hits(&["-q", "tool_use_id"]));
    // --raw-search: the raw file, metadata included
    assert!(hits(&["--raw-search", "-q", "toolu_meta_only"]));
    assert!(hits(&["--raw-search", "-q", "tool_use_id"]));
    // -p: user prompts only
    assert!(hits(&["-p", "-q", "run the tests"]));
    assert!(!hits(&["-p", "-q", "out-needle"]));
    // -p and --raw-search conflict
    ah_opencode(&home)
        .args(["list", "-a", "-p", "--raw-search", "-q", "x"])
        .assert()
        .failure();
}

#[test]
fn occurrence_search_reads_opencode_virtual_sessions() {
    let tmp = opencode_home();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let output = ah_opencode(&home)
        .args(["search", "parser", "-a", "--json", "--max-matches", "0"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let hits: Vec<serde_json::Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    for hit in &hits {
        assert!(matches!(hit["kind"].as_str(), Some("user" | "assistant")));
        let shown = ah_opencode(&home)
            .args([
                "get",
                hit["path"].as_str().unwrap(),
                "--at",
                hit["position"].as_str().unwrap(),
                "-C",
                "0",
                "--json",
            ])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let rows: Vec<serde_json::Value> = String::from_utf8(shown)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert!(
            rows.iter()
                .any(|r| r["selected"] == true && r["text"].as_str().unwrap().contains("parser"))
        );
    }
    assert!(!hits.is_empty());
    assert!(
        hits.iter()
            .all(|h| h["agent"] == "opencode" && h["id"] == "ses_oc1")
    );
}

#[path = "cli/discovery.rs"]
mod discovery;
#[path = "cli/get.rs"]
mod get;
#[path = "cli/providers.rs"]
mod providers;
#[path = "cli/subagents.rs"]
mod subagents;
