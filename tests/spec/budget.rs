use super::*;

// ─── Budget accounting, `--at` windows, heavy fields ────────────────

/// `--budget` measures real stdout: every line's newline and the diagnostic
/// line itself are counted, and `budget_exceeded` matches the actual size.
#[test]
fn budget_accounts_for_newlines_and_the_diagnostic_line() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let path = session_with_turns(home, 8, 2, 300);
    let path = path.to_str().unwrap();

    for budget in [4000usize, 2000, 900] {
        let stdout = ai_history(home)
            .args([
                "get",
                path,
                "--budget",
                &budget.to_string(),
                "--turns",
                "0",
                "--json",
            ])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let printed = String::from_utf8(stdout.clone()).unwrap();
        let first = printed.lines().next().unwrap();
        assert!(
            first.contains("\"type\":\"diagnostic\""),
            "budget {budget}: {first}"
        );
        let diagnostic: Value = serde_json::from_str(first).unwrap();
        let _ = &diagnostic;
        assert_eq!(
            diagnostic["chars"].as_u64().unwrap() as usize,
            printed.chars().count(),
            "budget {budget}: chars must be the whole stdout, newlines included"
        );
        assert_eq!(
            diagnostic["bytes"].as_u64().unwrap() as usize,
            stdout.len(),
            "budget {budget}: bytes must be the whole stdout"
        );
        let exceeded = diagnostic["budget_exceeded"].as_bool().unwrap();
        assert_eq!(
            exceeded,
            printed.chars().count() > budget,
            "budget {budget}: budget_exceeded must match what was printed"
        );
        if exceeded {
            assert!(diagnostic["over_by"].as_u64().unwrap() > 0, "{diagnostic}");
            assert_eq!(
                diagnostic["reason"],
                json!("single_message_exceeds_budget"),
                "{diagnostic}"
            );
        }
        assert!(diagnostic["window"].is_string(), "{diagnostic}");
    }
}

