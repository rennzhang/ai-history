use super::*;

#[test]
fn opencode_log_search_show_and_resume() {
    let tmp = opencode_home();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let home = home.as_path();
    let session_path = home.join(".local/share/opencode/opencode.db/ses_oc1");
    let session_path = session_path.to_str().unwrap();

    ah_opencode(home)
        .args(["list", "-a", "-o", "agent,id,title,path"])
        .assert()
        .success()
        .stdout(format!(
            "opencode\tses_oc1\tFix the parser\t{}\n",
            session_path
        ));

    // Full-text search covers tool output stored in the part table.
    ah_opencode(home)
        .args(["list", "-a", "-q", "opencode-needle", "-o", "id"])
        .assert()
        .success()
        .stdout("ses_oc1\n");

    ah_opencode(home)
        .args(["get", session_path])
        .assert()
        .success()
        .stdout(predicate::str::contains("please fix the parser"))
        .stdout(predicate::str::contains("done"));

    ah_opencode(home)
        .args(["get", "--raw", "ses_oc1"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"opencode-needle\""));

    ah_opencode(home)
        .args(["resume", "--print", "ses_oc1"])
        .assert()
        .success()
        .stdout("cd '/nonexistent/proj' && 'opencode' '--session' 'ses_oc1'\n");
}

#[test]
fn opencode_respects_xdg_data_home() {
    let tmp = opencode_home();
    let data_home = tmp.path().join(".local/share");
    let other_home = TempDir::new().unwrap();
    ah_opencode(other_home.path())
        .env("XDG_DATA_HOME", &data_home)
        .args(["list", "-a", "-o", "agent,id"])
        .assert()
        .success()
        .stdout("opencode\tses_oc1\n");
}

#[test]
fn opencode_duplicate_session_keeps_newest_copy() {
    let tmp = opencode_home();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let backup = home.join(".local/share/opencode/opencode-backup.db");
    let conn = rusqlite::Connection::open(&backup).unwrap();
    conn.execute_batch(
        r#"
        CREATE TABLE session (id TEXT PRIMARY KEY, parent_id TEXT, directory TEXT NOT NULL,
            title TEXT NOT NULL, time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL);
        INSERT INTO session VALUES
            ('ses_oc1', NULL, '/nonexistent/proj', 'Old title', 1700000000000, 1600000000000);
        "#,
    )
    .unwrap();
    drop(conn);

    // The newest copy wins regardless of the sort order.
    for sort in [
        &[][..],
        &["--asc"],
        &["-S", "title"],
        &["-S", "title", "--asc"],
    ] {
        ah_opencode(&home)
            .args(["list", "-a", "-o", "agent,id,title"])
            .args(sort)
            .assert()
            .success()
            .stdout("opencode\tses_oc1\tFix the parser\n");
    }
    // Prefix lookup is not ambiguous.
    ah_opencode(&home)
        .args(["get", "-o", "title", "ses_oc"])
        .assert()
        .success()
        .stdout("Fix the parser\n");
}

#[test]
fn opencode_unattributable_extra_copy_does_not_hide_sessions() {
    // A same-age copy directly under HOME via an overly broad extra pattern
    // must not replace the sessions of the real database.
    let tmp = opencode_home();
    let home = fs::canonicalize(tmp.path()).unwrap();
    fs::copy(
        home.join(".local/share/opencode/opencode.db"),
        home.join("zz.db"),
    )
    .unwrap();
    fs::write(
        home.join(".ai-historyrc"),
        "[agents.opencode]\nextra_patterns = [\"~/*.db\"]\n",
    )
    .unwrap();
    ah_opencode(&home)
        .args(["list", "-a", "-o", "agent,id"])
        .assert()
        .success()
        .stdout("opencode\tses_oc1\n")
        .stderr(predicate::str::contains("cannot be told apart"));
}

