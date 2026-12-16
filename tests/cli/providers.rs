use super::*;

/// Cursor's project directory name for `path`: runs of non-alphanumerics
/// become one `-`, with leading and trailing dashes trimmed.
fn cursor_slug(path: &std::path::Path) -> String {
    let mut out = String::new();
    for c in path.to_string_lossy().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

#[test]
fn cursor_session_matches_cwd_filter_and_resumes_interactively() {
    let tmp = tempfile::tempdir().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let project = home.join("work/my_proj.v2");
    fs::create_dir_all(&project).unwrap();
    let transcripts = home
        .join(".cursor/projects")
        .join(cursor_slug(&project))
        .join("agent-transcripts/sess-1");
    fs::create_dir_all(&transcripts).unwrap();
    fs::copy(
        fixture_path("cursor_session.jsonl"),
        transcripts.join("sess-1.jsonl"),
    )
    .unwrap();

    let run = |args: &[&str]| {
        let assert = ai_history()
            .current_dir(&project)
            .env("HOME", &home)
            .env("CLAUDE_CONFIG_DIR", "/nonexistent")
            .env("CODEX_HOME", "/nonexistent")
            .env("GEMINI_CLI_HOME", "/nonexistent")
            .env("COPILOT_HOME", "/nonexistent")
            .env("CURSOR_DATA_DIR", home.join(".cursor"))
            .env_remove("XDG_DATA_HOME")
            .args(args)
            .write_stdin("")
            .assert()
            .success();
        String::from_utf8(assert.get_output().stdout.clone()).unwrap()
    };

    assert_eq!(
        run(&["list", "-o", "agent,project,id", "--tsv"]),
        "cursor\tmy_proj.v2\tsess-1\n"
    );
    assert_eq!(
        run(&["resume", "--print"]),
        format!(
            "cd '{}' && 'cursor-agent' '--resume' 'sess-1'\n",
            project.display()
        )
    );
}

#[test]
fn cursor_sessions_follow_cursor_data_dir_not_config_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let project = home.join("work/app");
    fs::create_dir_all(&project).unwrap();
    let place = |base: &std::path::Path, id: &str| {
        let dir = base
            .join("projects")
            .join(cursor_slug(&project))
            .join("agent-transcripts")
            .join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::copy(
            fixture_path("cursor_session.jsonl"),
            dir.join(format!("{id}.jsonl")),
        )
        .unwrap();
    };
    let data_dir = home.join("cursor-data");
    let config_dir = home.join("cursor-config");
    place(&data_dir, "in-data-dir");
    place(&config_dir, "in-config-dir");
    place(&home.join(".cursor"), "in-default-dir");

    let assert = ai_history()
        .current_dir(&project)
        .env("HOME", &home)
        .env("CLAUDE_CONFIG_DIR", "/nonexistent")
        .env("CODEX_HOME", "/nonexistent")
        .env("GEMINI_CLI_HOME", "/nonexistent")
        .env("COPILOT_HOME", "/nonexistent")
        .env("CURSOR_DATA_DIR", &data_dir)
        .env("CURSOR_CONFIG_DIR", &config_dir)
        .env_remove("XDG_DATA_HOME")
        .args(["list", "-o", "agent,id", "--tsv"])
        .write_stdin("")
        .assert()
        .success();
    assert_eq!(
        String::from_utf8(assert.get_output().stdout.clone()).unwrap(),
        "cursor\tin-data-dir\n"
    );
}

// ─── OMP ───────────────────────────────────────────────────────────

/// Create `$HOME/.omp/agent/sessions/<cwd-encoded>/` with one main session
/// and one subagent transcript of it. Returns `(tempdir, home, session path)`.
fn omp_home() -> (TempDir, PathBuf, String) {
    let tmp = TempDir::new().unwrap();
    // ai-history canonicalizes HOME (e.g. macOS /var -> /private/var).
    let home = fs::canonicalize(tmp.path()).unwrap();
    let dir = home.join(".omp/agent/sessions/--Users-example-src-api-server--");
    fs::create_dir_all(&dir).unwrap();
    let stem = "2026-01-02T03-04-05-000Z_0a1b2c3d-4e5f-6789-abcd-ef0123456789";
    let session = dir.join(format!("{stem}.jsonl"));
    fs::copy(fixture_path("omp_session.jsonl"), &session).unwrap();
    let sub = dir.join(stem);
    fs::create_dir_all(&sub).unwrap();
    fs::copy(fixture_path("omp_session.jsonl"), sub.join("Explore.jsonl")).unwrap();
    (tmp, home, session.to_str().unwrap().to_string())
}

