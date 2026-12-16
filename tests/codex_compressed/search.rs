use super::*;

#[test]
fn indexed_limit_counts_hits_after_role_and_injected_text_filters() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let mut records = vec![meta(Value::Null)];
    for index in 0..65 {
        records.push(message(
            &format!("a{index}"),
            "assistant",
            "<runtime_info>needle</runtime_info>unrelated reply",
        ));
    }
    records.extend([
        message("u1", "user", "first needle"),
        message("a1-real", "assistant", "reply needle"),
        message("u2", "user", "second needle"),
        message("a2-real", "assistant", "another needle"),
    ]);
    rollout(home, "sessions", THREAD, false, &jsonl(&records));

    for kind in ["user", "assistant"] {
        let args = ["search", "-a", "--kind", kind, "needle"];
        let scanned = rows(home, &args);
        assert_eq!(scanned.len(), 2);
        for (limit, count) in [("1", 1), ("2", 2), ("0", 2)] {
            let mut indexed = args.to_vec();
            indexed.extend(["--index", "--max-matches", limit]);
            let hits = rows(home, &indexed);
            assert_eq!(hits, scanned[..count]);
            let position = hits[count - 1]["position"].as_str().unwrap();
            let opened = rows(home, &["get", THREAD, "--at", position, "-C", "0"]);
            assert_eq!(opened[0]["selected"], true);
            assert_eq!(opened[0]["text"], hits[count - 1]["snippet"]);
        }
    }
}

#[test]
fn indexed_and_streamed_hits_share_the_same_order_and_limit() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let body = include_str!("../fixtures/codex_session.jsonl");
    rollout(home, "sessions", "codex-sess-001", false, body);
    let newer = body.replace("codex-sess-001", "codex-sess-002");
    let packed = rollout(home, "sessions", "codex-sess-002", true, &newer);
    fs::rename(
        &packed,
        packed.with_file_name("rollout-2026-02-02T10-00-00-codex-sess-002.jsonl.zst"),
    )
    .unwrap();
    let scanned = rows(home, &["search", "-a", "-p", "redis"]);
    assert_eq!(scanned.len(), 2);
    assert_eq!(scanned[0]["id"], "codex-sess-002");
    assert_eq!(
        rows(home, &["search", "-a", "-p", "--index", "redis"]),
        scanned
    );
    let limited = rows(
        home,
        &[
            "search",
            "-a",
            "-p",
            "--index",
            "--max-matches",
            "1",
            "redis",
        ],
    );
    assert_eq!(limited, scanned[..1]);
}

#[test]
fn streamed_candidates_match_unfiltered_record_traversal() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let body = jsonl(&[
        meta(Value::Null),
        json!({"type":"response_item","payload":{
            "type":"function_call","arguments":{"text":"needle-in"}}}),
        json!({"type":"response_item","payload":{
            "type":"function_call_output","output":"needle-out"}}),
        message("u", "user", "🦀中文\nKelvin Straße"),
        message("a", "assistant", "   anchored answer"),
        message(
            "large",
            "user",
            &format!("{}last-token", "字".repeat(90000)),
        ),
    ])
    .replace("🦀中文", r"\ud83e\udd80\u4e2d\u6587")
    .replace("K", r"\u212a")
    .replace("assistant", r"ass\u0069stant");
    rollout(home, "archived_sessions", THREAD, true, &body);
    for (options, expected) in [
        (&["-p", r"🦀中文\nkelvin"][..], &[3][..]),
        (&["--kind", "assistant", "^anchored"], &[4]),
        (&["--kind", "tool-input", "needle-in"], &[1]),
        (&["--kind", "tool-output", "needle-out"], &[2]),
        (&["--all-words", "straße 中文"], &[3]),
        (&[r"(?:中文|last-token)"], &[3, 5]),
        (&["last-token"], &[5]),
    ] {
        let args = [&["search", "-a", "--max-matches", "0"][..], options].concat();
        let scanned = rows(home, &args);
        let indices: Vec<_> = scanned
            .iter()
            .map(|h| h["text_index"].as_u64().unwrap())
            .collect();
        assert_eq!(indices, expected, "{options:?}");
        // Indexable queries go through the separate full record scan.
        let direct = rows(home, &[&args[..], &["--index"]].concat());
        assert_eq!(scanned, direct, "{options:?}");
    }
}

