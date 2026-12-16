use super::*;

#[test]
fn subagent_logs_name_their_parent_and_are_not_resumable() {
    let tmp = tempfile::tempdir().unwrap();
    let chats = tmp.path().join(".gemini/tmp/proj/chats");
    let child = chats.join("parent-uuid/zut36a.jsonl");
    std::fs::create_dir_all(child.parent().unwrap()).unwrap();
    std::fs::write(
        &child,
        "{\"sessionId\":\"zut36a\",\"projectHash\":\"h\",\"kind\":\"subagent\"}\n",
    )
    .unwrap();
    let home = tmp.path();
    assert!(PLUGIN.is_subagent(&child));
    assert_eq!(
        PLUGIN.parent_session_id(&child).as_deref(),
        Some("parent-uuid")
    );
    assert_eq!(PLUGIN.session_id(&child, home).as_deref(), Some("zut36a"));
    assert_eq!(PLUGIN.resume_args(&child, home), None);
    assert_eq!(
        PLUGIN.resolve_project(&child, home).as_deref(),
        Some("proj")
    );
    let main = chats.join("session-2026-06-11T02-44-acc93477.jsonl");
    assert!(!PLUGIN.is_subagent(&main));
    // A base directory named `tmp` with a project named `chats`.
    let nested = Path::new("/x/tmp/tmp/chats/chats/session-2026-06-11T02-44-acc93477.json");
    assert!(!PLUGIN.is_subagent(nested));
    // Extra locations keep the chats/<parent>/<id> layout.
    let extra = Path::new("/x/gemarchive/proj/chats/parent-uuid/childabc.jsonl");
    assert_eq!(
        PLUGIN.parent_session_id(extra).as_deref(),
        Some("parent-uuid")
    );
}

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn messages(path: &Path) -> Vec<(MessageRole, String)> {
    let mut out = Vec::new();
    PLUGIN.iter_messages(path, &mut |m| {
        out.push((m.role, m.text));
        true
    });
    out
}

#[test]
fn jsonl_replays_upserts_rewinds_and_checkpoints() {
    use MessageRole::{Assistant, User};
    assert_eq!(
        messages(&fixture_path("gemini_session.jsonl")),
        vec![
            (User, "draft the migration plan".to_string()),
            (Assistant, "Here is the plan.".to_string()),
            (User, "add a rollback step".to_string()),
            (Assistant, "Rollback step added.".to_string()),
            (Assistant, "Final answer.".to_string()),
        ]
    );
}

#[test]
fn jsonl_title_only_for_jsonl_without_rewind() {
    // The fixture contains a `$rewindTo`, so the title comes from replay
    let path = fixture_path("gemini_session.jsonl");
    assert_eq!(PLUGIN.resolve_title(&path, Path::new("/")), None);
    let legacy = fixture_path("gemini_session.json");
    assert_eq!(PLUGIN.resolve_title(&legacy, Path::new("/")), None);
}