#[test]
fn broad_extra_pattern_keeps_attributable_files_only() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let other = home.join("other/.claude/projects/-x");
    fs::create_dir_all(&other).unwrap();
    fs::copy(
        fixture_path("claude_session.jsonl"),
        other.join("abc.jsonl"),
    )
    .unwrap();
    fs::copy(
        fixture_path("claude_session.jsonl"),
        home.join("stray.jsonl"),
    )
    .unwrap();
    fs::write(
        home.join(".ai-historyrc"),
        "[agents.claude]\nextra_patterns = [\"~/*/.claude/projects/*/*.jsonl\", \"~/*.jsonl\"]\n",
    )
    .unwrap();
    ah_opencode(&home)
        .env_remove("CLAUDE_CONFIG_DIR")
        .args(["list", "-a", "-o", "agent,path"])
        .assert()
        .success()
        .stdout(format!(
            "claude\t{}\n",
            other.join("abc.jsonl").to_string_lossy()
        ));
    // `project` would list a stray file as an `unknown` agent if it were
    // collected.
    ah_opencode(&home)
        .env_remove("CLAUDE_CONFIG_DIR")
        .args(["projects", "-o", "agents"])
        .assert()
        .success()
        .stdout("claude\n");
}

#[test]
fn unattributable_extra_match_is_never_opened() {
    let tmp = opencode_home();
    let home = fs::canonicalize(tmp.path()).unwrap();
    fs::write(home.join("notes.db"), "not a database").unwrap();
    fs::write(
        home.join(".ai-historyrc"),
        "[agents.opencode]\nextra_patterns = [\"~/*.db\"]\n",
    )
    .unwrap();
    ah_opencode(&home)
        .args(["list", "-a", "-o", "agent,id"])
        .assert()
        .success()
        .stdout("opencode\tses_oc1\n")
        .stderr(predicate::str::contains("cannot be told apart"))
        .stderr(predicate::str::contains("cannot read").not());
}

#[test]
fn custom_agent_with_home_wide_marker_keeps_default_agent_sessions() {
    // The custom agent's marker (HOME) wins the path attribution, but the
    // built-in patterns are not filtered by owner: output stays as on main.
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let dir = home.join(".codex/sessions/2026/03/24");
    fs::create_dir_all(&dir).unwrap();
    fs::copy(
        fixture_path("codex_session.jsonl"),
        dir.join("rollout-2026-03-24T20-43-12-codex-sess-001.jsonl"),
    )
    .unwrap();
    fs::write(
        home.join(".ai-historyrc"),
        "[agents.wild]\nplugin = \"claude\"\nfile_patterns = [\"~/*/.wild/*.jsonl\"]\n",
    )
    .unwrap();
    ah_opencode(&home)
        .env_remove("CODEX_HOME")
        .args(["list", "-a", "-o", "id"])
        .assert()
        .success()
        .stdout("rollout-2026-03-24T20-43-12-codex-sess-001\n");
}

#[test]
fn codex_archived_sessions_are_listed_and_resumable() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let codex = home.join(".codex");
    let active_id = "019c0000-0000-7000-8000-00000000aaaa";
    let archived_id = "019c0000-0000-7000-8000-00000000bbbb";
    write_codex_rollout(
        &codex.join("sessions/2026/09/27"),
        "2026-09-27T10-00-00",
        active_id,
    );
    let archived = write_codex_rollout(
        &codex.join("archived_sessions"),
        "2026-09-26T10-00-00",
        archived_id,
    );

    ah_codex(&home)
        .args(["list", "-a", "-o", "id,archived", "-S", "id", "--asc"])
        .assert()
        .success()
        .stdout(format!("{active_id}\tfalse\n{archived_id}\ttrue\n"));

    ah_codex(&home)
        .args(["list", "-a", "--no-archived", "-o", "id"])
        .assert()
        .success()
        .stdout(format!("{active_id}\n"));

    // `ai-history agents` and `ai-history list` count the same sessions.
    ah_codex(&home)
        .args(["agents", "-a", "--tsv"])
        .assert()
        .success()
        .stdout(predicate::str::starts_with("codex\t2\t"));

    // An explicit id reaches an archived session even with --no-archived.
    ah_codex(&home)
        .args(["get", "--no-archived", "-o", "path", &archived_id[..34]])
        .write_stdin("")
        .assert()
        .success()
        .stdout(format!("{archived}\n"));

    ah_codex(&home)
        .args(["resume", "--print", archived_id])
        .write_stdin("")
        .assert()
        .success()
        .stdout(predicate::str::contains(format!(
            "'codex' 'resume' '{archived_id}'"
        )));
}

