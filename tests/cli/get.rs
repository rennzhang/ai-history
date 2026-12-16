use super::*;

#[test]
fn get_nonexistent_path() {
    // /nonexistent/path.jsonl looks like a file path, so it won't try ID resolution
    ai_history()
        .args(["get", "/nonexistent/path.jsonl"])
        .assert()
        .failure();
}

#[test]
fn get_highlight_emits_ansi_with_color() {
    let (_tmp, session_path) = codex_session_copy();
    ai_history()
        .args(["get", "--color", "--highlight", "redis", &session_path])
        .assert()
        .success()
        .stdout(predicate::str::contains("\x1b[30;103m"));
}

#[test]
fn get_highlight_no_ansi_without_color() {
    let (_tmp, session_path) = codex_session_copy();
    ai_history()
        .args(["get", "--no-color", "--highlight", "redis", &session_path])
        .assert()
        .success()
        .stdout(predicate::str::contains("\x1b[30;103m").not());
}

#[test]
fn get_highlight_conflicts_with_json() {
    let (_tmp, session_path) = codex_session_copy();
    ai_history()
        .args(["get", "--json", "--highlight", "redis", &session_path])
        .assert()
        .failure();
}

#[test]
fn get_meta_conflicts_with_raw() {
    ai_history()
        .args(["get", "-o", "title", "--raw"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "-o/--fields cannot be combined with --raw/--json/--md/--pretty",
        ));
}

#[test]
fn get_meta_conflicts_with_head() {
    ai_history()
        .args(["get", "-o", "title", "--head", "1"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "-o/--fields and --tsv cannot be combined with --head",
        ));
}

#[test]
fn get_meta_conflicts_with_pretty() {
    ai_history()
        .args(["get", "-o", "title", "--pretty"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "cannot be combined with --raw/--json/--md/--pretty",
        ));
}

#[test]
fn get_meta_conflicts_with_follow() {
    ai_history()
        .args(["get", "--tsv", "--follow"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("cannot be combined with --follow"));
}

#[test]
fn get_meta_conflicts_with_highlight() {
    let (_tmp, session_path) = codex_session_copy();
    ai_history()
        .args(["get", "-o", "title", "--highlight", "redis", &session_path])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "cannot be combined with --highlight",
        ));
}

#[test]
fn get_tsv_conflicts_with_highlight() {
    let (_tmp, session_path) = codex_session_copy();
    ai_history()
        .args(["get", "--tsv", "--highlight", "redis", &session_path])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "cannot be combined with --highlight",
        ));
}

#[test]
fn interactive_display_rejected_for_resume() {
    ai_history()
        .args(["resume", "-i", "--interactive-display", "title"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "--interactive-display is only supported",
        ));
}

