use super::*;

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
            &format!("rollout-{}T10-00-00-{id}.jsonl", date.replace('/', "-")),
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
    assert!(
        output.stdout.is_empty(),
        "{:?}",
        String::from_utf8_lossy(&output.stdout)
    );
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
    assert!(
        output.stdout.is_empty(),
        "{:?}",
        String::from_utf8_lossy(&output.stdout)
    );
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
        .args([
            "list",
            "-a",
            "--since",
            "2099-01-01",
            "--agent",
            "no-such-agent",
            "--json",
        ])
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
        (
            vec!["get", path, "--turns", "0", "--pretty"],
            vec![("NO_COLOR", "1")],
        ),
        // No TTY when piped: color is off without any flag.
        (vec!["get", path, "--turns", "0"], vec![]),
        (vec!["get", path, "--outline", "--no-color"], vec![]),
        (vec!["list", "-a", "--table"], vec![]),
        (vec!["list", "-a", "--table", "--no-color"], vec![]),
        (vec!["list", "-a", "--format", "pretty"], vec![]),
        (
            vec!["search", "question", "-a", "--format", "pretty"],
            vec![],
        ),
        (
            vec![
                "search",
                "question",
                "-a",
                "--format",
                "pretty",
                "--no-color",
            ],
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
                .args([
                    "get",
                    path,
                    "--max-chars",
                    max_chars,
                    "--md",
                    "--turns",
                    "0",
                ])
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
        tight_json[1]["text"].as_str().unwrap().contains(conclusion),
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

    assert_shell_only_message(home, &shell);
}

fn assert_shell_only_message(home: &Path, shell: &str) {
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
            message_line("a1", "assistant", shell),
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