fn ah_omp(home: &Path) -> Command {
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

#[test]
fn omp_log_search_show_and_resume() {
    let (_tmp, home, session_path) = omp_home();

    ah_omp(&home)
        .args(["list", "-a", "-o", "agent,id,title,path"])
        .assert()
        .success()
        .stdout(format!(
            "omp\t0a1b2c3d-4e5f-6789-abcd-ef0123456789\tFix OAuth token refresh\t{session_path}\n"
        ));

    // `--no-archived` must not hide OMP sessions (the plugin reports no
    // archived state).
    ah_omp(&home)
        .args(["list", "-a", "--no-archived", "-o", "id"])
        .assert()
        .success()
        .stdout("0a1b2c3d-4e5f-6789-abcd-ef0123456789\n");

    // Full-text search reaches tool output as well as prompts.
    ah_omp(&home)
        .args([
            "list",
            "-a",
            "-q",
            "the refresh window is computed",
            "-o",
            "id",
        ])
        .assert()
        .success()
        .stdout("0a1b2c3d-4e5f-6789-abcd-ef0123456789\n");
    ah_omp(&home)
        .args(["list", "-a", "-q", "token refresh fails", "-o", "id"])
        .assert()
        .success()
        .stdout("0a1b2c3d-4e5f-6789-abcd-ef0123456789\n");

    ah_omp(&home)
        .args(["get", &session_path, "--no-color"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "the token refresh fails on restart",
        ))
        .stdout(predicate::str::contains(
            "The clock skew check was inverted.",
        ));

    ah_omp(&home)
        .args([
            "get",
            "-o",
            "agent,project,cwd,title,resume_cmd",
            &session_path,
        ])
        .assert()
        .success()
        .stdout(
            "omp\tapi-server\t/Users/example/src/api-server\tFix OAuth token refresh\t\
             cd '/Users/example/src/api-server' && 'omp' '--resume' \
             '0a1b2c3d-4e5f-6789-abcd-ef0123456789'\n",
        );

    ah_omp(&home)
        .args(["resume", "--print", "0a1b2c3d-4e5f-6789-abcd-ef0123456789"])
        .assert()
        .success()
        .stdout(
            "cd '/Users/example/src/api-server' && 'omp' '--resume' \
             '0a1b2c3d-4e5f-6789-abcd-ef0123456789'\n",
        );
}

#[test]
fn omp_subagent_transcript_is_hidden_unless_requested() {
    let (_tmp, home, _session_path) = omp_home();
    let parent = "0a1b2c3d-4e5f-6789-abcd-ef0123456789";

    ah_omp(&home)
        .args(["list", "-a", "-o", "agent,id"])
        .assert()
        .success()
        .stdout(format!("omp\t{parent}\n"));

    let output = ah_omp(&home)
        .args(["list", "-a", "--subagents", "-o", "agent,parent_id,id"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let stdout = String::from_utf8(output).unwrap();
    let mut lines: Vec<String> = stdout.lines().map(str::to_string).collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        vec![
            format!("omp\t\t{parent}"),
            format!("omp\t{parent}\t{parent}")
        ]
    );

    // A subagent transcript is not resumable on its own.
    let sub = home
        .join(".omp/agent/sessions/--Users-example-src-api-server--")
        .join("2026-01-02T03-04-05-000Z_0a1b2c3d-4e5f-6789-abcd-ef0123456789")
        .join("Explore.jsonl");
    ah_omp(&home)
        .args(["resume", "--print", sub.to_str().unwrap()])
        .assert()
        .failure()
        .stderr(predicate::str::contains("No resume command available"));
}

// ─── Copilot ───────────────────────────────────────────────────────

#[test]
fn copilot_title_time_and_resume() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let state = home.join(".copilot/session-state");
    let named = state.join("cp-named");
    fs::create_dir_all(&named).unwrap();
    fs::copy(
        fixture_path("copilot_workspace.yaml"),
        named.join("workspace.yaml"),
    )
    .unwrap();
    fs::copy(
        fixture_path("copilot_events.jsonl"),
        named.join("events.jsonl"),
    )
    .unwrap();
    // A session that was opened but never got an events.jsonl.
    let empty = state.join("cp-empty");
    fs::create_dir_all(&empty).unwrap();
    fs::write(
        empty.join("workspace.yaml"),
        "id: cp-empty\ncwd: /nonexistent/proj\ncreated_at: 2026-09-27T02:00:00.000Z\n",
    )
    .unwrap();
    // workspace.yaml stops changing early; events.jsonl carries the last activity.
    let at = |rfc3339: &str| -> std::time::SystemTime {
        chrono::DateTime::parse_from_rfc3339(rfc3339)
            .unwrap()
            .into()
    };
    let set_mtime = |path: &Path, t| {
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(t)
            .unwrap()
    };
    set_mtime(&named.join("workspace.yaml"), at("2026-09-27T02:34:46Z"));
    set_mtime(&named.join("events.jsonl"), at("2026-09-27T03:10:00Z"));
    set_mtime(&empty.join("workspace.yaml"), at("2026-09-27T02:00:05Z"));

    let run = || {
        let mut cmd = ah_opencode(&home);
        cmd.env_remove("COPILOT_HOME").env("TZ", "Asia/Tokyo");
        cmd
    };

    // created_at is UTC in workspace.yaml and shown in local time.
    run()
        .args([
            "list",
            "-a",
            "-o",
            "id,title,created_at,modified_at",
            "-S",
            "id",
            "--asc",
        ])
        .assert()
        .success()
        .stdout(
            "cp-empty\tcp-empty\t2026-09-27 11:00\t2026-09-27 11:00\n\
             cp-named\tFix the 'parser'\t2026-09-27 11:34\t2026-09-27 12:10\n",
        );

    run()
        .args(["list", "-a", "-q", "copilot-needle", "-o", "id"])
        .assert()
        .success()
        .stdout("cp-named\n");

    // Tool-call-only assistant turns (empty content) are not shown.
    run()
        .args(["get", "--json", "cp-named"])
        .write_stdin("")
        .assert()
        .success()
        .stdout(predicate::str::contains("please fix the parser"))
        .stdout(predicate::str::contains(r#""role":"assistant""#).count(1));

    run()
        .args(["resume", "--print", "cp-named"])
        .write_stdin("")
        .assert()
        .success()
        .stdout("cd '/nonexistent/proj' && 'copilot' '--resume=cp-named'\n");
}

/// A Gemini session resumed from a legacy `.json` file: Gemini CLI writes the
/// conversation to a sibling `.jsonl` and leaves the `.json` behind.
fn gemini_migrated_session(chats: &Path) -> (String, String) {
    fs::create_dir_all(chats).unwrap();
    let stem = chats.join("session-2026-06-11T20-44-gemmig01");
    let json = format!("{}.json", stem.display());
    let jsonl = format!("{}.jsonl", stem.display());
    fs::write(
        &json,
        r#"{"sessionId":"gemmig01-0000","projectHash":"h","messages":[{"id":"u1","type":"user","content":[{"text":"legacy prompt"}]}]}"#,
    )
    .unwrap();
    fs::write(
        &jsonl,
        concat!(
            r#"{"sessionId":"gemmig01-0000","projectHash":"h","startTime":"2026-06-11T20:44:00.000Z","lastUpdated":"2026-06-11T20:45:00.000Z","kind":"main"}"#,
            "\n",
            r#"{"id":"u1","type":"user","content":[{"text":"legacy prompt"}]}"#,
            "\n",
            r#"{"id":"u2","type":"user","content":[{"text":"resumed prompt"}]}"#,
            "\n",
        ),
    )
    .unwrap();
    (json, jsonl)
}

#[test]
fn gemini_lists_migrated_jsonl_once_with_utc_file_time() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let (_, jsonl) = gemini_migrated_session(&home.join(".gemini/tmp/proj/chats"));
    ah_opencode(&home)
        .env_remove("GEMINI_CLI_HOME")
        .env("TZ", "Asia/Tokyo")
        .args(["list", "-a", "-o", "path,modified_at,id,turns"])
        .assert()
        .success()
        .stdout(format!("{jsonl}\t2026-06-12 05:44\tgemmig01-0000\t2\n"));
    ah_opencode(&home)
        .env_remove("GEMINI_CLI_HOME")
        .args(["get", "-o", "path", "gemmig01"])
        .write_stdin("")
        .assert()
        .success()
        .stdout(format!("{jsonl}\n"));
}

#[test]
fn gemini_custom_agent_globbing_only_json_keeps_legacy_file() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let (json, _) = gemini_migrated_session(&home.join("gemarchive/proj/chats"));
    fs::write(
        home.join(".ai-historyrc"),
        "[agents.gemarch]\nplugin = \"gemini\"\nfile_patterns = [\"~/gemarchive/*/chats/session-*.json\"]\n",
    )
    .unwrap();
    ah_opencode(&home)
        .args(["list", "-a", "-o", "agent,path"])
        .assert()
        .success()
        .stdout(format!("gemarch\t{json}\n"));
}

#[test]
fn gemini_unreadable_jsonl_keeps_legacy_file() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let (json, jsonl) = gemini_migrated_session(&home.join(".gemini/tmp/proj/chats"));
    for broken in [
        "",
        "not json\n",
        // Lines that mention "sessionId" but are not a usable metadata line
        "{\"id\":\"u1\",\"type\":\"user\",\"content\":\"x\",\"sessionId\":\"s\",\"projectHash\":\"h\"}\n",
        "{\"sessionId\":\"\",\"projectHash\":\"h\"}\n",
        "{\"sessionId\":\"s\"}\n",
    ] {
        fs::write(&jsonl, broken).unwrap();
        ah_opencode(&home)
            .env_remove("GEMINI_CLI_HOME")
            .args(["list", "-a", "-o", "path"])
            .assert()
            .success()
            // The unreadable .jsonl has no id and is listed on its own.
            .stdout(predicate::str::contains(format!("{json}\n")));
    }
}

#[test]
fn gemini_disabled_agent_owning_jsonl_keeps_legacy_file() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let (json, jsonl) = gemini_migrated_session(&home.join(".gemini/tmp/proj/chats"));
    fs::write(
        home.join(".ai-historyrc"),
        format!(
            "[agents.off]\nplugin = \"gemini\"\nfile_patterns = [\"{jsonl}\"]\ndisabled = true\n"
        ),
    )
    .unwrap();
    ah_opencode(&home)
        .env_remove("GEMINI_CLI_HOME")
        .args(["list", "-a", "-o", "agent,path"])
        .assert()
        .success()
        // The disabled agent's .jsonl stays hidden.
        .stdout(format!("gemini\t{json}\n"));
}