#[test]
fn interactive_display_rejects_path_field() {
    ai_history()
        .args(["list", "-i", "--interactive-display", "path"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("cannot include `path`"));
}

#[cfg(unix)]
#[test]
fn list_interactive_with_o_emits_field_tsv_after_selection() {
    // Use a shell-script "fake selector" that ignores all flags fzf would
    // normally receive, reads the candidate list from stdin, and echoes the
    // first line — i.e. simulates the user pressing Enter on the top entry.
    // After "selection", print_session_fields re-resolves the fixture session
    // and emits the requested fields as TSV (here `agent,id`, since both are
    // cheap to resolve and `agent` exercises the plugin classification).
    let (_tmp, session_path) = codex_session_copy();
    let tmp_root = std::path::Path::new(&session_path)
        .ancestors()
        .nth(6)
        .expect("session_path should have ${tmp}/.codex/sessions/Y/M/D/file.jsonl shape")
        .to_path_buf();

    let selector_script = tmp_root.join("fake-selector.sh");
    fs::write(
        &selector_script,
        "#!/bin/sh\nIFS= read -r line\necho \"$line\"\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&selector_script, fs::Permissions::from_mode(0o755)).unwrap();

    let assert = ai_history()
        .env("HOME", &tmp_root)
        .env("CLAUDE_CONFIG_DIR", "/nonexistent")
        .env("GEMINI_CLI_HOME", "/nonexistent")
        .env("COPILOT_HOME", "/nonexistent")
        .env("CURSOR_DATA_DIR", "/nonexistent")
        .env_remove("XDG_DATA_HOME")
        .args([
            "list",
            "-a",
            "-i",
            "-s",
            selector_script.to_str().unwrap(),
            "-o",
            "agent,id",
        ])
        .assert()
        .success();
    let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    let line = stdout.trim_end_matches('\n');
    let cols: Vec<&str> = line.split('\t').collect();
    assert_eq!(cols.len(), 2, "expected 2 TSV cols, got {:?}", cols);
    assert_eq!(cols[0], "codex");
    assert_eq!(cols[1], "codex-sess-001");
}

#[test]
fn get_meta_outputs_title_for_fixture() {
    let (_tmp, session_path) = codex_session_copy();
    ai_history()
        .args(["get", &session_path, "-o", "title"])
        .assert()
        .success()
        .stdout(predicate::str::is_empty().not());
}

#[test]
fn get_meta_outputs_tab_separated_fields() {
    let (_tmp, session_path) = codex_session_copy();
    let assert = ai_history()
        .args(["get", &session_path, "-o", "agent,id"])
        .assert()
        .success();
    let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    let line = stdout.trim_end_matches('\n');
    let cols: Vec<&str> = line.split('\t').collect();
    assert_eq!(
        cols.len(),
        2,
        "expected 2 TSV columns, got {}: {:?}",
        cols.len(),
        cols
    );
    assert_eq!(cols[0], "codex");
    assert_eq!(cols[1], "codex-sess-001");
}

#[test]
fn get_meta_hoists_path_to_first_column() {
    let (_tmp, session_path) = codex_session_copy();
    let assert = ai_history()
        .args(["get", &session_path, "-o", "id,path"])
        .assert()
        .success();
    let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    let line = stdout.trim_end_matches('\n');
    let cols: Vec<&str> = line.split('\t').collect();
    assert_eq!(cols.len(), 2);
    // hoist_path_first reorders so path comes first regardless of -o order.
    assert_eq!(cols[0], session_path);
    assert_eq!(cols[1], "codex-sess-001");
}

#[test]
fn get_tsv_default_emits_title() {
    // The codex fixture extracts the title from the first user prompt.
    // Asserting the actual title value verifies the "default field is
    // title" contract instead of just "non-empty output".
    let (_tmp, session_path) = codex_session_copy();
    let assert = ai_history()
        .args(["get", &session_path, "--tsv"])
        .assert()
        .success();
    let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    assert_eq!(stdout.trim_end_matches('\n'), "add redis caching");
}

#[test]
fn get_meta_rejects_empty_field_list() {
    ai_history()
        .args(["get", "-o", ""])
        .assert()
        .failure()
        .stderr(predicate::str::contains("requires at least one field"));
}

#[test]
fn get_meta_rejects_missing_session_file() {
    ai_history()
        .args(["get", "/nonexistent/sess.jsonl", "-o", "title"])
        .assert()
        .failure();
}

/// Helper for `--interactive-display` tests: builds a fake selector script
/// that simulates the user pressing Enter on the first candidate by echoing
/// the first line of stdin, AND saves the full input to a side file so the
/// test can inspect what columns the picker actually saw.
#[cfg(unix)]
fn build_capture_selector(dir: &std::path::Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("capture-selector.sh");
    let captured = dir.join("captured-input.txt");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\ncat > '{}'\nhead -n1 '{}'\n",
            captured.display(),
            captured.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    script
}

#[cfg(unix)]
#[test]
fn list_interactive_display_overrides_picker_columns() {
    let (_tmp, session_path) = codex_session_copy();
    let tmp_root = std::path::Path::new(&session_path)
        .ancestors()
        .nth(6)
        .unwrap()
        .to_path_buf();
    let selector = build_capture_selector(&tmp_root);
    let captured = tmp_root.join("captured-input.txt");

    ai_history()
        .env("HOME", &tmp_root)
        .env("CLAUDE_CONFIG_DIR", "/nonexistent")
        .env("GEMINI_CLI_HOME", "/nonexistent")
        .env("COPILOT_HOME", "/nonexistent")
        .env("CURSOR_DATA_DIR", "/nonexistent")
        .env_remove("XDG_DATA_HOME")
        .args([
            "list",
            "-a",
            "-i",
            "-s",
            selector.to_str().unwrap(),
            "--interactive-display",
            "agent",
            "--no-preview",
        ])
        .assert()
        .success();

    let input = fs::read_to_string(&captured).unwrap();
    // With --interactive-display=agent, the picker should show ONLY the
    // `agent` column (no project / modified_at / title from the default).
    assert!(
        input.contains("codex"),
        "picker input should contain `agent` column value: {:?}",
        input
    );
    // The fixture's project resolves to "api-server" (from cwd extraction);
    // the default display fallback would include it as a column.
    assert!(
        !input.contains("api-server"),
        "picker input should NOT contain default project column: {:?}",
        input
    );
}

#[cfg(unix)]
#[test]
fn get_interactive_display_allows_matched() {
    // `--interactive-display matched` is rejected for `ai-history list -i` (whose
    // picker uses display-only resolve opts) but allowed for `ai-history get -i`
    // (which uses query-aware opts). This test verifies the show-side path
    // accepts `matched` and includes the query value in the picker columns.
    let (_tmp, session_path) = codex_session_copy();
    let tmp_root = std::path::Path::new(&session_path)
        .ancestors()
        .nth(6)
        .unwrap()
        .to_path_buf();
    let selector = build_capture_selector(&tmp_root);
    let captured = tmp_root.join("captured-input.txt");

    ai_history()
        .env("HOME", &tmp_root)
        .env("CLAUDE_CONFIG_DIR", "/nonexistent")
        .env("GEMINI_CLI_HOME", "/nonexistent")
        .env("COPILOT_HOME", "/nonexistent")
        .env("CURSOR_DATA_DIR", "/nonexistent")
        .env_remove("XDG_DATA_HOME")
        .args([
            "get",
            "-a",
            "-i",
            "-s",
            selector.to_str().unwrap(),
            "--interactive-display",
            "matched",
            "-q",
            "redis",
            "--no-preview",
        ])
        .assert()
        .success();
    let input = fs::read_to_string(&captured).unwrap();
    // The query happens to also appear in the fixture's title ("add redis
    // caching"), so a `contains("redis")` check could pass even if the
    // picker fell back to default columns. Assert instead that the default
    // `project` column ("api-server") is absent — proves --interactive-display
    // actually overrode the columns and only `matched` was emitted.
    assert!(
        input.contains("redis"),
        "get -i --interactive-display matched -q redis should display the matched snippet: {:?}",
        input
    );
    assert!(
        !input.contains("api-server"),
        "picker input should NOT contain default project column when \
         --interactive-display=matched is set: {:?}",
        input
    );
}

#[test]
fn list_interactive_display_rejects_matched() {
    // Symmetric to show_interactive_display_allows_matched: log's picker
    // doesn't use query-aware resolve opts, so matched is rejected upfront.
    ai_history()
        .args(["list", "-a", "-i", "--interactive-display", "matched"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("for `ai-history list -i`"));
}

#[cfg(unix)]
#[test]
fn get_interactive_with_o_emits_field_tsv_after_selection() {
    // Mirror of `log_interactive_with_o_emits_field_tsv_after_selection` but
    // for the `get -i` post-selection path (which goes through
    // query-aware ResolveOpts in run_show + emit_session_meta_tsv).
    let (_tmp, session_path) = codex_session_copy();
    let tmp_root = std::path::Path::new(&session_path)
        .ancestors()
        .nth(6)
        .unwrap()
        .to_path_buf();
    let selector_script = tmp_root.join("get-fake-selector.sh");
    fs::write(
        &selector_script,
        "#!/bin/sh\nIFS= read -r line\necho \"$line\"\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&selector_script, fs::Permissions::from_mode(0o755)).unwrap();

    let assert = ai_history()
        .env("HOME", &tmp_root)
        .env("CLAUDE_CONFIG_DIR", "/nonexistent")
        .env("GEMINI_CLI_HOME", "/nonexistent")
        .env("COPILOT_HOME", "/nonexistent")
        .env("CURSOR_DATA_DIR", "/nonexistent")
        .env_remove("XDG_DATA_HOME")
        .args([
            "get",
            "-a",
            "-i",
            "-s",
            selector_script.to_str().unwrap(),
            "-o",
            "agent,id",
        ])
        .assert()
        .success();
    let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    let line = stdout.trim_end_matches('\n');
    let cols: Vec<&str> = line.split('\t').collect();
    assert_eq!(cols.len(), 2, "expected 2 TSV cols, got {:?}", cols);
    assert_eq!(cols[0], "codex");
    assert_eq!(cols[1], "codex-sess-001");
}
