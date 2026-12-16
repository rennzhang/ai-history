use std::fs;
use std::path::Path;

use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::{Value, json};
use tempfile::TempDir;

fn cli(home: &Path) -> Command {
    let mut cmd = Command::cargo_bin("ai-history").unwrap();
    cmd.env("HOME", home).current_dir(home);
    for key in [
        "CODEX_HOME",
        "COPILOT_HOME",
        "GEMINI_CLI_HOME",
        "CLAUDE_CONFIG_DIR",
        "CURSOR_DATA_DIR",
        "GROK_HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "AI_HISTORY_COLOR",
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

fn overlapping_sessions() -> TempDir {
    let tmp = TempDir::new().unwrap();
    let codex = tmp.path().join(".codex/sessions");
    let copilot = tmp.path().join(".copilot/session-state/codex-sess-001");
    fs::create_dir_all(&codex).unwrap();
    fs::create_dir_all(&copilot).unwrap();
    for name in ["one.jsonl", "copy.jsonl"] {
        fs::write(
            codex.join(name),
            include_str!("fixtures/codex_session.jsonl"),
        )
        .unwrap();
    }
    fs::write(
        copilot.join("workspace.yaml"),
        "id: codex-sess-001\ncwd: /Users/test/api-server\n",
    )
    .unwrap();
    fs::write(
        copilot.join("events.jsonl"),
        json!({"type":"user.message","data":{"content":"add redis for copilot"}}).to_string(),
    )
    .unwrap();
    tmp
}

#[test]
fn identity_is_scoped_to_the_agent_in_list_search_and_stats() {
    let tmp = overlapping_sessions();
    let home = tmp.path();
    cli(home)
        .args(["list", "-a", "-o", "id"])
        .assert()
        .success()
        .stdout("codex-sess-001\ncodex-sess-001\n");
    for args in [
        vec!["list", "-a", "-q", "redis"],
        vec!["search", "-a", "-p", "redis"],
        vec!["search", "-a", "-p", "redis", "--index"],
    ] {
        let hits = rows(home, &args);
        let mut agents: Vec<_> = hits.iter().map(|v| v["agent"].as_str().unwrap()).collect();
        agents.sort_unstable();
        assert_eq!(agents, ["codex", "copilot"]);
        for agent in agents {
            let mut scoped = args.clone();
            scoped.extend(["--agent", agent]);
            assert_eq!(rows(home, &scoped).len(), 1);
        }
    }
    let stats = rows(home, &["agents", "-a"]);
    for agent in ["codex", "copilot"] {
        let stat = stats.iter().find(|v| v["id"] == agent).unwrap();
        assert_eq!(stat["sessions"], 1);
    }
    cli(home)
        .args(["projects", "-a", "-o", "project,session_count", "--tsv"])
        .assert()
        .success()
        .stdout("api-server\t2\n");
}

#[test]
fn ambiguous_references_require_an_agent_or_path() {
    let tmp = overlapping_sessions();
    let home = tmp.path();
    for id in ["codex-sess-001", "codex-sess"] {
        let result = cli(home).args(["get", id, "--json"]).assert().code(5);
        let err: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
        assert_eq!(err["error"]["type"], "conflict");
        cli(home).args(["resume", "--print", id]).assert().code(5);
        for agent in ["codex", "copilot"] {
            cli(home)
                .args(["get", id, "-o", "agent", "--agent", agent])
                .assert()
                .success()
                .stdout(format!("{agent}\n"));
            cli(home)
                .args(["resume", "--print", id, "--agent", agent])
                .assert()
                .success()
                .stdout(predicate::str::contains(format!("'{agent}'")));
        }
    }
    for hit in rows(home, &["search", "-a", "-p", "redis"]) {
        cli(home)
            .args([
                "get",
                hit["path"].as_str().unwrap(),
                "--at",
                hit["position"].as_str().unwrap(),
                "--json",
            ])
            .assert()
            .success()
            .stdout(predicate::str::contains("redis"));
    }
}

#[test]
fn search_hints_open_the_right_agent_even_with_one_visible_hit() {
    let tmp = overlapping_sessions();
    let home = tmp.path();
    for agent in ["copilot", "codex"] {
        let result = cli(home)
            .args([
                "search", "-a", "-p", "redis", "--format", "pretty", "--agent", agent,
            ])
            .assert()
            .success();
        let output = std::str::from_utf8(&result.get_output().stdout).unwrap();
        let (_, command) = output.split_once("展开：ai-history ").unwrap();
        let hint = command.lines().next().unwrap();
        assert!(hint.contains(&format!("--agent {agent}")));
        cli(home)
            .args(hint.split_whitespace())
            .arg("--json")
            .assert()
            .success()
            .stdout(predicate::str::contains("redis"));
    }
}

#[cfg(unix)]
#[test]
fn running_state_belongs_to_the_agent_holding_the_lock() {
    let tmp = overlapping_sessions();
    let home = tmp.path();
    let pid = std::process::id();
    let dir = home.join(".copilot/session-state/codex-sess-001");
    fs::write(dir.join(format!("inuse.{pid}.lock")), "").unwrap();
    cli(home)
        .args(["list", "-a", "--running", "-o", "agent,pid"])
        .assert()
        .success()
        .stdout(format!("copilot\t{pid}\n"));
    cli(home)
        .args([
            "get",
            "codex-sess-001",
            "--agent",
            "codex",
            "-o",
            "running,pid",
        ])
        .assert()
        .success()
        .stdout("false\t\n");
}

#[test]
fn configured_agents_sharing_one_parser_remain_distinct() {
    let tmp = overlapping_sessions();
    let home = tmp.path();
    fs::create_dir(home.join(".custom")).unwrap();
    fs::write(
        home.join(".ai-historyrc"),
        r#"[agents.custom]
plugin = "codex"
file_patterns = ["~/.custom/*.jsonl"]
"#,
    )
    .unwrap();
    fs::write(
        home.join(".custom/extra.jsonl"),
        include_str!("fixtures/codex_session.jsonl"),
    )
    .unwrap();
    assert_eq!(rows(home, &["search", "-a", "-p", "redis"]).len(), 3);
    cli(home)
        .args(["get", "codex-sess-001", "--agent", "custom", "-o", "agent"])
        .assert()
        .success()
        .stdout("custom\n");
}

#[test]
fn omp_search_preserves_escaped_roles_and_positions_after_tools() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let dir = home.join(".omp/agent/sessions/demo");
    fs::create_dir_all(&dir).unwrap();
    let data = r#"{"type":"session","id":"example","cwd":"/demo"}
{"type":"message","message":{"role":"toolResult","content":[{"type":"text","text":"needle"}]}}
{"type":"message","message":{"r\u006fle":"user","content":[{"type":"text","text":"\u006eeedle"}]}}"#;
    fs::write(dir.join("2026-01-01T12-00-00-000Z_example.jsonl"), data).unwrap();
    let hits = rows(home, &["search", "-a", "needle"]);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["text_index"], 2);
    assert_eq!(hits[0]["kind"], "user");
    assert_eq!(rows(home, &["search", "-a", "--index", "needle"]), hits);
    let tools = rows(home, &["search", "-a", "--kind", "tool-output", "needle"]);
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["text_index"], 1);
}