#[test]
fn list_keeps_sessions_without_an_id() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let dir = home.join(".codex/sessions/2026/09/27");
    fs::create_dir_all(&dir).unwrap();
    // No session_meta line and no id in the file name: the session has no id.
    for name in ["a.jsonl", "b.jsonl"] {
        fs::write(
            dir.join(name),
            "{\"type\":\"response_item\",\"payload\":{\"role\":\"user\",\"content\":[{\"type\":\"input_text\",\"text\":\"hi\"}]}}\n",
        )
        .unwrap();
    }
    ah_codex(&home)
        .args(["list", "-a", "-o", "path", "-S", "path", "--asc"])
        .assert()
        .success()
        .stdout(format!(
            "{}\n{}\n",
            dir.join("a.jsonl").display(),
            dir.join("b.jsonl").display()
        ));
}

#[test]
fn duplicate_session_id_resolves_to_newest_copy() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let codex = home.join(".codex");
    let id = "019c0000-0000-7000-8000-00000000cccc";
    let old = write_codex_rollout(
        &codex.join("sessions/2026/09/26"),
        "2026-09-26T10-00-00",
        id,
    );
    let new = write_codex_rollout(
        &codex.join("sessions/2026/09/27"),
        "2026-09-27T10-00-00",
        id,
    );
    set_mtime(&old, 3600);

    for order in ["--asc", "--desc"] {
        ah_codex(&home)
            .args(["list", "-a", "-o", "path", order])
            .assert()
            .success()
            .stdout(format!("{new}\n"));
    }
    // A short id matching two files of one session is not ambiguous.
    ah_codex(&home)
        .args(["get", "-o", "path", &id[..30]])
        .write_stdin("")
        .assert()
        .success()
        .stdout(format!("{new}\n"));
}

#[test]
fn copilot_time_filters_use_events_mtime() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let dir = home.join(".copilot/session-state/0192aaaa-0000-7000-8000-000000000001");
    fs::create_dir_all(&dir).unwrap();
    let yaml = dir.join("workspace.yaml");
    fs::write(
        &yaml,
        "id: 0192aaaa-0000-7000-8000-000000000001\ncwd: /tmp/proj\nname: copilot session\n",
    )
    .unwrap();
    fs::write(
        dir.join("events.jsonl"),
        "{\"type\":\"user.message\",\"data\":{\"content\":\"hello\"}}\n",
    )
    .unwrap();
    set_mtime(yaml.to_str().unwrap(), 10 * 86400);

    ah_opencode(&home)
        .env("COPILOT_HOME", home.join(".copilot"))
        .args(["list", "-a", "--since", "1d", "-o", "title"])
        .assert()
        .success()
        .stdout("copilot session\n");
}

#[test]
fn gemini_session_file_wins_over_newer_logs_json() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let project = home.join(".gemini/tmp/proj");
    let chats = project.join("chats");
    fs::create_dir_all(&chats).unwrap();
    let chat = chats.join("session-2026-06-11T20-44-gemlog01.json");
    fs::write(
        &chat,
        r#"{"sessionId":"gemlog01-0000","messages":[{"type":"user","content":[{"text":"hi"}]}]}"#,
    )
    .unwrap();
    let chat = chat.to_str().unwrap().to_string();
    set_mtime(&chat, 3600);
    // The prompt log is newer but only a secondary record of the session.
    fs::write(
        project.join("logs.json"),
        r#"[{"sessionId":"gemlog01-0000","type":"user","message":"hi"}]"#,
    )
    .unwrap();

    ah_opencode(&home)
        .env_remove("GEMINI_CLI_HOME")
        .args(["list", "-a", "-o", "path"])
        .assert()
        .success()
        .stdout(format!("{chat}\n"));
    ah_opencode(&home)
        .env_remove("GEMINI_CLI_HOME")
        .args(["get", "-o", "path", "gemlog01-0000"])
        .write_stdin("")
        .assert()
        .success()
        .stdout(format!("{chat}\n"));
}

