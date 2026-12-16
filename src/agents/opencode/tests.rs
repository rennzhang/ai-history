use super::*;

/// Create a minimal opencode database (WAL mode, like opencode itself).
/// The writer connection is closed before returning, so the -wal/-shm
/// files are gone when the plugin opens it read-only.
fn create_db(dir: &Path) -> PathBuf {
    let db = dir.join(".local/share/opencode/opencode.db");
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        r#"
        PRAGMA journal_mode = WAL;
        CREATE TABLE session (id TEXT PRIMARY KEY, project_id TEXT NOT NULL,
            parent_id TEXT, slug TEXT NOT NULL, directory TEXT NOT NULL,
            title TEXT NOT NULL, version TEXT NOT NULL,
            time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL);
        CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT NOT NULL,
            time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL,
            data TEXT NOT NULL);
        CREATE TABLE part (id TEXT PRIMARY KEY, message_id TEXT NOT NULL,
            session_id TEXT NOT NULL, time_created INTEGER NOT NULL,
            time_updated INTEGER NOT NULL, data TEXT NOT NULL);
        INSERT INTO session VALUES
            ('ses_aaa', 'p', NULL, 'a', '/data/home/me/proj', 'My title', '1',
             1700000000000, 1700000100000),
            ('ses_child', 'p', 'ses_aaa', 'c', '/data/home/me/proj', 'Subagent', '1',
             1700000000000, 1700000200000),
            ('ses_empty', 'p', NULL, 'e', '/data/home/me/proj',
             'New session - 2026-09-26T05:01:52.113Z', '1', 1700000000000, 1700000000000);
        INSERT INTO message VALUES
            ('msg_1', 'ses_aaa', 1, 1, '{"role":"user","time":{"created":1}}'),
            ('msg_2', 'ses_aaa', 2, 2, '{"role":"assistant","time":{"created":2}}'),
            ('msg_3', 'ses_aaa', 3, 3, '{"role":"assistant","time":{"created":3}}'),
            ('msg_4', 'ses_aaa', 4, 4, '{"role":"assistant","summary":true,"mode":"compaction"}'),
            ('msg_5', 'ses_aaa', 5, 5, '{"role":"user","summary":{"diffs":[]}}');
        INSERT INTO part VALUES
            ('prt_1', 'msg_1', 'ses_aaa', 1, 1, '{"type":"text","text":"hello there"}'),
            ('prt_2', 'msg_1', 'ses_aaa', 1, 1,
             '{"type":"text","text":"Called the Read tool","synthetic":true}'),
            ('prt_3', 'msg_2', 'ses_aaa', 2, 2,
             '{"type":"tool","tool":"bash","state":{"output":"needle-in-tool"}}'),
            ('prt_4', 'msg_3', 'ses_aaa', 3, 3, '{"type":"reasoning","text":"thinking"}'),
            ('prt_5', 'msg_3', 'ses_aaa', 3, 3, '{"type":"text","text":"hi back"}'),
            ('prt_6', 'msg_3', 'ses_aaa', 3, 3, '{"type":"text","text":"skip","ignored":true}'),
            ('prt_7', 'msg_4', 'ses_aaa', 4, 4, '{"type":"text","text":"compaction summary"}'),
            ('prt_8', 'msg_5', 'ses_aaa', 5, 5, '{"type":"text","text":"second prompt"}');
        "#,
    )
    .unwrap();
    drop(conn);
    db
}

fn collect_messages(path: &Path) -> Vec<Message> {
    let mut msgs = Vec::new();
    PLUGIN.iter_messages(path, &mut |m| {
        msgs.push(m);
        true
    });
    msgs
}

#[test]
fn expands_child_sessions_as_subagents() {
    let tmp = tempfile::tempdir().unwrap();
    let db = create_db(tmp.path());
    let mut sessions = PLUGIN.expand_sessions(&db).unwrap();
    sessions.sort();
    assert_eq!(
        sessions,
        vec![
            (db.join("ses_aaa"), millis_to_system_time(1700000100000)),
            (db.join("ses_child"), millis_to_system_time(1700000200000)),
            (db.join("ses_empty"), millis_to_system_time(1700000000000)),
        ]
    );
    assert!(PLUGIN.is_subagent(&db.join("ses_child")));
    assert_eq!(
        PLUGIN.parent_session_id(&db.join("ses_child")).as_deref(),
        Some("ses_aaa")
    );
    assert!(!PLUGIN.is_subagent(&db.join("ses_aaa")));
}

