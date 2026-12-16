use super::*;

#[test]
fn codex_subagent_sessions_are_hidden_unless_requested() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let dir = home.join(".codex/sessions/2026/09/27");
    let parent_id = "019c0000-0000-7000-8000-00000000aaaa";
    let child_id = "019c0000-0000-7000-8000-00000000cccc";
    write_codex_rollout(&dir, "2026-09-27T10-00-00", parent_id);
    fs::write(
        dir.join(format!("rollout-2026-09-27T10-05-00-{child_id}.jsonl")),
        format!(
            "{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{child_id}\",\"cwd\":\"/tmp/proj\",\
             \"source\":{{\"subagent\":{{\"thread_spawn\":{{\"parent_thread_id\":\"{parent_id}\",\"depth\":1}}}}}}}}}}\n"
        ),
    )
    .unwrap();

    ah_codex(&home)
        .args(["list", "-a", "-o", "id"])
        .assert()
        .success()
        .stdout(format!("{parent_id}\n"));
    ah_codex(&home)
        .args(["agents", "-a", "--tsv"])
        .assert()
        .success()
        .stdout(predicate::str::starts_with("codex\t1\t"));
    ah_codex(&home)
        .args([
            "list",
            "-a",
            "--subagents",
            "-o",
            "id,parent_id",
            "-S",
            "id",
            "--asc",
        ])
        .assert()
        .success()
        .stdout(format!("{parent_id}\t\n{child_id}\t{parent_id}\n"));
    // Spawned Codex threads stay resumable by id.
    ah_codex(&home)
        .args(["resume", "--print", child_id])
        .write_stdin("")
        .assert()
        .success()
        .stdout(predicate::str::contains(format!(
            "'codex' 'resume' '{child_id}'"
        )));
}

#[test]
fn claude_subagent_transcripts_are_listed_with_subagents() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let claude = home.join(".claude");
    let project = claude.join("projects/-tmp-proj");
    let parent_id = "11111111-2222-3333-4444-555555555555";
    let line = |text: &str| {
        format!(
            "{{\"type\":\"user\",\"cwd\":\"/tmp/proj\",\"sessionId\":\"{parent_id}\",\
             \"message\":{{\"role\":\"user\",\"content\":\"{text}\"}}}}\n"
        )
    };
    fs::create_dir_all(project.join(parent_id).join("subagents")).unwrap();
    fs::write(project.join(format!("{parent_id}.jsonl")), line("parent")).unwrap();
    let child = project.join(format!("{parent_id}/subagents/agent-a1b2c3.jsonl"));
    fs::write(&child, line("child")).unwrap();
    let ah_claude = || {
        let mut cmd = ah_opencode(&home);
        cmd.env("CLAUDE_CONFIG_DIR", &claude);
        cmd
    };

    ah_claude()
        .args(["list", "-a", "-o", "id"])
        .assert()
        .success()
        .stdout(format!("{parent_id}\n"));
    ah_claude()
        .args([
            "list",
            "-a",
            "--subagents",
            "-o",
            "id,parent_id,project",
            "-S",
            "id",
            "--asc",
        ])
        .assert()
        .success()
        .stdout(format!("{parent_id}\t\tproj\na1b2c3\t{parent_id}\tproj\n"));
    // The agent id reaches the transcript without --subagents, but a
    // subagent cannot be resumed on its own.
    ah_claude()
        .args(["get", "-o", "path", "a1b2c3"])
        .write_stdin("")
        .assert()
        .success()
        .stdout(format!("{}\n", child.display()));
    ah_claude()
        .args(["resume", "--print", "a1b2c3"])
        .write_stdin("")
        .assert()
        .failure();
}

#[test]
fn grok_and_cursor_subagents_are_hidden_by_default() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let grok = home.join(".grok");
    for (id, kind) in [("0192-main", "interactive"), ("0192-sub", "subagent")] {
        let dir = grok.join("sessions/%2Ftmp%2Fproj").join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("chat_history.jsonl"), "").unwrap();
        fs::write(
            dir.join("summary.json"),
            format!(
                "{{\"info\":{{\"id\":\"{id}\",\"cwd\":\"/tmp/proj\"}},\"session_kind\":\"{kind}\"}}"
            ),
        )
        .unwrap();
    }
    let cursor = home.join(".cursor");
    let transcripts = cursor.join("projects/tmp-proj/agent-transcripts");
    fs::create_dir_all(transcripts.join("chat-1/subagents")).unwrap();
    let message =
        "{\"role\":\"user\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"hi\"}]}}\n";
    fs::write(transcripts.join("chat-1/chat-1.jsonl"), message).unwrap();
    fs::write(transcripts.join("chat-1/subagents/sub-1.jsonl"), message).unwrap();
    let ah_both = || {
        let mut cmd = ah_opencode(&home);
        cmd.env("GROK_HOME", &grok).env("CURSOR_DATA_DIR", &cursor);
        cmd
    };

    ah_both()
        .args(["list", "-a", "-o", "agent,id", "-S", "id", "--asc"])
        .assert()
        .success()
        .stdout("grok\t0192-main\ncursor\tchat-1\n");
    ah_both()
        .args([
            "list",
            "-a",
            "--subagents",
            "-o",
            "agent,id,parent_id,resume_cmd",
            "-S",
            "id",
            "--asc",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("grok\t0192-sub\t\t"))
        .stdout(predicate::str::contains("cursor\tsub-1\tchat-1\t\n"));
}