#[test]
fn omp_siblings_sharing_the_parent_id_remain_searchable() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let stem = "2026-01-01T12-00-00-000Z_parent";
    let children = home.join(".omp/agent/sessions/demo").join(stem);
    fs::create_dir_all(&children).unwrap();
    let write = |path: &Path, id: &str, prompt: &str| {
        let meta = json!({"type":"session","id":id,"cwd":"/demo"});
        let msg = json!({"type":"message","message":{
            "role":"user","content":[{"type":"text","text":prompt}]
        }});
        fs::write(path, format!("{meta}\n{msg}\n")).unwrap();
    };
    let copy = home.join(".omp/agent/sessions/copy").join(stem);
    fs::create_dir_all(&copy).unwrap();
    for dir in [&children, &copy] {
        write(&dir.with_extension("jsonl"), "parent", "main topic");
        write(&dir.join("Explore.jsonl"), "parent", "explore topic");
    }
    write(&children.join("Review.jsonl"), "parent", "review topic");

    assert_eq!(rows(home, &["list", "-a"]).len(), 1);
    let all = rows(home, &["list", "-a", "--subagents", "-o", "id,parent_id"]);
    assert_eq!(all.len(), 3);
    assert_eq!(all.iter().filter(|s| s["parent_id"] == "parent").count(), 2);
    cli(home)
        .args(["get", "parent", "--agent", "omp", "-o", "first_prompt"])
        .assert()
        .success()
        .stdout("main topic\n");
    cli(home)
        .args([
            "projects",
            "-a",
            "--subagents",
            "-o",
            "project,session_count",
            "--tsv",
        ])
        .assert()
        .success()
        .stdout("demo\t3\n");
    for query in ["explore", "review"] {
        let mut args = vec!["search", "-a", "--subagents", "-p", query];
        let hits = rows(home, &args);
        assert_eq!(hits.len(), 1);
        args.push("--index");
        assert_eq!(rows(home, &args), hits);
        let selected = rows(
            home,
            &[
                "get",
                hits[0]["path"].as_str().unwrap(),
                "--at",
                hits[0]["position"].as_str().unwrap(),
                "-C",
                "0",
            ],
        );
        assert_eq!(selected[0]["text"], format!("{query} topic"));
    }

    for name in ["Test.jsonl", "Build.jsonl"] {
        write(&children.join(name), "shared", "another topic");
    }
    cli(home)
        .args(["get", "shared", "--agent", "omp", "--json"])
        .assert()
        .code(5);
}