#[test]
fn jsonl_checkpoint_replaces_messages() {
    let checkpoint = r#"{"sessionId":"s","projectHash":"h"}
{"id":"a","type":"user","content":[{"text":"old"}]}
{"$set":{"messages":[{"id":"b","type":"user","content":[{"text":"new"}]}]}}
{"id":"c","type":"user","content":[{"text":"next"}]}
"#;
    let ids = |data: &str| -> Vec<String> {
        JsonlSession::replay(data.as_bytes())
            .messages
            .iter()
            .map(|m| m["id"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(ids(checkpoint), ["b", "c"]);
    // Rewinding to an unknown id clears the conversation
    let reset = format!(
        "{checkpoint}{}\n{}\n",
        r#"{"$rewindTo":"missing"}"#, r#"{"id":"d","type":"user","content":"after reset"}"#
    );
    assert_eq!(ids(&reset), ["d"]);
}

#[test]
fn jsonl_session_id_prefers_latest_set() {
    let path = fixture_path("gemini_session.jsonl");
    assert_eq!(
        PLUGIN.resolve_resume_id(&path, Path::new("/")).as_deref(),
        Some("gemini-jsonl-001")
    );
    let data = br#"{"sessionId":"first","projectHash":"h"}
{"id":"m","type":"user","content":"mentions \"sessionId\""}
{"$set":{"sessionId":"second"}}
"#;
    assert_eq!(jsonl_session_id(data).as_deref(), Some("second"));
    // Blank or corrupt leading lines and whitespace inside records
    let data = b"\n{broken\n { \"sessionId\" : \"late\", \"projectHash\": \"h\" }\n";
    assert_eq!(jsonl_session_id(data).as_deref(), Some("late"));
    let data =
        b"{\"sessionId\":\"a\",\"projectHash\":\"h\"}\n { \"$set\": {\"sessionId\":\"b\"}}\n";
    assert_eq!(jsonl_session_id(data).as_deref(), Some("b"));
}

#[test]
fn jsonl_title_defers_to_replay_after_rewind() {
    let data = br#"{"sessionId":"s","projectHash":"h"}
{"id":"u1","type":"user","content":[{"text":"typo promt"}]}
{"id":"g1","type":"gemini","content":"?"}
{"$rewindTo":"u1"}
{"id":"u2","type":"user","content":[{"text":"corrected prompt\nsecond line"}]}
"#;
    let path = Path::new("/h/.gemini/tmp/p/chats/session-2026-06-01T00-00-abcd1234.jsonl");
    assert_eq!(
        PLUGIN.resolve_title_from_mmap(path, Path::new("/"), data),
        None
    );
    let first_prompt = JsonlSession::replay(data)
        .messages
        .iter()
        .find_map(|m| m["content"][0]["text"].as_str().map(str::to_string));
    assert_eq!(
        first_prompt.as_deref(),
        Some("corrected prompt\nsecond line")
    );
    let clean = br#"{"sessionId":"s","projectHash":"h"}
{"id":"u1","type":"user","content":[{"text":"first line\nsecond line"}]}
"#;
    assert_eq!(
        PLUGIN
            .resolve_title_from_mmap(path, Path::new("/"), clean)
            .as_deref(),
        Some("first line")
    );
}

#[test]
fn project_dir_named_tmp_is_not_confused_with_chats() {
    let home = Path::new("/home/u");
    let path = Path::new("/home/u/.gemini/tmp/tmp/chats/session-2026-06-01T00-00-abcd1234.jsonl");
    assert_eq!(PLUGIN.resolve_project(path, home).as_deref(), Some("tmp"));
    let logs = Path::new("/tmp/x/.gemini/tmp/proj/logs.json");
    assert_eq!(PLUGIN.resolve_project(logs, home).as_deref(), Some("proj"));
}

#[test]
fn cwd_resolves_from_project_root_then_projects_json() {
    let base = std::env::temp_dir().join(format!("ai-history-gemini-cwd-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(base.join("tmp/tmp/chats")).unwrap();
    fs::create_dir_all(base.join("tmp/myproj/chats")).unwrap();
    fs::write(base.join("tmp/tmp/.project_root"), "/tmp\n").unwrap();
    fs::write(
        base.join("projects.json"),
        r#"{"projects":{"/work/myproj":"myproj"}}"#,
    )
    .unwrap();
    let home = Path::new("/nonexistent");
    let name = "session-2026-06-01T00-00-abcd1234.jsonl";
    let tmp_session = base.join("tmp/tmp/chats").join(name);
    let proj_session = base.join("tmp/myproj/chats").join(name);
    let tmp_cwd = PLUGIN.resolve_cwd(&tmp_session, home);
    let proj_cwd = PLUGIN.resolve_cwd(&proj_session, home);
    fs::remove_dir_all(&base).unwrap();
    assert_eq!(tmp_cwd.as_deref(), Some("/tmp"));
    assert_eq!(proj_cwd.as_deref(), Some("/work/myproj"));
}

#[test]
fn file_name_time_is_utc() {
    let jst = chrono::FixedOffset::east_opt(9 * 3600).unwrap();
    assert_eq!(
        file_time_in("2026-06-11T20-44", &jst).as_deref(),
        Some("2026-06-12 05:44")
    );
    assert_eq!(file_time_in("2026-13-01T00-00", &jst), None);

    let expected = file_time_in("2026-06-11T02-44", &Local).unwrap();
    for name in [
        "session-2026-06-11T02-44-acc93477.jsonl",
        "session-2026-06-11T02-44-1-acc93477.jsonl",
        "session-2026-06-11T02-44-acc93477.json",
    ] {
        let path = PathBuf::from("/h/.gemini/tmp/p/chats").join(name);
        assert_eq!(
            PLUGIN
                .resolve_date(&path, SystemTime::UNIX_EPOCH)
                .as_deref(),
            Some(expected.as_str()),
            "{name}"
        );
    }
}
