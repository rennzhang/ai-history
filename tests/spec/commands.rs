use super::*;

// ─── --format alias ─────────────────────────────────────────────────

#[test]
fn format_alias_matches_legacy_flags_and_rejects_impossible_values() {
    let tmp = test_tempdir();
    let path = compacted_session(tmp.path());
    let path = path.to_str().unwrap();

    for (alias, legacy) in [
        (
            vec!["list", "-a", "--format", "json"],
            vec!["list", "-a", "--json"],
        ),
        (
            vec!["list", "-a", "--format", "tsv"],
            vec!["list", "-a", "--tsv"],
        ),
        (
            vec!["get", path, "--format", "json"],
            vec!["get", path, "--json"],
        ),
        (
            vec!["get", path, "--format", "md"],
            vec!["get", path, "--md"],
        ),
        (
            vec!["get", path, "--format", "pretty"],
            vec!["get", path, "--pretty"],
        ),
    ] {
        let with_alias = ai_history(tmp.path())
            .args(&alias)
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let with_flag = ai_history(tmp.path())
            .args(&legacy)
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        assert_eq!(
            String::from_utf8(with_alias).unwrap(),
            String::from_utf8(with_flag).unwrap(),
            "{alias:?} must match {legacy:?}"
        );
    }

    // A piped `list` keeps TSV, but an explicit `--format pretty` forces the
    // git-log blocks (the TTY check must not override the flag).
    let piped = ai_history(tmp.path())
        .args(["list", "-a", "--format", "tsv"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let piped = String::from_utf8(piped).unwrap();
    assert!(piped.contains('\t'), "{piped:?}");
    let pretty = ai_history(tmp.path())
        .args(["list", "-a", "--format", "pretty"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let pretty = String::from_utf8(pretty).unwrap();
    assert!(pretty.contains("Agent:    codex"), "{pretty:?}");
    assert!(!pretty.contains('\t'), "must not be TSV: {pretty:?}");

    // `table` is not a `get` output: the error names the values that are.
    let assert = ai_history(tmp.path())
        .args(["get", path, "--format", "table"])
        .assert()
        .failure()
        .code(2);
    let envelope = stdout_json(&assert.get_output().stdout);
    assert_eq!(envelope["error"]["type"], json!("param_error"));
    assert_eq!(
        envelope["error"]["message"],
        json!("`get --format table` is not supported; valid values: json, tsv, md, pretty")
    );

    // An unknown value lists the legal ones (clap rejects it before dispatch).
    let assert = ai_history(tmp.path())
        .args(["list", "--format", "csv"])
        .assert()
        .failure()
        .code(2);
    let envelope = stdout_json(&assert.get_output().stdout);
    assert_eq!(envelope["error"]["type"], json!("param_error"));
    let message = envelope["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("possible values: json, table, tsv, ltsv, md, pretty"),
        "{message}"
    );
}

#[test]
fn smoke_skips_recent_single_turn_runs_without_accepting_them() {
    let tmp = test_tempdir();
    compacted_session(tmp.path());
    let older = omp_session(tmp.path());
    fs::File::open(&older)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH)
        .unwrap();
    let one_turn = fs::read_to_string(&older)
        .unwrap()
        .lines()
        .take(3)
        .collect::<Vec<_>>()
        .join("\n");
    for index in 0..12 {
        fs::write(
            older.with_file_name(format!("single-{index}.jsonl")),
            &one_turn,
        )
        .unwrap();
    }
    let result = ai_history(tmp.path())
        .args(["smoke", "--json"])
        .assert()
        .success();
    let report = stdout_json(&result.get_output().stdout);
    assert_eq!(report["sample"]["omp"]["turns"], json!(2));
    fs::remove_file(older).unwrap();
    ai_history(tmp.path())
        .args(["smoke", "--json"])
        .assert()
        .code(1);
}

/// Both reports are JSON on stdout with `ok` first. `doctor` describes the
/// roots it found with file and session counts; `smoke` reads one fixed
/// sample per provider — a Codex chain and an omp session — and really counts
/// their turns, so an empty transcript can never pass as a healthy probe.
#[test]
fn doctor_and_smoke_report_the_json_contract() {
    let tmp = test_tempdir();
    compacted_session(tmp.path());
    omp_session(tmp.path());

    let doctor = ai_history(tmp.path())
        .args(["doctor", "--format", "json"])
        .assert()
        .success();
    let report = stdout_json(&doctor.get_output().stdout);
    assert_eq!(report["ok"], json!(true));
    assert_eq!(report["domain"], json!("ai-history"));
    assert_eq!(report["version"], json!(env!("CARGO_PKG_VERSION")));
    assert!(report["binary"].as_str().unwrap().ends_with("ai-history"));
    let roots = report["session_roots"].as_array().unwrap();
    let codex = roots
        .iter()
        .find(|root| root["agent"] == json!("codex"))
        .expect("the codex root is reported");
    assert_eq!(codex["files"], json!(1));
    assert_eq!(codex["sessions"], json!(1));
    assert!(
        codex["path"].as_str().unwrap().ends_with(".codex/sessions"),
        "{codex}"
    );
    for root in roots {
        for key in ["agent", "path", "files", "sessions"] {
            assert!(root.get(key).is_some(), "root lacks {key}: {root}");
        }
    }
    let checks = report["checks"].as_array().unwrap();
    assert!(
        checks
            .iter()
            .any(|check| check["name"] == json!("session files"))
    );
    for check in checks {
        for key in ["name", "ok", "detail"] {
            assert!(check.get(key).is_some(), "check lacks {key}: {check}");
        }
    }

    let smoke = ai_history(tmp.path())
        .args(["smoke", "--format", "json"])
        .assert()
        .success();
    let report = stdout_json(&smoke.get_output().stdout);
    assert_eq!(report["ok"], json!(true));
    // The Codex sample is the chained session: its four prompts only exist
    // when the compacted history is merged into the rollout's own records.
    let codex = &report["sample"]["codex"];
    assert_eq!(codex["agent"], json!("codex"));
    assert_eq!(codex["id"], json!(SESSION_ID));
    assert_eq!(codex["turns"], json!(4));
    assert_eq!(codex["messages"], json!(6));
    assert!(codex["path"].as_str().unwrap().contains(SESSION_ID));
    let omp = &report["sample"]["omp"];
    assert_eq!(omp["agent"], json!("omp"));
    assert_eq!(omp["id"], json!("0a1b2c3d-4e5f-6789-abcd-ef0123456789"));
    assert_eq!(omp["turns"], json!(2));
    assert_eq!(omp["messages"], json!(4));
    let checks = report["checks"].as_array().unwrap();
    assert!(
        checks
            .iter()
            .any(|check| check["name"] == json!("list sessions"))
    );
    assert!(
        checks
            .iter()
            .any(|check| check["name"] == json!("read codex session"))
    );
    assert!(
        checks
            .iter()
            .any(|check| check["name"] == json!("read omp session"))
    );
    assert!(checks.iter().all(|check| check["ok"] == json!(true)));

    // Only `json` is available: another value is a parameter error naming it.
    let assert = ai_history(tmp.path())
        .args(["doctor", "--format", "table"])
        .assert()
        .failure()
        .code(2);
    let envelope = stdout_json(&assert.get_output().stdout);
    assert_eq!(envelope["error"]["type"], json!("param_error"));
    assert!(
        envelope["error"]["message"]
            .as_str()
            .unwrap()
            .contains("[possible values: json]"),
        "{envelope}"
    );

    // An empty home cannot be healthy: doctor reports an error envelope.
    let empty = test_tempdir();
    let assert = ai_history(empty.path())
        .args(["doctor", "--format", "json"])
        .assert()
        .failure()
        .code(1);
    let envelope = stdout_json(&assert.get_output().stdout);
    assert_eq!(envelope["ok"], json!(false));
    assert_eq!(envelope["error"]["type"], json!("unavailable"));
    assert!(!envelope["error"]["suggestion"].as_str().unwrap().is_empty());
}

// ─── Machine-mode failures ──────────────────────────────────────────

/// stdout always parses as JSON in machine mode, and the exit code follows
/// `error.type`.
#[test]
fn failures_keep_stdout_json_and_use_the_contract_exit_codes() {
    let tmp = test_tempdir();
    let path = compacted_session(tmp.path());
    let path = path.to_str().unwrap();

    // param_error → 2 (a clap-level conflict) …
    let assert = ai_history(tmp.path())
        .args(["get", path, "--head", "1", "--tail", "1"])
        .assert()
        .failure()
        .code(2);
    let envelope = stdout_json(&assert.get_output().stdout);
    assert_eq!(envelope["ok"], json!(false));
    assert_eq!(envelope["error"]["type"], json!("param_error"));
    assert_eq!(envelope["error"]["retryable"], json!(false));

    // … a command-level parameter error …
    let assert = ai_history(tmp.path())
        .args(["get", path, "--format", "table"])
        .assert()
        .failure()
        .code(2);
    assert_eq!(
        stdout_json(&assert.get_output().stdout)["error"]["type"],
        json!("param_error")
    );

    // … and an unknown argument.
    let assert = ai_history(tmp.path())
        .args(["get", path, "--nope"])
        .assert()
        .failure()
        .code(2);
    assert_eq!(
        stdout_json(&assert.get_output().stdout)["error"]["type"],
        json!("param_error")
    );

    // not_found → 3, with a suggestion that says what to do next.
    let assert = ai_history(tmp.path())
        .args(["get", "00000000-0000-0000-0000-000000000000"])
        .assert()
        .failure()
        .code(3);
    let envelope = stdout_json(&assert.get_output().stdout);
    assert_eq!(envelope["ok"], json!(false));
    assert_eq!(envelope["error"]["type"], json!("not_found"));
    assert_eq!(envelope["error"]["retryable"], json!(true));
    assert!(
        envelope["error"]["suggestion"]
            .as_str()
            .unwrap()
            .contains("ai-history list")
    );

    // `--json` and `--format json` both keep stdout machine-readable.
    let assert = ai_history(tmp.path())
        .args(["get", "00000000-0000-0000-0000-000000000000", "--json"])
        .assert()
        .failure()
        .code(3);
    assert_eq!(
        stdout_json(&assert.get_output().stdout)["error"]["type"],
        json!("not_found")
    );
    let assert = ai_history(tmp.path())
        .args([
            "get",
            "00000000-0000-0000-0000-000000000000",
            "--format",
            "json",
        ])
        .assert()
        .failure()
        .code(3);
    assert_eq!(
        stdout_json(&assert.get_output().stdout)["error"]["type"],
        json!("not_found")
    );
}

/// `--help` stays on stdout with code 0 even though every other failure in
/// machine mode writes an envelope there.
#[test]
fn help_is_not_an_error() {
    let tmp = test_tempdir();
    for args in [
        vec!["--help"],
        vec!["get", "--help"],
        vec!["doctor", "--help"],
    ] {
        let output = ai_history(tmp.path())
            .args(&args)
            .assert()
            .success()
            .get_output()
            .clone();
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.contains("Usage:"), "{args:?} must print usage");
        assert!(
            stdout.contains("ai-history "),
            "{args:?} must name the binary"
        );
        assert!(
            serde_json::from_str::<Value>(&stdout).is_err(),
            "{args:?} must print prose, not a JSON envelope"
        );
        assert!(
            stdout.lines().count() <= 62,
            "{args:?} help is {} lines, over the 62-line budget",
            stdout.lines().count()
        );
        assert!(
            stdout.matches("  ai-history ").count() >= 2,
            "{args:?} must show usage examples"
        );
    }
}