#[test]
fn agy_native_and_t3_search_by_workspace() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let project = home.join("demo project");
    fs::create_dir(&project).unwrap();
    for (root, id) in [
        (".gemini/antigravity-cli", "native"),
        (
            ".t3/userdata/providers/antigravity/demo/antigravity-acp",
            "t3",
        ),
    ] {
        let base = home.join(root);
        let logs = base.join(format!("brain/{id}/.system_generated/logs"));
        fs::create_dir_all(&logs).unwrap();
        let message = json!({
            "source": "USER_EXPLICIT",
            "type": "USER_INPUT",
            "content": "<user_request>sample</user_request>"
        });
        fs::write(logs.join("transcript.jsonl"), message.to_string()).unwrap();
        let db = rusqlite::Connection::open(base.join("conversation_summaries.db")).unwrap();
        db.execute_batch(
            "CREATE TABLE conversation_summaries(conversation_id TEXT, workspace_uris TEXT)",
        )
        .unwrap();
        let project_uri = format!("file://{}/demo%20project", home.display());
        let uris = if id == "t3" {
            json!([
                format!("file://{}/.t3/userdata/cache", home.display()),
                project_uri
            ])
        } else {
            json!([project_uri])
        };
        db.execute(
            "INSERT INTO conversation_summaries VALUES (?1, ?2)",
            [id, &uris.to_string()],
        )
        .unwrap();
    }
    assert_eq!(rows(&home, &["list", "--agent", "agy"]).len(), 0);
    let list = ["list", "--agent", "agy", "-d", project.to_str().unwrap()];
    assert_eq!(rows(&home, &list).len(), 2);
    let search = ["search", "sample", "-a", "--project", "demo project"];
    assert_eq!(rows(&home, &search).len(), 2);
}

#[test]
fn option_like_ids_can_be_read_but_never_become_agent_flags() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    for (relative, fixture, id) in [
        (
            ".claude/projects/demo/--help.jsonl",
            include_str!("fixtures/claude_session.jsonl"),
            "--help",
        ),
        (
            ".codex/sessions/rollout-2026-01-02T12-00-00-demo.jsonl",
            include_str!("fixtures/codex_session.jsonl"),
            "codex-sess-001",
        ),
        (
            ".gemini/tmp/demo/chats/session-demo.json",
            include_str!("fixtures/gemini_session.json"),
            "gemini-sess-001",
        ),
        (
            ".omp/agent/sessions/demo/session.jsonl",
            include_str!("fixtures/omp_session.jsonl"),
            "0a1b2c3d-4e5f-6789-abcd-ef0123456789",
        ),
    ] {
        let path = home.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, fixture.replace(id, "--help")).unwrap();
        let path = path.to_str().unwrap();
        cli(home)
            .args(["get", path, "-o", "id", "--tsv"])
            .assert()
            .success()
            .stdout("--help\n");
        cli(home)
            .args(["resume", "--print", path])
            .assert()
            .failure();
    }
}