#[test]
fn opening_does_not_create_wal_files() {
    let tmp = tempfile::tempdir().unwrap();
    let db = create_db(tmp.path());
    PLUGIN.expand_sessions(&db).unwrap();
    assert!(!db.with_file_name("opencode.db-wal").exists());
    assert!(!db.with_file_name("opencode.db-shm").exists());
}

#[test]
fn parses_user_and_assistant_text_parts() {
    let tmp = tempfile::tempdir().unwrap();
    let db = create_db(tmp.path());
    let expected = vec![
        Message::user("hello there".to_string()),
        Message::assistant("hi back".to_string()),
        Message::user("second prompt".to_string()),
    ];
    let path = db.join("ses_aaa");
    assert_eq!(collect_messages(&path), expected);

    // The full-text export parses to the same messages.
    let bytes = PLUGIN.session_bytes(&path).unwrap();
    let mut from_bytes = Vec::new();
    PLUGIN.iter_messages_from_bytes(&path, &bytes, &mut |m| {
        from_bytes.push(m);
        true
    });
    assert_eq!(from_bytes, expected);
}

#[test]
fn iteration_stops_when_visitor_returns_false() {
    let tmp = tempfile::tempdir().unwrap();
    let db = create_db(tmp.path());
    let mut count = 0;
    PLUGIN.iter_messages(&db.join("ses_aaa"), &mut |_| {
        count += 1;
        false
    });
    assert_eq!(count, 1);
}

#[test]
fn session_bytes_include_tool_output_and_match_size() {
    let tmp = tempfile::tempdir().unwrap();
    let db = create_db(tmp.path());
    let path = db.join("ses_aaa");
    let bytes = PLUGIN.session_bytes(&path).unwrap();
    let text = std::str::from_utf8(&bytes).unwrap();
    assert!(text.contains("needle-in-tool"));
    assert_eq!(text.lines().count(), 5);
    assert_eq!(PLUGIN.raw_content(&path).as_deref(), Some(text));
    assert_eq!(PLUGIN.session_size(&path), Some(bytes.len() as u64));
}

#[test]
fn empty_session_has_empty_content() {
    let tmp = tempfile::tempdir().unwrap();
    let db = create_db(tmp.path());
    let path = db.join("ses_empty");
    assert_eq!(PLUGIN.raw_content(&path).as_deref(), Some(""));
    assert_eq!(PLUGIN.session_size(&path), Some(0));
    assert!(collect_messages(&path).is_empty());
}

#[test]
fn resolves_metadata_from_session_row() {
    let tmp = tempfile::tempdir().unwrap();
    let db = create_db(tmp.path());
    let path = db.join("ses_aaa");
    let home = tmp.path();
    assert_eq!(
        PLUGIN.resolve_cwd(&path, home).as_deref(),
        Some("/data/home/me/proj")
    );
    assert_eq!(
        PLUGIN.resolve_title(&path, home).as_deref(),
        Some("My title")
    );
    assert_eq!(
        PLUGIN.session_mtime(&path),
        Some(millis_to_system_time(1700000100000))
    );
    assert_eq!(
        PLUGIN.session_created(&path),
        Some(millis_to_system_time(1700000000000))
    );
    assert_eq!(
        PLUGIN.resume_args(&path, home),
        Some(vec![
            "opencode".to_string(),
            "--session".to_string(),
            "ses_aaa".to_string()
        ])
    );
}

#[test]
fn placeholder_title_is_ignored() {
    let tmp = tempfile::tempdir().unwrap();
    let db = create_db(tmp.path());
    assert_eq!(
        PLUGIN.resolve_title(&db.join("ses_empty"), tmp.path()),
        None
    );
}

#[test]
fn project_raw_is_home_relative_when_cwd_is_under_home() {
    let tmp = tempfile::tempdir().unwrap();
    let db = create_db(tmp.path());
    let home = Path::new("/data/home/me");
    assert_eq!(
        PLUGIN.resolve_project(&db.join("ses_aaa"), home).as_deref(),
        Some("proj")
    );
}