/// The diagnostic object appears when (and only when) `--budget` had to drop
/// turns or could not honour the cap: a plain window (`--turn N`) keeps the
/// data stream pure.
#[test]
fn the_budget_diagnostic_only_leads_the_stream_when_it_has_something_to_say() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let path = session_with_turns(home, 6, 2, 200);
    let path = path.to_str().unwrap();

    let roomy = json_lines(
        &ai_history(home)
            .args(["get", path, "--turn", "4", "--budget", "60000", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    assert!(
        roomy[0].get("role").is_some(),
        "a budget that drops nothing keeps the data first: {roomy:?}"
    );

    let dropped = json_lines(
        &ai_history(home)
            .args(["get", path, "--budget", "1500", "--turns", "0", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    let diagnostic = &dropped[0];
    assert_eq!(diagnostic["type"], json!("diagnostic"), "{diagnostic}");
    assert!(diagnostic["omitted_turns"].is_array(), "{diagnostic}");
    assert!(
        diagnostic["retrieve"]
            .as_str()
            .unwrap()
            .contains("--from-turn")
    );
    assert_eq!(diagnostic["window"], json!("6-6"), "{diagnostic}");
    assert!(dropped[1].get("role").is_some(), "{dropped:?}");

    // A stream that never budgets has no diagnostic at all.
    let plain = get_json(home, &[path, "--turns", "2"]);
    assert!(
        plain.iter().all(|line| line.get("role").is_some()),
        "{plain:?}"
    );
}

/// A newest turn larger than the whole budget falls back to its last message;
/// only a single message larger than the budget may overshoot, and it says so.
#[test]
fn an_oversized_newest_turn_falls_back_to_its_last_message() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let path = session_with_turns(home, 2, 3, 400);
    let path = path.to_str().unwrap();

    let lines = json_lines(
        &ai_history(home)
            .args(["get", path, "--budget", "1000", "--turns", "1", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    let diagnostic = &lines[0];
    assert_eq!(diagnostic["type"], json!("diagnostic"), "{diagnostic}");
    assert_eq!(
        diagnostic["reason"],
        json!("turn_trimmed_to_last_message"),
        "{diagnostic}"
    );
    assert_eq!(diagnostic["budget_exceeded"], json!(false), "{diagnostic}");
    assert_eq!(diagnostic["over_by"], json!(0), "{diagnostic}");
    assert_eq!(
        lines.len(),
        2,
        "only the turn's last message is printed: {lines:?}"
    );
    assert_eq!(lines[1]["role"], json!("assistant"), "{lines:?}");
    // Its body is still capped by --max-chars…
    assert!(lines[1]["text"].as_str().unwrap().chars().count() <= 2000);
    // …and the whole turn is one `--turn N --full` away (`retrieve` stays for
    // whole turns dropped from the old end, `trimmed.retrieve` for this).
    assert!(diagnostic["retrieve"].is_null(), "{diagnostic}");
    assert!(
        diagnostic["trimmed"]["retrieve"]
            .as_str()
            .unwrap()
            .contains("--turn 2 --full"),
        "{diagnostic}"
    );

    // A single message larger than the budget is the only overshoot allowed.
    let tiny = json_lines(
        &ai_history(home)
            .args(["get", path, "--budget", "100", "--turns", "1", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    assert_eq!(tiny[0]["budget_exceeded"], json!(true), "{tiny:?}");
    assert_eq!(
        tiny[0]["reason"],
        json!("single_message_exceeds_budget"),
        "{tiny:?}"
    );
    assert!(tiny[0]["over_by"].as_u64().unwrap() > 0, "{tiny:?}");
}

/// `--max-chars` on `--at` keeps the match and reports offsets relative to the
/// text it prints, so a caller can highlight the returned string directly.
#[test]
fn at_truncation_keeps_the_match_and_reports_relative_offsets() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let long = format!("{}NEEDLE_TOKEN{}", "甲".repeat(400), "乙".repeat(400));
    let path = write_rollout(
        home,
        "2026/06/06",
        &format!("rollout-2026-06-06T10-00-00-{SESSION_ID}.jsonl"),
        &[
            session_meta_line(Value::Null),
            message_line("u1", "user", "look at this"),
            message_line("a1", "assistant", &long),
        ],
    );
    let path = path.to_str().unwrap();
    let hit = json_lines(
        &ai_history(home)
            .args(["search", "NEEDLE_TOKEN", "-a", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    )
    .remove(0);

    let rows = json_lines(
        &ai_history(home)
            .args([
                "get",
                path,
                "--at",
                hit["position"].as_str().unwrap(),
                "-C",
                "0",
                "--json",
                "--max-chars",
                "60",
            ])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    let row = rows
        .iter()
        .find(|row| row["selected"] == json!(true))
        .unwrap_or_else(|| panic!("no selected record in {rows:?}"));
    assert_eq!(row["kind"], json!("assistant"), "{row}");
    assert_eq!(row["truncated"], json!(true), "{row}");
    let text = row["text"].as_str().unwrap();
    assert!(text.contains("NEEDLE_TOKEN"), "{text}");
    assert!(row["omitted_before"].as_u64().unwrap() > 0, "{row}");
    assert!(row["omitted_after"].as_u64().unwrap() > 0, "{row}");
    let start = row["match_start"].as_u64().unwrap() as usize;
    let end = row["match_end"].as_u64().unwrap() as usize;
    assert_eq!(
        &text[start..end],
        "NEEDLE_TOKEN",
        "the offsets must index the printed text: {text}"
    );
    assert!(
        text.chars().count() <= 60,
        "the window stays inside the cap: {}",
        text.chars().count()
    );
}

/// `--outline` takes neither a body cap nor a budget: both are parameter
/// errors with a suggestion that names `--turns`.
#[test]
fn outline_rejects_body_caps_and_budgets() {
    let tmp = test_tempdir();
    let path = session_with_turns(tmp.path(), 3, 1, 20);
    let path = path.to_str().unwrap();

    for args in [
        vec!["--outline", "--budget", "100"],
        vec!["--outline", "--max-chars", "100"],
    ] {
        let assert = ai_history(tmp.path())
            .arg("get")
            .arg(path)
            .args(&args)
            .assert()
            .failure()
            .code(2);
        let envelope = stdout_json(&assert.get_output().stdout);
        assert_eq!(envelope["error"]["type"], json!("param_error"), "{args:?}");
        assert!(
            envelope["error"]["suggestion"]
                .as_str()
                .unwrap()
                .contains("--turns N"),
            "{args:?}: {envelope}"
        );
    }
}

/// The whole-session metadata fields are opt-in: `-o messages` (and
/// `prompts` / `responses`) needs `--full`, and says so.
#[test]
fn whole_session_metadata_fields_need_full() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let path = session_with_turns(home, 2, 1, 30);
    let path = path.to_str().unwrap();

    for field in ["messages", "prompts", "responses"] {
        let assert = ai_history(home)
            .args(["get", path, "-o", field])
            .assert()
            .failure()
            .code(2);
        let envelope = stdout_json(&assert.get_output().stdout);
        assert_eq!(envelope["error"]["type"], json!("param_error"), "{field}");
        assert!(
            envelope["error"]["message"]
                .as_str()
                .unwrap()
                .contains("--full"),
            "{field}: {envelope}"
        );
        assert!(
            envelope["error"]["suggestion"]
                .as_str()
                .unwrap()
                .contains("--full"),
            "{field}: {envelope}"
        );
        // With --full it goes through (and prints the whole session body).
        let out = ai_history(home)
            .args(["get", path, "-o", field, "--full", "--tsv"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let printed = String::from_utf8(out).unwrap();
        let expected = match field {
            "messages" | "prompts" => "question 1",
            _ => "reply 1.1",
        };
        assert!(printed.contains(expected), "{field}: {printed}");
    }
    // Lighter fields keep working without it.
    ai_history(home)
        .args(["get", path, "-o", "title,id"])
        .assert()
        .success();
}

/// A budget that both drops old turns and cuts the newest one names **both**
/// omissions, and following the two commands recovers the whole window.
#[test]
fn combined_budget_omissions_are_recoverable() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let path = session_with_turns(home, 8, 2, 200);
    let path = path.to_str().unwrap();
    let md = |args: &[&str]| -> String {
        String::from_utf8(
            ai_history(home)
                .args(["get", path])
                .args(args)
                .arg("--md")
                .assert()
                .success()
                .get_output()
                .stdout
                .clone(),
        )
        .unwrap()
    };

    let window = md(&["--turns", "6"]);
    // A budget that both drops old turns and cuts the newest one.
    let lines = [600usize, 800, 1000, 1200, 1500]
        .into_iter()
        .find_map(|budget| {
            let lines = json_lines(
                &ai_history(home)
                    .args([
                        "get",
                        path,
                        "--turns",
                        "6",
                        "--budget",
                        &budget.to_string(),
                        "--json",
                    ])
                    .assert()
                    .success()
                    .get_output()
                    .stdout,
            );
            (lines[0]["omitted_turns"].is_array() && lines[0]["trimmed"].is_object())
                .then_some(lines)
        })
        .unwrap_or_else(|| panic!("no budget forces both omissions on this session"));
    let diagnostic = &lines[0];
    assert_eq!(diagnostic["type"], json!("diagnostic"), "{diagnostic}");
    let omitted = diagnostic["omitted_turns"]
        .as_array()
        .unwrap_or_else(|| panic!("both omissions are named: {diagnostic}"));
    let trimmed = diagnostic["trimmed"]
        .as_object()
        .unwrap_or_else(|| panic!("the trimmed turn is named: {diagnostic}"));
    let (from, to) = (omitted[0].as_u64().unwrap(), omitted[1].as_u64().unwrap());
    let turn = trimmed["turn"].as_u64().unwrap();
    assert!(
        diagnostic["retrieve"]
            .as_str()
            .unwrap()
            .contains(&format!("--from-turn {from} --to-turn {to}")),
        "{diagnostic}"
    );
    assert!(
        trimmed["retrieve"]
            .as_str()
            .unwrap()
            .contains(&format!("--turn {turn} --full")),
        "{diagnostic}"
    );
    assert!(
        trimmed["chars"].as_u64().unwrap() > 0,
        "the trimmed turn reports what it lost: {diagnostic}"
    );

    // Following both commands brings the window back, in full.
    let recovered_dropped = md(&[
        "--from-turn",
        &from.to_string(),
        "--to-turn",
        &to.to_string(),
    ]);
    let recovered_trimmed = md(&["--turn", &turn.to_string(), "--full"]);
    assert!(
        recovered_trimmed.contains(&format!("question {turn}")),
        "the cut part of the newest turn comes back: {recovered_trimmed}"
    );
    let total = recovered_dropped.chars().count() + recovered_trimmed.chars().count();
    assert!(
        total >= window.chars().count(),
        "the two commands recover the whole window ({total} < {} chars)",
        window.chars().count()
    );
}