#[test]
fn claude_subagents_sharing_an_id_under_different_parents_stay_distinct() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let claude = home.join(".claude");
    let project = claude.join("projects/-tmp-proj");
    let mut children = Vec::new();
    for parent in ["parent-a", "parent-b"] {
        fs::create_dir_all(project.join(parent).join("subagents")).unwrap();
        fs::write(
            project.join(format!("{parent}.jsonl")),
            "{\"type\":\"user\",\"cwd\":\"/tmp/proj\",\"message\":{\"role\":\"user\",\"content\":\"p\"}}\n",
        )
        .unwrap();
        let child = project.join(format!("{parent}/subagents/agent-dup1.jsonl"));
        fs::write(
            &child,
            "{\"type\":\"user\",\"cwd\":\"/tmp/proj\",\"message\":{\"role\":\"user\",\"content\":\"c\"}}\n",
        )
        .unwrap();
        children.push(child);
    }
    let ah_claude = || {
        let mut cmd = ah_opencode(&home);
        cmd.env("CLAUDE_CONFIG_DIR", &claude);
        cmd
    };

    ah_claude()
        .args([
            "list",
            "-a",
            "--subagents",
            "-o",
            "id,parent_id",
            "-S",
            "parent_id",
            "--asc",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("dup1\tparent-a\ndup1\tparent-b\n"));
    ah_claude()
        .args(["get", "-o", "path", "dup1"])
        .write_stdin("")
        .assert()
        .failure()
        .stderr(predicate::str::contains("Ambiguous session id"));
    // The path still selects one of them.
    ah_claude()
        .args(["get", "-o", "parent_id", children[1].to_str().unwrap()])
        .write_stdin("")
        .assert()
        .success()
        .stdout("parent-b\n");
}

#[test]
fn gemini_project_named_chats_is_not_a_subagent() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let gemini = home.join(".gemini");
    let chats = gemini.join("tmp/chats/chats");
    fs::create_dir_all(&chats).unwrap();
    fs::write(
        chats.join("session-2026-06-11T02-44-aaaa1111.jsonl"),
        "{\"sessionId\":\"aaaa1111-0000\",\"projectHash\":\"h\",\"kind\":\"main\"}\n",
    )
    .unwrap();
    let mut cmd = ah_opencode(&home);
    cmd.env("GEMINI_CLI_HOME", &gemini)
        .args(["list", "-a", "-o", "id,parent_id"])
        .assert()
        .success()
        .stdout("aaaa1111-0000\t\n");
}

#[test]
fn opencode_child_sessions_are_listed_only_with_subagents() {
    let tmp = opencode_home();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let child_dir = home.join("child-only");
    fs::create_dir_all(&child_dir).unwrap();
    fs::write(child_dir.join("AGENTS.md"), "child rules\n").unwrap();
    let conn = rusqlite::Connection::open(home.join(".local/share/opencode/opencode.db")).unwrap();
    conn.execute(
        "INSERT INTO session VALUES ('ses_child', 'ses_oc1', ?1, 'Child', 1700000000000, 1700000200000)",
        [child_dir.to_str().unwrap()],
    )
    .unwrap();
    drop(conn);

    ah_opencode(&home)
        .args(["list", "-a", "-o", "id"])
        .assert()
        .success()
        .stdout("ses_oc1\n");
    ah_opencode(&home)
        .args(["list", "-a", "--subagents", "-o", "id,parent_id"])
        .assert()
        .success()
        .stdout("ses_child\tses_oc1\nses_oc1\t\n");
    // Project discovery for `ai-history memory` still ignores child sessions.
    ah_opencode(&home)
        .args(["memory", "-a", "-o", "path"])
        .assert()
        .stdout(predicate::str::contains("child-only").not());
}
