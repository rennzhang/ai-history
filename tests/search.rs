use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use tempfile::TempDir;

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
    ] {
        cmd.env_remove(var);
    }
    cmd
}

fn write_session(home: &Path, id: &str, cwd: &Path, texts: &[Value]) -> String {
    let path = home.join(format!(".claude/projects/test/{id}.jsonl"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut lines = vec![
        json!({"type":"user", "sessionId":id, "cwd":cwd,
        "message":{"role":"user", "content":"start"}})
        .to_string(),
    ];
    lines.extend(texts.iter().map(Value::to_string));
    fs::write(&path, lines.join("\n")).unwrap();
    path.to_str().unwrap().to_owned()
}

fn fixture() -> TempDir {
    let tmp = test_tempdir();
    write_session(
        tmp.path(),
        "one",
        tmp.path(),
        &[
            json!({"type":"user","message":{"role":"user","content":"認証 needle twice NEEDLE"}}),
            json!({"type":"assistant","message":{"content":[
                {"type":"text","text":"answer needle"},
                {"type":"text","text":"second block needle"},
                {"type":"tool_use","id":"metadata-secret","name":"Bash","input":{"command":"echo needle"}}
            ]}}),
            json!({"type":"user","message":{"content":[{"type":"tool_result","content":"output needle"}]}}),
            json!({"type":"system","content":"metadata-secret"}),
        ],
    );
    tmp
}

fn search(home: &Path, args: &[&str]) -> Vec<Value> {
    let out = ai_history(home)
        .arg("search")
        .args(args)
        .arg("--json")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn search_enumerates_all_occurrences_but_log_still_lists_sessions() {
    let tmp = fixture();
    // The default kinds are the conversation itself: the two prompts and the
    // two assistant blocks. Tool input/output stay out unless asked for.
    let hits = search(tmp.path(), &["needle"]);
    assert_eq!(hits.len(), 4);
    assert!(hits.iter().all(|h| h["id"] == "one"));
    assert_eq!(
        hits.iter()
            .map(|h| h["kind"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["user", "user", "assistant", "assistant"]
    );
    assert_eq!(hits[0]["text_index"], hits[1]["text_index"]);
    assert_eq!(hits[0]["match_start"], "認証 ".len());
    assert_eq!(hits[1]["match_start"], "認証 needle twice ".len());
    assert_eq!(
        hits,
        search(tmp.path(), &["needle", "--kind", "user,assistant"])
    );
    // An explicit `--kind` is what reaches the tool records.
    let with_tools = search(
        tmp.path(),
        &["needle", "--kind", "user,assistant,tool-input,tool-output"],
    );
    assert_eq!(with_tools.len(), 6, "{with_tools:?}");
    assert!(
        with_tools[4]["snippet"]
            .as_str()
            .unwrap()
            .contains("echo needle")
    );
    assert!(
        with_tools[5]["snippet"]
            .as_str()
            .unwrap()
            .contains("output needle")
    );
    let out = ai_history(tmp.path())
        .args(["list", "-q", "needle", "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert_eq!(String::from_utf8(out).unwrap().lines().count(), 1);
    assert_eq!(hits, search(tmp.path(), &["-q", "needle"]));
    assert_eq!(hits, {
        let out = ai_history(tmp.path())
            .args(["-q", "needle", "search", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect::<Vec<Value>>()
    });
}

#[test]
fn search_prompt_only_and_metadata_exclusion() {
    let tmp = fixture();
    assert_eq!(search(tmp.path(), &["needle", "-p"]).len(), 2);
    assert!(search(tmp.path(), &["metadata-secret"]).is_empty());
    assert!(search(tmp.path(), &["missing"]).is_empty());
    assert_eq!(search(tmp.path(), &["(?-i)NEEDLE"]).len(), 1);
}

#[test]
fn search_limits_occurrences_and_snippet_size() {
    let tmp = fixture();
    assert_eq!(
        search(tmp.path(), &["needle", "--max-matches", "2"]).len(),
        2
    );
    assert_eq!(
        search(tmp.path(), &["needle", "--max-matches", "0"]).len(),
        4
    );
    assert_eq!(
        search(
            tmp.path(),
            &[
                "needle",
                "--max-matches",
                "0",
                "--kind",
                "user,assistant,tool-input,tool-output"
            ]
        )
        .len(),
        6
    );
    let long = format!("認証{}", "あ".repeat(5000));
    write_session(
        tmp.path(),
        "long",
        tmp.path(),
        &[json!({"type":"assistant","message":{"content":long}})],
    );
    let hits = search(tmp.path(), &["認証あ+", "--snippet-length", "12"]);
    assert_eq!(hits.len(), 1);
    assert!(hits[0]["snippet"].as_str().unwrap().chars().count() <= 12);
    assert_eq!(hits[0]["match_end"], long.len());
}

#[test]
fn search_zero_width_is_bounded_and_skips_empty_fragments() {
    let tmp = test_tempdir();
    write_session(
        tmp.path(),
        "one",
        tmp.path(),
        &[json!({"type":"assistant","message":{"content":[
            {"type":"text","text":""}, {"type":"text","text":"あいう"}
        ]}})],
    );
    assert!(search(tmp.path(), &["^$"]).is_empty());
    let hits = search(tmp.path(), &["^", "--max-matches", "0"]);
    assert_eq!(hits.len(), 2); // start, あいう
    assert!(
        hits.iter()
            .all(|h| h["match_start"] == 0 && h["match_end"] == 0)
    );
}

#[test]
fn search_filters_and_session_order() {
    let tmp = fixture();
    let elsewhere = tmp.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    let path = write_session(
        tmp.path(),
        "older",
        &elsewhere,
        &[json!({"type":"user","message":{"content":"needle older"}})],
    );
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))
        .unwrap();
    assert_eq!(search(tmp.path(), &["needle"]).len(), 4);
    let hits = search(tmp.path(), &["needle", "-a"]);
    assert_eq!(hits.len(), 5);
    assert_eq!(hits.last().unwrap()["id"], "older");
    assert_eq!(
        search(tmp.path(), &["needle", "-d", elsewhere.to_str().unwrap()]).len(),
        1
    );
    assert_eq!(
        search(tmp.path(), &["needle", "-a", "--since", "30m"]).len(),
        5
    ); // m = months, not minutes
    assert_eq!(
        search(tmp.path(), &["needle", "-a", "--agent", "codex"]).len(),
        0
    );
    assert_eq!(search(tmp.path(), &["needle", "-a", "-n", "1"]).len(), 4);
    assert_eq!(
        search(tmp.path(), &["needle", "-a", "--max-matches", "1"])[0]["id"],
        "one"
    );
}

#[test]
fn search_rejects_invalid_and_unsupported_options() {
    let tmp = test_tempdir();
    for args in [
        vec![],
        vec![""],
        vec!["["],
        vec!["x", "-q", "y"],
        vec!["x", "--raw-search"],
        vec!["x", "-i", "--json"],
        vec!["x", "--snippet-length", "0"],
        vec!["x", "--json", "--tsv"],
        vec!["x", "--remote", "missing"],
    ] {
        ai_history(tmp.path())
            .arg("search")
            .args(args)
            .assert()
            .failure();
    }
    ai_history(tmp.path())
        .args(["search", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Show matching passages"));
    ai_history(tmp.path())
        .args(["man", "search"])
        .assert()
        .success()
        .stdout(predicate::str::contains("ai-history-search"));
    ai_history(tmp.path())
        .args(["completion", "zsh"])
        .assert()
        .success()
        .stdout(predicate::str::contains("search"));
}

#[test]
fn search_tsv_escapes_multiline_text_and_backslashes() {
    let tmp = test_tempdir();
    write_session(
        tmp.path(),
        "one",
        tmp.path(),
        &[json!({"type":"user","message":{"content":"needle\nnext\twith\\literal"}})],
    );
    let output = ai_history(tmp.path())
        .args(["search", "needle"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let output = String::from_utf8(output).unwrap();
    let rows: Vec<_> = output.lines().collect();
    assert_eq!(rows.len(), 1);
    let cols: Vec<_> = rows[0].split('\t').collect();
    assert_eq!(cols.len(), 11);
    assert_eq!(cols[8], "user");
    assert!(cols[9].starts_with("v1:"));
    assert_eq!(cols[7], "needle\\nnext\\twith\\\\literal");
    // `context` is appended after the legacy columns and names the session.
    assert!(cols[10].starts_with("claude  "), "{:?}", cols[10]);
    assert!(Path::new(cols[0]).is_file());
}

#[test]
fn search_empty_home_is_success() {
    let tmp = test_tempdir();
    assert!(search(tmp.path(), &["needle", "-a"]).is_empty());
}

#[test]
fn search_order_is_deterministic_at_the_limit_for_equal_session_dates() {
    let tmp = test_tempdir();
    let mut paths = Vec::new();
    for id in ["z", "a", "b"] {
        paths.push(write_session(
            tmp.path(),
            id,
            tmp.path(),
            &[json!({"type":"user", "message":{"content":"needle needle"}})],
        ));
    }
    let when = std::time::SystemTime::now() - std::time::Duration::from_secs(86400);
    for path in paths {
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }
    let all = search(tmp.path(), &["needle", "--max-matches", "0"]);
    assert_eq!(all.len(), 6);
    assert_eq!(all[0]["id"], "a");
    assert_eq!(all[2]["id"], "b");
    assert_eq!(all[4]["id"], "z");
    assert_eq!(
        search(tmp.path(), &["needle", "--max-matches", "3"]),
        all[..3]
    );
    assert!(search(tmp.path(), &["needle", "--since", "1h"]).is_empty());
    assert_eq!(search(tmp.path(), &["needle", "--until", "1h"]).len(), 6);
}

#[test]
fn search_default_cap_is_one_hundred_occurrences() {
    let tmp = test_tempdir();
    write_session(
        tmp.path(),
        "many",
        tmp.path(),
        &[json!({"type":"user", "message":{"content":"needle ".repeat(120)}})],
    );
    assert_eq!(search(tmp.path(), &["needle"]).len(), 100);
    assert_eq!(
        search(tmp.path(), &["needle", "--max-matches", "0"]).len(),
        120
    );
}

#[path = "search/navigation.rs"]
mod navigation;

#[path = "search/terminal.rs"]
mod terminal;