#[test]
fn missing_sessions_do_not_exist() {
    let tmp = tempfile::tempdir().unwrap();
    let db = create_db(tmp.path());
    assert_eq!(PLUGIN.session_mtime(&db.join("ses_nope")), None);
    assert_eq!(
        PLUGIN.session_mtime(&db.join("ses_child")),
        Some(millis_to_system_time(1700000200000))
    );
    assert_eq!(PLUGIN.session_mtime(&tmp.path().join("x.db/ses_aaa")), None);
    assert!(PLUGIN.session_bytes(&db.join("ses_nope")).is_none());
    assert_eq!(PLUGIN.session_size(&db.join("ses_nope")), None);
}

#[test]
fn unreadable_database_expands_to_no_sessions() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("opencode.db");
    std::fs::write(&db, "not a database").unwrap();
    assert_eq!(PLUGIN.expand_sessions(&db), Some(Vec::new()));
}

#[test]
fn out_of_range_timestamps_are_clamped() {
    assert_eq!(millis_to_system_time(-1), UNIX_EPOCH);
    assert_eq!(
        millis_to_system_time(i64::MAX),
        millis_to_system_time(MAX_MILLIS)
    );
    // Must not panic when formatted.
    super::super::common::format_mtime(millis_to_system_time(i64::MAX));
}

#[test]
fn text_part_with_non_compact_json_is_found() {
    let tmp = tempfile::tempdir().unwrap();
    let db = create_db(tmp.path());
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        r#"
        INSERT INTO session VALUES ('ses_sp', 'p', NULL, 's', '/x', 'Spaced', '1', 1, 1);
        INSERT INTO message VALUES ('msg_s', 'ses_sp', 1, 1, '{"role": "user"}');
        INSERT INTO part VALUES ('prt_s', 'msg_s', 'ses_sp', 1, 1, '{"type": "text", "text": "spaced"}');
        "#,
    )
    .unwrap();
    drop(conn);
    assert_eq!(
        collect_messages(&db.join("ses_sp")),
        vec![Message::user("spaced".to_string())]
    );
}

#[test]
fn empty_session_has_no_search_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let db = create_db(tmp.path());
    assert!(PLUGIN.session_bytes(&db.join("ses_empty")).is_none());
}

#[test]
fn immutable_connection_is_reopened_after_the_database_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let db = create_db(tmp.path());
    assert_eq!(PLUGIN.expand_sessions(&db).unwrap().len(), 3);
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        "PRAGMA journal_mode = DELETE; \
         INSERT INTO session VALUES ('ses_new', 'p', NULL, 'n', '/x', 'New', '1', 1, 1);",
    )
    .unwrap();
    drop(conn);
    // The size may not change and mtime granularity is coarse on some
    // filesystems; make the change observable.
    std::fs::File::options()
        .write(true)
        .open(&db)
        .unwrap()
        .set_modified(SystemTime::now() + Duration::from_secs(10))
        .unwrap();
    assert_eq!(PLUGIN.expand_sessions(&db).unwrap().len(), 4);
}

#[test]
fn active_writer_is_read_through_its_wal() {
    let tmp = tempfile::tempdir().unwrap();
    let db = create_db(tmp.path());
    assert_eq!(PLUGIN.expand_sessions(&db).unwrap().len(), 3);
    // A writer keeps its connection open: the new row lives in the -wal.
    let writer = Connection::open(&db).unwrap();
    writer
        .execute_batch(
            "INSERT INTO session VALUES ('ses_wal', 'p', NULL, 'w', '/x', 'Wal', '1', 1, 1);",
        )
        .unwrap();
    assert!(db.with_file_name("opencode.db-wal").exists());
    assert_eq!(PLUGIN.expand_sessions(&db).unwrap().len(), 4);
    drop(writer);
}

#[test]
fn malformed_session_rows_are_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let db = create_db(tmp.path());
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        "INSERT INTO session VALUES ('ses_bad', 'p', NULL, 'b', '/x', 'Bad', '1', 1, 'soon');",
    )
    .unwrap();
    drop(conn);
    assert_eq!(PLUGIN.expand_sessions(&db).unwrap().len(), 3);
}

#[test]
fn uri_path_escapes_special_characters() {
    assert_eq!(
        uri_path(Path::new("/a b/c?d#e%f.db")),
        "/a%20b/c%3Fd%23e%25f.db"
    );
}
