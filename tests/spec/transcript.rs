use super::*;

/// A transcript is grouped into turns, a turn's non-concluding assistant
/// messages fold to one "过程" line, and the meta header opens the body.
#[test]
fn turns_group_messages_and_fold_process_replies() {
    let tmp = test_tempdir();
    let path = session_with_turns(tmp.path(), 2, 3, 20);
    let path = path.to_str().unwrap();

    let md = String::from_utf8(
        ai_history(tmp.path())
            .args(["get", path, "--turns", "0", "--md"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    let header = md.lines().next().unwrap();
    assert!(header.starts_with("[ai-history] "), "{header}");
    assert!(header.contains(" · codex · "), "{header}");
    assert!(header.contains("轮 1–2/2 · 显示 "), "{header}");
    assert!(header.ends_with(" 字符"), "{header}");
    // One title per turn, numbered through the whole session.
    assert_eq!(md.matches("### 轮 1").count(), 1);
    assert_eq!(md.matches("### 轮 2").count(), 1);
    // The process replies fold, the conclusion does not.
    assert!(md.contains("**Assistant** 1/3 · 20 字符 · 过程 — reply 1.1 xxxxxxxxxx…"));
    assert!(md.contains("**Assistant** 2/3 · 20 字符 · 过程 — reply 1.2 xxxxxxxxxx…"));
    assert!(md.contains("**Assistant**\n\n> reply 1.3 xxxxxxxxxx"));
    // Session markdown cannot be mistaken for the document's structure.
    assert!(md.contains("> question 1"));

    let pretty = String::from_utf8(
        ai_history(tmp.path())
            .args(["get", path, "--turns", "1"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    assert!(pretty.contains(">>> 轮 2"), "{pretty}");
    assert!(
        !pretty.contains(">>> 轮 1"),
        "a one-turn window keeps one turn"
    );
    assert!(pretty.contains("轮 2–2/2"), "{pretty}");
    let title = pretty.lines().find(|l| l.starts_with(">>> ")).unwrap();
    let stamped = title.trim_start_matches(">>> 轮 2 · ");
    // A real timestamp is printed (local time; the zone is not fixed here).
    assert_eq!(stamped.len(), 16, "{title}");
    assert_eq!(stamped.as_bytes()[4], b'-', "{title}");
}

/// `--full` prints every message whole: no folding, no truncation, no budget.
#[test]
fn full_disables_folding_truncation_and_budget() {
    let tmp = test_tempdir();
    let path = session_with_turns(tmp.path(), 3, 2, 3000);
    let path = path.to_str().unwrap();

    let folded = String::from_utf8(
        ai_history(tmp.path())
            .args(["get", path, "--md"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    assert!(folded.contains("· 过程 — "), "{folded}");
    assert!(folded.contains("[省略 "), "{folded}");

    let full = String::from_utf8(
        ai_history(tmp.path())
            .args(["get", path, "--md", "--full"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    assert!(!full.contains("· 过程 — "), "no folding under --full");
    assert!(!full.contains("[省略 "), "no truncation under --full");
    assert_eq!(
        full.matches("**Assistant**\n").count(),
        6,
        "every reply is its own block"
    );
    assert!(
        full.contains(&"x".repeat(2900)),
        "the whole body is printed"
    );

    let json = get_json(tmp.path(), &[path, "--full"]);
    assert!(json.iter().all(|m| m["truncated"] == json!(false)));
    assert!(json.iter().all(|m| m["omitted_chars"] == json!(0)));
}

/// A body longer than `--max-chars` keeps both ends around a marker that
/// names the window printing it whole; the JSON reports the omission.
#[test]
fn long_messages_keep_both_ends_and_a_retrieval_marker() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let name = format!("rollout-2026-04-04T10-00-00-{SESSION_ID}.jsonl");
    let text = format!("{}{}{}", "H".repeat(1200), "MIDDLE", "T".repeat(1200));
    let path = write_rollout(
        home,
        "2026/04/04",
        &name,
        &[
            session_meta_line(Value::Null),
            timestamped_message_line("u1", "user", "long one", "2026-04-04T01:00:00.000Z"),
            timestamped_message_line("a1", "assistant", &text, "2026-04-04T01:00:01.000Z"),
        ],
    );
    let path = path.to_str().unwrap();

    // 2406 characters, 700 kept at each end.
    let marker = "[省略 1006 字符 · 展开：--turn 1 --full]";
    let md = String::from_utf8(
        ai_history(home)
            .args(["get", path, "--md"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    assert!(md.contains(marker), "{md}");
    assert!(
        md.contains(&format!("> {}", "H".repeat(700))),
        "head is kept"
    );
    assert!(md.contains(&"T".repeat(700)), "tail is kept");
    assert!(
        !md.contains(&"H".repeat(701)),
        "only the head budget is kept"
    );

    // A smaller budget halves the kept ends so something is always omitted.
    let small = String::from_utf8(
        ai_history(home)
            .args(["get", path, "--max-chars", "300", "--md"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    assert!(
        small.contains("[省略 2106 字符 · 展开：--turn 1 --full]"),
        "{small}"
    );
    assert!(!small.contains(&"H".repeat(151)));

    let json = get_json(home, &[path]);
    assert_eq!(json[1]["truncated"], json!(true));
    assert_eq!(json[1]["omitted_chars"], json!(1006));
    let json_text = json[1]["text"].as_str().unwrap();
    assert!(json_text.contains(marker), "{json_text}");
    assert!(json_text.starts_with(&"H".repeat(700)));
    assert!(json_text.ends_with(&"T".repeat(700)));

    // Messages under the limit keep the old shape, with the new fields added.
    assert_eq!(json[0]["role"], json!("user"));
    assert_eq!(json[0]["text"], json!("long one"));
    assert_eq!(json[0]["truncated"], json!(false));
    assert_eq!(json[0]["omitted_chars"], json!(0));
    assert!(json[0].get("ts").is_some(), "a stamped record carries ts");

    // A record without a timestamp is never given one.
    let plain = get_json(home, &[compacted_session(home).to_str().unwrap()]);
    assert!(
        plain.iter().all(|m| m.get("ts").is_none()),
        "no fabricated timestamps: {plain:?}"
    );
}

fn assert_budget_retrieval(home: &Path, md: &str) {
    // The placeholder names the dropped range and the command that prints it
    // back — and that command really reproduces exactly that range.
    let placeholder = md
        .lines()
        .find(|line| line.contains("未显示"))
        .unwrap_or_else(|| panic!("no placeholder in {md}"));
    assert!(
        placeholder.starts_with("[轮 1–3 未显示 · 共 306 字符 · 取回：ai-history get "),
        "{placeholder}"
    );
    let command = placeholder
        .split("取回：")
        .nth(1)
        .unwrap()
        .trim_end_matches(']');
    let command = command
        .strip_prefix("ai-history ")
        .unwrap_or_else(|| panic!("not a runnable command: {command}"));
    let args: Vec<String> = command
        .split(' ')
        .map(|part| part.trim_matches('\'').to_string())
        .collect();
    assert_eq!(args[0], "get", "{command}");
    let restored = String::from_utf8(
        ai_history(home)
            .args(&args)
            .arg("--md")
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    let restored_header = restored.lines().next().unwrap();
    assert!(
        restored_header.contains("轮 1–3/5"),
        "the printed command must return the dropped range: {restored_header}"
    );
    assert!(
        restored_header.contains("显示 306/306 字符"),
        "{restored_header}"
    );
}

/// `--budget` is a hard cap on the printed output: whole turns are dropped
/// from the old end until it fits, the placeholder names the dropped range
/// *and the command that prints it back*, and the newest turn is never
/// dropped — an overshoot is reported instead of hidden.
#[test]
fn budget_drops_whole_turns_from_the_old_end() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let name = format!("rollout-2026-04-05T10-00-00-{SESSION_ID}.jsonl");
    let mut lines = vec![session_meta_line(Value::Null)];
    for turn in 1..=5 {
        lines.push(message_line(&format!("u{turn}"), "user", &"q".repeat(2)));
        // 100 characters of body → 102 printed characters per turn.
        lines.push(message_line(
            &format!("a{turn}"),
            "assistant",
            &"a".repeat(100),
        ));
    }
    let path = write_rollout(home, "2026/04/05", &name, &lines);
    let path = path.to_str().unwrap();

    let run_md = |args: &[&str]| -> String {
        String::from_utf8(
            ai_history(home)
                .arg("get")
                .arg(path)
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

    // A budget the whole transcript does not fit under: the oldest turns are
    // dropped and everything that is printed stays inside the cap.
    let md = run_md(&["--budget", "600"]);
    assert!(
        md.chars().count() <= 600,
        "the printed output must fit the budget: {} chars\n{md}",
        md.chars().count()
    );
    let header = md.lines().next().unwrap();
    assert!(header.contains("轮 4–5/5"), "{header}");
    assert!(header.contains("显示 204/510 字符"), "{header}");
    assert!(!md.contains("budget_exceeded"), "{md}");
    assert!(md.contains("### 轮 4") && md.contains("### 轮 5"), "{md}");
    assert!(!md.contains("### 轮 3"), "{md}");

    assert_budget_retrieval(home, &md);

    // The same budget in `--json` drops the same turns and leads the stream
    // with one notice object instead of a placeholder line.
    let raw = ai_history(home)
        .args(["get", path, "--budget", "600", "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let printed = String::from_utf8(raw.clone()).unwrap();
    assert!(
        printed.chars().count() <= 600,
        "the whole JSON stream must fit the budget: {} chars\n{printed}",
        printed.chars().count()
    );
    let json = json_lines(&raw);
    let notice = &json[0];
    assert_eq!(notice["budget_exceeded"], json!(false), "{notice}");
    assert_eq!(notice["omitted_turns"], json!([1, 4]), "{notice}");
    assert_eq!(notice["omitted_chars"], json!(408), "{notice}");
    assert_eq!(notice["budget"], json!(600), "{notice}");
    assert!(
        notice["retrieve"]
            .as_str()
            .unwrap()
            .contains("--from-turn 1 --to-turn 4"),
        "{notice}"
    );
    assert_eq!(
        json[1..]
            .iter()
            .map(|message| message["role"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["user", "assistant"],
        "{json:?}"
    );
    assert_eq!(json[1]["text"], json!("qq"));
    assert!(json.len() < 6, "the dropped turns are gone: {json:?}");

    // A budget smaller than the newest turn alone keeps it and says so.
    let tiny = run_md(&["--budget", "300"]);
    assert!(tiny.contains("轮 5–5/5"), "{tiny}");
    assert!(tiny.contains("[budget_exceeded · 正文 "), "{tiny}");
    assert!(tiny.contains("> 预算 300 · 超出 "), "{tiny}");
    assert!(
        tiny.contains("原因：single_message_exceeds_budget"),
        "{tiny}"
    );
    assert!(
        tiny.contains("[轮 1–4 未显示 · 共 408 字符 · 取回：ai-history get "),
        "{tiny}"
    );
    assert!(tiny.contains("### 轮 5"), "{tiny}");
    assert!(!tiny.contains("### 轮 4"), "{tiny}");
    // The turn's own user message went with the fallback: only its last
    // message is printed, and the whole turn is one `--turn 5 --full` away.
    assert!(!tiny.contains("> qq"), "{tiny}");

    // A budget the whole transcript already fits changes nothing.
    let roomy = run_md(&["--budget", "10000"]);
    assert!(!roomy.contains("未显示"), "{roomy}");
    assert!(!roomy.contains("budget_exceeded"), "{roomy}");
    assert!(roomy.contains("轮 1–5/5"), "{roomy}");
}

/// `--outline` numbers turns through the whole session, pages with `--turns`,
/// and every row expands to exactly its own turn with `--turn N`.
#[test]
fn outline_rows_expand_to_the_turn_they_number() {
    let tmp = test_tempdir();
    let path = session_with_turns(tmp.path(), 5, 2, 30);
    let path = path.to_str().unwrap();

    let rows = json_lines(
        &ai_history(tmp.path())
            .args(["get", path, "--outline", "--json", "--turns", "0"])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    assert_eq!(rows.len(), 5);
    for (index, row) in rows.iter().enumerate() {
        let turn = index + 1;
        assert_eq!(row["turn"], json!(turn));
        assert_eq!(row["total_turns"], json!(5));
        assert_eq!(row["user"]["text"], json!(format!("question {turn}")));
        assert_eq!(row["assistant"]["messages"], json!(2));
        assert_eq!(row["assistant"]["process"], json!(1));
        assert_eq!(row["tools"], json!([]));
        assert_eq!(
            row["assistant"]["text"],
            json!(format!("reply {turn}.2 {}", "x".repeat(20)))
        );

        // The row's numbers describe exactly the turn `--turn N` prints.
        let messages = get_json(tmp.path(), &[path, "--turn", &turn.to_string()]);
        assert_eq!(messages[0]["role"], json!("user"));
        assert_eq!(
            row["user"]["chars"],
            json!(messages[0]["text"].as_str().unwrap().chars().count())
        );
        assert_eq!(
            row["assistant"]["chars"],
            json!(
                messages[1..]
                    .iter()
                    .map(|m| m["text"].as_str().unwrap().chars().count())
                    .sum::<usize>()
            )
        );
        assert_eq!(
            messages.len(),
            1 + row["assistant"]["messages"].as_u64().unwrap() as usize
        );
    }

    // The first line names the printed range and the session's total, and
    // `--turns N` takes the newest N turns — the same direction as the
    // transcript windows.
    let page = String::from_utf8(
        ai_history(tmp.path())
            .args(["get", path, "--outline", "--turns", "3"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    let lines: Vec<&str> = page.lines().filter(|line| !line.is_empty()).collect();
    assert_eq!(lines.len(), 4, "{page}");
    assert!(
        lines[0].starts_with("[ai-history] ") && lines[0].ends_with("轮 3–5/5"),
        "{page}"
    );
    for (index, line) in lines[1..].iter().enumerate() {
        assert!(line.starts_with(&format!("[{}] ", index + 3)), "{line}");
    }
    assert!(lines[1].contains("user 10 · ai 2条/60 · "), "{page}");
    assert!(
        !page.contains("[2] "),
        "only the newest turns are paged: {page}"
    );

    let md = String::from_utf8(
        ai_history(tmp.path())
            .args(["get", path, "--outline", "--md", "--turns", "2"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    let md_lines: Vec<&str> = md.lines().filter(|line| !line.is_empty()).collect();
    assert!(md_lines[0].starts_with("[ai-history] "), "{md}");
    assert!(md_lines[0].ends_with("轮 4–5/5"), "{md}");
    assert!(md_lines[1].starts_with("- [4] "), "{md}");
    assert!(md_lines[2].starts_with("- [5] "), "{md}");
    assert_eq!(md_lines.len(), 3, "{md}");

    // The default page is the newest 40 rows, and a session that has fewer
    // prints all of them, under the same header.
    let all = String::from_utf8(
        ai_history(tmp.path())
            .args(["get", path, "--outline"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    assert_eq!(
        all.lines().filter(|line| !line.is_empty()).count(),
        6,
        "{all}"
    );
    assert!(all.starts_with("[ai-history] "), "{all}");
    assert!(all.contains("轮 1–5/5"), "{all}");
    assert!(all.contains("[1] ") && all.contains("[5] "), "{all}");
}

/// `--kind` hides a conversation side without renumbering turns: turn 2 is
/// still turn 2 when only the assistant is printed.
#[test]
fn get_kind_filters_roles_without_renumbering_turns() {
    let tmp = test_tempdir();
    let path = session_with_turns(tmp.path(), 3, 2, 20);
    let path = path.to_str().unwrap();

    let user_only = get_json(tmp.path(), &[path, "--turns", "0", "--kind", "user"]);
    assert!(
        user_only.iter().all(|m| m["role"] == "user"),
        "{user_only:?}"
    );
    assert_eq!(user_only.len(), 3);

    let ai_only = get_json(tmp.path(), &[path, "--turn", "2", "--kind", "assistant"]);
    assert!(
        ai_only.iter().all(|m| m["role"] == "assistant"),
        "{ai_only:?}"
    );
    assert_eq!(ai_only.len(), 2);
    assert!(
        ai_only[1]["text"]
            .as_str()
            .unwrap()
            .starts_with("reply 2.2"),
        "{ai_only:?}"
    );

    let md = String::from_utf8(
        ai_history(tmp.path())
            .args(["get", path, "--turn", "2", "--kind", "assistant", "--md"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    assert!(md.contains("### 轮 2"), "{md}");
    assert!(!md.contains("**User**"), "{md}");
    assert!(md.contains("**Assistant**"), "{md}");

    let outline = json_lines(
        &ai_history(tmp.path())
            .args([
                "get",
                path,
                "--outline",
                "--json",
                "--turns",
                "0",
                "--kind",
                "assistant",
            ])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    assert_eq!(outline.len(), 3);
    assert_eq!(outline[1]["turn"], json!(2));
    assert!(outline[1].get("user").is_none(), "{:?}", outline[1]);
    assert_eq!(outline[1]["assistant"]["messages"], json!(2));

    let pretty = String::from_utf8(
        ai_history(tmp.path())
            .args([
                "get",
                path,
                "--outline",
                "--turns",
                "1",
                "--kind",
                "assistant",
            ])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    assert!(pretty.contains("A: reply 3.2"), "{pretty}");
    assert!(!pretty.contains("U:"), "{pretty}");

    let both = String::from_utf8(
        ai_history(tmp.path())
            .args(["get", path, "--outline", "--turns", "1"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    assert!(both.contains("U: question 3"), "{both}");
    assert!(both.contains("A: reply 3.2"), "{both}");

    for args in [
        vec!["--raw", "--kind", "user"],
        vec!["-o", "title", "--kind", "user"],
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
    }
}

/// The window and budget flags reject impossible combinations as
/// `param_error` + exit 2, and a turn beyond the session names its range.
#[test]
fn transcript_flag_combinations_are_parameter_errors() {
    let tmp = test_tempdir();
    let path = session_with_turns(tmp.path(), 2, 1, 10);
    let path = path.to_str().unwrap();

    for args in [
        vec!["--full", "--max-chars", "100"],
        vec!["--full", "--budget", "100"],
        vec!["--outline", "--head", "1"],
        vec!["--outline", "--turn", "1"],
        vec!["--turn", "1", "--turns", "1"],
        vec!["--turn", "1", "--tail", "1"],
        vec!["--max-chars", "100", "-o", "id"],
        vec!["--budget", "100", "--tsv"],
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
    }

    // A turn past the last one is a parameter error naming the valid range.
    let assert = ai_history(tmp.path())
        .args(["get", path, "--turn", "9"])
        .assert()
        .failure()
        .code(2);
    let envelope = stdout_json(&assert.get_output().stdout);
    assert_eq!(envelope["error"]["type"], json!("param_error"));
    assert!(
        envelope["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Invalid turn 9"),
        "{envelope}"
    );
}

/// `--at` and the transcript windows stay compatible with the new flags; the
/// JSON contract keeps its per-message lines and old keys.
#[test]
fn json_transcript_keeps_one_message_per_line_and_old_keys() {
    let tmp = test_tempdir();
    let path = session_with_turns(tmp.path(), 2, 2, 20);
    let path = path.to_str().unwrap();

    let messages = get_json(tmp.path(), &[path]);
    assert_eq!(messages.len(), 6);
    for message in &messages {
        let object = message.as_object().unwrap();
        assert!(object.contains_key("role"), "{message}");
        assert!(object.contains_key("text"), "{message}");
        assert_eq!(object["truncated"], json!(false));
        assert_eq!(object["omitted_chars"], json!(0));
        // role, text, ts, truncated, omitted_chars — no extra lines, no
        // separate header object.
        assert_eq!(object.len(), 5, "{message}");
    }
    let roles: Vec<&str> = messages
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();
    assert_eq!(
        roles,
        [
            "user",
            "assistant",
            "assistant",
            "user",
            "assistant",
            "assistant"
        ]
    );

    // The windows keep selecting the same messages they did before.
    assert_eq!(get_json(tmp.path(), &[path, "--turns", "1"]).len(), 3);
    assert_eq!(get_json(tmp.path(), &[path, "--tail", "2"]).len(), 2);
    assert_eq!(get_json(tmp.path(), &[path, "--head", "2"]).len(), 2);
    assert_eq!(get_json(tmp.path(), &[path, "--turn", "1"]).len(), 3);
}