#[test]
fn older_matches_fill_the_limit_after_a_sparse_recent_batch() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    for i in 0..70 {
        let id = format!("ordered-{i:02}");
        let text = if i == 1 || i >= 65 { "target" } else { "other" };
        let body = jsonl(&[meta(Value::Null), message("u", "user", text)]).replace(THREAD, &id);
        rollout(home, "archived_sessions", &id, true, &body);
    }
    let search = |limit| rows(home, &["search", "-a", "--max-matches", limit, "target"]);
    let all = search("0");
    assert_eq!(all.len(), 6);
    assert_eq!(all[0]["id"], "ordered-01");
    assert_eq!(all[1]["id"], "ordered-65");
    assert_eq!(search("1"), all[..1]);
    assert_eq!(search("2"), all[..2]);
}

#[test]
fn compressing_an_indexed_parent_drops_stale_cached_conversation() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let prefix = jsonl(&[meta(Value::Null), message("u", "user", "original prompt")]);
    let parent = rollout(home, "archived_sessions", THREAD, false, &prefix);
    let child = jsonl(&[
        meta(json!({"thread_id":THREAD, "end_byte_offset":prefix.len()})),
        message("c", "user", "child prompt"),
    ]);
    rollout(
        home,
        "sessions",
        &format!("{THREAD}_{SEGMENT}"),
        false,
        &child,
    );
    let hits = rows(home, &["search", "-a", "--index", "prompt"]);
    assert_eq!(hits.len(), 2);
    fs::write(parent.with_extension("jsonl.zst"), frame(prefix.as_bytes())).unwrap();
    fs::remove_file(parent).unwrap();
    assert_eq!(rows(home, &["search", "-a", "--index", "prompt"]), hits);
    assert_no_indexed_content(home);
}

#[test]
fn long_payload_before_record_type_cannot_fool_the_search_prefilter() {
    let tmp = TempDir::new().unwrap();
    let text = format!("{}longneedle", "z".repeat(1024));
    let line = format!(
        "{{\"payload\":{{\"type\":\"message\",\"role\":\"user\",\"content\":[{{\"type\":\"input_text\",\"text\":\"{text}\"}}]}},\"type\":\"response_item\"}}"
    );
    let body = format!("{}\n{line}\n", meta(Value::Null));
    rollout(tmp.path(), "sessions", THREAD, true, &body);
    assert_hit(tmp.path(), "longneedle", &text);
}

#[test]
fn indexed_continuation_sees_a_recovered_plain_parent() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let prefix = jsonl(&[
        meta(Value::Null),
        message("start", "user", "restoredparent"),
    ]);
    let body = jsonl(&[
        meta(json!({"thread_id":THREAD, "end_byte_offset":prefix.len()})),
        message("end", "user", "endpoint"),
    ]);
    rollout(
        home,
        "sessions",
        &format!("{THREAD}_{SEGMENT}"),
        false,
        &body,
    );
    let args = ["search", "-a", "--index", "restoredparent"];
    assert!(rows(home, &args).is_empty());
    rollout(home, "archived_sessions", THREAD, false, &prefix);
    assert_eq!(rows(home, &args).len(), 1);
}

#[test]
fn unchanged_legacy_index_refreshes_codex_prompts_only_once() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let body = jsonl(&[
        meta(Value::Null),
        message("u", "user", "# Title\nupgradeprobe"),
    ]);
    rollout(home, "sessions", THREAD, false, &body);
    let args = ["search", "-a", "--index", "-p", "upgradeprobe"];
    let expected = rows(home, &args);
    assert_eq!(expected.len(), 1);
    // Simulate the old parser skipping the whole user record. The source file
    // and its cached mtime/size are unchanged throughout the upgrade.
    let db = rusqlite::Connection::open(home.join(".ai-history/fts.db")).unwrap();
    db.execute_batch("DELETE FROM msg; ALTER TABLE files DROP COLUMN parser_revision;")
        .unwrap();
    assert_eq!(rows(home, &args), expected);
    db.execute_batch(
        "CREATE TRIGGER reject_refresh BEFORE UPDATE ON files
         BEGIN SELECT RAISE(ABORT, 'unexpected write'); END;",
    )
    .unwrap();
    assert_eq!(rows(home, &args), expected);
}