#[test]
fn duplicate_session_id_with_equal_mtime_resolves_consistently() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let codex = home.join(".codex");
    let id = "019c0000-0000-7000-8000-00000000dddd";
    let a = write_codex_rollout(&codex.join("sessions/a"), "2026-09-27T10-00-00", id);
    let z = write_codex_rollout(&codex.join("sessions/z"), "2026-09-27T10-00-00", id);
    let when = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    for path in [&a, &z] {
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }
    // Ties are broken by path, the same way in log and in id lookups.
    for _ in 0..5 {
        ah_codex(&home)
            .args(["list", "-a", "-o", "path"])
            .assert()
            .success()
            .stdout(format!("{z}\n"));
        ah_codex(&home)
            .args(["get", "-o", "path", id])
            .write_stdin("")
            .assert()
            .success()
            .stdout(format!("{z}\n"));
    }
}

#[test]
fn no_archived_uses_the_attributed_agent() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    // A custom Codex agent whose files live under a Claude-looking path.
    let dir = home.join("logs/.claude/projects/archived_sessions");
    let id = "019c0000-0000-7000-8000-00000000eeee";
    write_codex_rollout(&dir, "2026-09-27T10-00-00", id);
    fs::write(
        home.join(".ai-historyrc"),
        format!(
            "[agents.customcodex]\nplugin = \"codex\"\nfile_patterns = [\"{}/*.jsonl\"]\n",
            dir.display()
        ),
    )
    .unwrap();
    ah_codex(&home)
        .env("CLAUDE_CONFIG_DIR", home.join("logs/.claude"))
        .args(["list", "-a", "-o", "agent,archived"])
        .assert()
        .success()
        .stdout("customcodex\ttrue\n");
    ah_codex(&home)
        .env("CLAUDE_CONFIG_DIR", home.join("logs/.claude"))
        .args(["list", "-a", "--no-archived", "-o", "agent"])
        .assert()
        .success()
        .stdout("")
        .stderr(predicate::str::contains("No sessions matched"));
}

#[test]
fn prompt_only_search_matches_escaped_prompts_only() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let dir = home.join(".claude/projects/-tmp-proj");
    fs::create_dir_all(&dir).unwrap();
    let user = |text: &str| {
        format!(
            r#"{{"type":"user","cwd":"/tmp/proj","message":{{"role":"user","content":"{text}"}}}}"#
        )
    };
    let assistant = |text: &str| {
        format!(
            r#"{{"type":"assistant","message":{{"role":"assistant","content":[{{"type":"text","text":"{text}"}}]}}}}"#
        )
    };
    let sessions = [
        // the prompt is written verbatim
        ("verbatim", [user("fix the OAuth flow"), assistant("done")]),
        // the prompt is written with `\uXXXX` escapes only
        (
            "escaped",
            [user(r"\u4fee\u6b63 \u004fAuth"), assistant("ok")],
        ),
        // the query appears only outside the prompts
        ("assistant", [user("hello"), assistant("OAuth 修正")]),
    ];
    for (name, lines) in &sessions {
        fs::write(dir.join(format!("{name}.jsonl")), lines.join("\n") + "\n").unwrap();
    }
    let search = |query: &str| {
        let output = ah_opencode(&home)
            .env("CLAUDE_CONFIG_DIR", home.join(".claude"))
            .args(["list", "-a", "-p", "-q", query, "-o", "path"])
            .output()
            .unwrap();
        let mut names: Vec<String> = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            // A failure writes an `ok:false` envelope to stdout in machine
            // mode; it is not a session row.
            .filter(|line| !line.contains("\"ok\":false"))
            .map(|p| {
                Path::new(p)
                    .file_stem()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        names
    };
    assert_eq!(search("oauth"), ["escaped", "verbatim"]);
    assert_eq!(search("修正"), ["escaped"]);
    assert_eq!(search("修正 OAuth"), ["escaped"]);
    assert!(search("done").is_empty());
}
