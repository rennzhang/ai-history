use super::*;

// ─── Codex compaction history ───────────────────────────────────────

/// The records of a rollout are the conversation. A `compacted` record only
/// stands in for the prompts of a rollout file that is missing: this
/// fixture's `history_base` names a file that is not on disk, so its
/// replacement history supplies the prompts that file held, in front of the
/// records this file still has — including the one from before the
/// compaction.
#[test]
fn compaction_history_fills_in_prompts_of_a_missing_ancestor() {
    let tmp = test_tempdir();
    let path = compacted_session(tmp.path());
    let path = path.to_str().unwrap();

    let messages = get_json(tmp.path(), &[path]);
    let texts: Vec<(&str, &str)> = messages
        .iter()
        .map(|m| (m["role"].as_str().unwrap(), m["text"].as_str().unwrap()))
        .collect();
    assert_eq!(
        texts,
        vec![
            ("user", "[https://example.org/reading-demo]"),
            ("user", "请检查阅读器布局。\n标题需要换行。"),
            ("user", "缩小窗口后书签按钮还在吗？"),
            ("user", "PRE-COMPACTION-RECORD kept from the rollout file"),
            ("assistant", "TAIL assistant 1"),
            ("assistant", "TAIL assistant 2"),
        ],
        "the missing ancestor's prompts, then this file's records in order"
    );

    // The developer notice, the image part and the encrypted compaction
    // entry of the base are not message bodies.
    let body = String::from_utf8(
        ai_history(tmp.path())
            .args(["get", path])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    for absent in [
        "image_resize_notice",
        "ENCRYPTEDBLOB",
        "not a response item",
    ] {
        assert!(!body.contains(absent), "{absent} must not be a message");
    }

    // `turns` counts the merged user turns: three from the missing ancestor
    // and the one prompt this file holds itself.
    let turns = ai_history(tmp.path())
        .args(["get", path, "-o", "turns,id", "--tsv"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert_eq!(
        String::from_utf8(turns).unwrap().trim(),
        format!("4\t{SESSION_ID}")
    );
}

/// A rollout file keeps the records that came before its compaction, so an
/// intact chain is the conversation: those records — including the assistant
/// replies — are part of the session, and nothing is taken from the snapshot
/// on top of them.
#[test]
fn an_intact_chain_keeps_the_records_before_a_compaction() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let child_seg = "01900002-0000-7000-8000-000000000002";
    let root_name = format!("rollout-2026-01-01T10-00-00-{SESSION_ID}.jsonl");
    let child_name = format!("rollout-2026-02-02T10-00-00-{SESSION_ID}_{child_seg}.jsonl");

    let root_lines = vec![
        session_meta_line(Value::Null),
        message_line("root-1", "user", "root question"),
        message_line("root-2", "assistant", "root answer"),
    ];
    let root = write_rollout(home, "2026/01/01", &root_name, &root_lines);
    let cut = fs::read_to_string(&root).unwrap().len();
    let child = write_rollout(
        home,
        "2026/02/02",
        &child_name,
        &[
            session_meta_line(json!({"thread_id": SESSION_ID, "end_byte_offset": cut})),
            message_line("pre-1", "user", "pre question"),
            message_line("pre-2", "assistant", "pre answer"),
            compacted_line(&[
                ("pre-1", "pre question"),
                ("snap-1", "prompt only the snapshot has"),
            ]),
            message_line("post-1", "user", "post question"),
            message_line("post-2", "assistant", "post answer"),
        ],
    );

    let texts: Vec<(String, String)> = get_json(home, &[child.to_str().unwrap()])
        .into_iter()
        .map(|m| {
            (
                m["role"].as_str().unwrap().to_string(),
                m["text"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        texts,
        vec![
            ("user".to_string(), "root question".to_string()),
            ("assistant".to_string(), "root answer".to_string()),
            ("user".to_string(), "pre question".to_string()),
            ("assistant".to_string(), "pre answer".to_string()),
            ("user".to_string(), "post question".to_string()),
            ("assistant".to_string(), "post answer".to_string()),
        ],
        "the chain's own records, the pre-compaction ones included"
    );

    // The snapshot is not a second source for an intact chain: search does
    // not find what only it holds, and `turns` counts the three user
    // messages of the chain.
    let found = String::from_utf8(
        ai_history(home)
            .args(["search", "prompt only the snapshot has", "-a", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap();
    assert!(
        found.trim().is_empty(),
        "snapshot-only text is not part of the thread: {found}"
    );
    let turns = ai_history(home)
        .args(["get", child.to_str().unwrap(), "-o", "turns", "--tsv"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert_eq!(String::from_utf8(turns).unwrap().trim(), "3");
}

/// A snapshot stands in only for what the chain no longer holds: a prompt
/// the records still carry under the same id is not repeated, while a prompt
/// only the snapshot has is added in front of the records that remain.
#[test]
fn compaction_fallback_skips_prompts_the_records_still_hold() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let name = format!(
        "rollout-2026-03-03T10-00-00-{SESSION_ID}_01900003-0000-7000-8000-000000000003.jsonl"
    );
    let path = write_rollout(
        home,
        "2026/03/03",
        &name,
        &[
            session_meta_line(json!({
                "thread_id": "00000000-0000-0000-0000-000000000000",
                "end_byte_offset": 4096,
            })),
            message_line("kept-1", "user", "prompt the file keeps"),
            compacted_line(&[
                ("kept-1", "prompt the file keeps"),
                ("kept-1", "the snapshot rewrote this prompt"),
                ("snap-1", "prompt only the snapshot has"),
            ]),
            message_line("after-1", "assistant", "after the compaction"),
        ],
    );

    let texts: Vec<(String, String)> = get_json(home, &[path.to_str().unwrap()])
        .into_iter()
        .map(|m| {
            (
                m["role"].as_str().unwrap().to_string(),
                m["text"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        texts,
        vec![
            (
                "user".to_string(),
                "prompt only the snapshot has".to_string()
            ),
            ("user".to_string(), "prompt the file keeps".to_string()),
            ("assistant".to_string(), "after the compaction".to_string()),
        ],
        "the prompt the file no longer has, then the records it holds"
    );
    let turns = ai_history(home)
        .args(["get", path.to_str().unwrap(), "-o", "turns", "--tsv"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert_eq!(String::from_utf8(turns).unwrap().trim(), "2");
}

/// Without a compaction, a rolled session is the concatenation of its
/// rollout files (oldest first), each truncated where the next file says it
/// took over — the child re-emits that tail, so reading it twice would
/// duplicate messages.
#[test]
fn history_base_chain_concatenates_rolled_files_without_duplicates() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let (root, child) = rolled_chain(home);

    let texts = |messages: Vec<Value>| -> Vec<(String, String)> {
        messages
            .into_iter()
            .map(|m| {
                (
                    m["role"].as_str().unwrap().to_string(),
                    m["text"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    };

    assert_eq!(
        texts(get_json(home, &[child.to_str().unwrap()])),
        vec![
            ("user".to_string(), "root question".to_string()),
            ("assistant".to_string(), "root answer".to_string()),
            ("user".to_string(), "shared tail question".to_string()),
            ("assistant".to_string(), "shared tail answer".to_string()),
        ],
        "the chain, with the re-emitted tail read once"
    );

    // The root file on its own is the thread up to that file.
    assert_eq!(
        texts(get_json(home, &[root.to_str().unwrap()])),
        vec![
            ("user".to_string(), "root question".to_string()),
            ("assistant".to_string(), "root answer".to_string()),
            ("user".to_string(), "shared tail question".to_string()),
        ]
    );

    // `log` keeps one row per session id and reports the merged turn count.
    let rows = ai_history(home)
        .args(["list", "-a", "-o", "id,path,turns", "--tsv"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let rows = String::from_utf8(rows).unwrap();
    let row = rows
        .lines()
        .find(|line| line.contains(SESSION_ID))
        .expect("the session is listed");
    let columns: Vec<&str> = row.split('\t').collect();
    assert_eq!(columns.len(), 3);
    assert_eq!(columns[2], "2", "root + shared tail user turns");
    assert!(
        columns[1].ends_with(child.file_name().unwrap().to_str().unwrap()),
        "the row points at the newest file: {row}"
    );
}

// ─── Merged history is searchable ───────────────────────────────────

/// `search`, `list -q` and `get --at` share the merged record stream: the
/// prompts of the missing ancestor are found, and so is the record this file
/// holds from before its compaction.
#[test]
fn merged_history_is_searchable_and_openable() {
    let tmp = test_tempdir();
    let path = compacted_session(tmp.path());
    let path = path.to_str().unwrap();

    let hits = json_lines(
        &ai_history(tmp.path())
            .args(["search", "reading-demo", "-a", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    assert_eq!(
        hits.len(),
        1,
        "one occurrence in the missing ancestor's prompts"
    );
    assert_eq!(hits[0]["id"], json!(SESSION_ID));
    assert_eq!(hits[0]["kind"], json!("user"));
    assert_eq!(hits[0]["text_index"], json!(1));

    let listed = ai_history(tmp.path())
        .args(["list", "-a", "-q", "reading-demo", "-o", "id", "--tsv"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert_eq!(String::from_utf8(listed).unwrap().trim(), SESSION_ID);

    // The position search reported opens in the same stream.
    let position = hits[0]["position"].as_str().unwrap();
    let opened = json_lines(
        &ai_history(tmp.path())
            .args(["get", path, "--at", position, "-C", "1", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    let selected: Vec<&Value> = opened
        .iter()
        .filter(|hit| hit["selected"] == json!(true))
        .collect();
    assert_eq!(selected.len(), 1, "{opened:?}");
    assert_eq!(selected[0]["kind"], json!("user"));
    assert_eq!(selected[0]["text"], hits[0]["snippet"]);

    // The record the file holds before the compaction is part of the stream
    // and opens the same way.
    let own = json_lines(
        &ai_history(tmp.path())
            .args(["search", "PRE-COMPACTION-RECORD", "-a", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    assert_eq!(own.len(), 1, "the file's own record is one occurrence");
    assert_eq!(own[0]["id"], json!(SESSION_ID));
    assert_eq!(own[0]["kind"], json!("user"));
    let position = own[0]["position"].as_str().unwrap();
    let opened = json_lines(
        &ai_history(tmp.path())
            .args(["get", path, "--at", position, "-C", "1", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    let selected: Vec<&Value> = opened
        .iter()
        .filter(|hit| hit["selected"] == json!(true))
        .collect();
    assert_eq!(selected.len(), 1, "{opened:?}");
    assert_eq!(selected[0]["text"], own[0]["snippet"]);
}

/// `search` reports the copy of a session `list` and `get` would open, so a
/// hit's date and position always belong to a file the user can reach.
#[test]
fn search_reports_the_copy_get_would_open() {
    let tmp = test_tempdir();
    let home = tmp.path();
    // The token lives in an old copy only; the newer copy (what `list`/`get`
    // show) does not hold it.
    let older = write_rollout(
        home,
        "2026/01/01",
        &format!("rollout-2026-01-01T10-00-00-{SESSION_ID}.jsonl"),
        &[
            session_meta_line(Value::Null),
            message_line("u1", "user", "only-in-the-old-copy-zzz"),
            message_line("a1", "assistant", "old answer"),
        ],
    );
    let past = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    fs::File::options()
        .write(true)
        .open(&older)
        .unwrap()
        .set_modified(past)
        .unwrap();
    session_with_turns(home, 2, 1, 20);

    let listed = json_lines(
        &ai_history(home)
            .args(["list", "-a", "--json", "-o", "id,modified_at,path"])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    assert_eq!(listed.len(), 1, "one row per id: {listed:?}");
    let listed = &listed[0];
    assert!(
        listed["path"].as_str().unwrap().contains("2026/03/03"),
        "{listed}"
    );
    let opened = ai_history(home)
        .args(["get", SESSION_ID, "-o", "modified_at", "--tsv"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert_eq!(
        String::from_utf8(opened).unwrap().trim(),
        listed["modified_at"].as_str().unwrap(),
        "get and list agree on the session's activity time"
    );

    // The old copy is not searched: a hit there would carry a date and a
    // position `get <id>` cannot reproduce.
    let output = ai_history(home)
        .args(["search", "only-in-the-old-copy-zzz", "-a", "--json"])
        .assert()
        .success()
        .get_output()
        .clone();
    assert!(
        output.stdout.is_empty(),
        "search must skip copies list/get do not open: {}",
        String::from_utf8_lossy(&output.stdout)
    );
}

/// A rolled Codex thread is searched as the whole chain: text that `get`
/// prints from an ancestor segment must be found by `search` and `list -q`.
/// (The single-file byte prefilters cannot stand in for the chain — that was
/// a real miss: `get --turn N` showed the record, `search` found nothing.)
#[test]
fn search_finds_ancestor_segments_of_a_rolled_codex_thread() {
    let tmp = test_tempdir();
    let home = tmp.path();
    let child_seg = "01900002-0000-7000-8000-000000000002";
    let root_name = format!("rollout-2026-01-01T10-00-00-{SESSION_ID}.jsonl");
    let child_name = format!("rollout-2026-02-02T10-00-00-{SESSION_ID}_{child_seg}.jsonl");
    let phrase = "ancestor-only-needle-zzz";
    let root = write_rollout(
        home,
        "2026/01/01",
        &root_name,
        &[
            session_meta_line(Value::Null),
            message_line("root-1", "user", phrase),
            message_line("root-2", "assistant", "root answer"),
        ],
    );
    let cut = fs::read_to_string(&root).unwrap().len();
    let child = write_rollout(
        home,
        "2026/02/02",
        &child_name,
        &[
            session_meta_line(json!({"thread_id": SESSION_ID, "end_byte_offset": cut})),
            message_line("child-1", "user", "child question"),
            message_line("child-2", "assistant", "child answer"),
        ],
    );
    let child = child.to_str().unwrap();

    // `get` prints the ancestor's record…
    let printed = get_json(home, &[child, "--turns", "0"]);
    assert!(
        printed
            .iter()
            .any(|message| message["text"] == json!(phrase)),
        "get must show the ancestor's record: {printed:?}"
    );

    // …and both query paths find it.
    let probe = ai_history(home)
        .args(["search", phrase, "-a", "--json"])
        .assert()
        .success()
        .get_output()
        .clone();
    let hits = json_lines(&probe.stdout);
    assert_eq!(
        hits.len(),
        1,
        "search must find what get prints: {hits:?}\n{}",
        String::from_utf8_lossy(&probe.stderr)
    );
    assert_eq!(hits[0]["kind"], json!("user"), "{hits:?}");
    assert_eq!(hits[0]["id"], json!(SESSION_ID), "{hits:?}");

    let listed = json_lines(
        &ai_history(home)
            .args(["list", "-q", phrase, "-a", "--json", "-o", "id"])
            .assert()
            .success()
            .get_output()
            .stdout,
    );
    assert_eq!(listed.len(), 1, "list -q must find it too: {listed:?}");
    assert_eq!(listed[0]["id"], json!(SESSION_ID), "{listed:?}");
}
