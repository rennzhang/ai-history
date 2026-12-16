use super::*;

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
    assert_eq!(
        get_json(tmp.path(), &[path, "--tail", "0"]).len(),
        all.len()
    );
    assert_eq!(
        get_json(tmp.path(), &[path, "--head", "0"]).len(),
        all.len()
    );
    assert_eq!(
        get_json(tmp.path(), &[path, "--tail", "99"]).len(),
        all.len()
    );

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
    assert_eq!(
        get_json(home, &[root.to_str().unwrap(), "--turns", "9"]).len(),
        3
    );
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
