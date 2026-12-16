use super::metadata::latest_thread_name_in;
use super::*;

const ID: &str = "01900004-0000-7000-8000-000000000004";

fn write_session(codex_home: &Path, subdir: &str) -> PathBuf {
    let dir = codex_home.join(subdir).join("2026/09/27");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("rollout-2026-09-27T10-00-00-{ID}.jsonl"));
    let meta = format!(r#"{{"type":"session_meta","payload":{{"id":"{ID}","cwd":"/tmp/proj"}}}}"#);
    fs::write(&path, format!("{meta}\n")).unwrap();
    path
}

fn write_index(codex_home: &Path, lines: &[(&str, &str)]) {
    let body: String = lines
        .iter()
        .map(|(id, name)| format!(r#"{{"id":"{id}","thread_name":"{name}"}}"#) + "\n")
        .collect();
    fs::write(codex_home.join("session_index.jsonl"), body).unwrap();
}

#[test]
fn title_uses_latest_rename() {
    let tmp = tempfile::tempdir().unwrap();
    let session = write_session(tmp.path(), "sessions");
    write_index(
        tmp.path(),
        &[
            (ID, "first name"),
            ("other-id", "unrelated"),
            (ID, "renamed"),
            ("other-id", "unrelated again"),
        ],
    );
    assert_eq!(
        PLUGIN.resolve_title(&session, Path::new("/nonexistent")),
        Some("renamed".to_string())
    );
}

#[test]
fn title_reads_index_next_to_custom_codex_home() {
    // A CODEX_HOME-style directory that is not `~/.codex`.
    let tmp = tempfile::tempdir().unwrap();
    let codex_home = tmp.path().join("my-codex");
    let session = write_session(&codex_home, "archived_sessions");
    write_index(&codex_home, &[(ID, "archived title")]);
    assert_eq!(
        PLUGIN.resolve_title(&session, tmp.path()),
        Some("archived title".to_string())
    );
}

#[test]
fn title_falls_back_when_colocated_index_is_missing() {
    // e.g. an `extra_patterns` archive of session files without an index
    let tmp = tempfile::tempdir().unwrap();
    let session = write_session(&tmp.path().join("archive"), "sessions");
    let configured = tmp.path().join("codex-home");
    fs::create_dir_all(&configured).unwrap();
    write_index(&configured, &[(ID, "from configured base")]);
    assert_eq!(
        latest_thread_name_in(&session, ID, Some(&configured)),
        Some("from configured base".to_string())
    );
}

#[test]
fn title_reflects_a_rename_after_the_index_was_cached() {
    let tmp = tempfile::tempdir().unwrap();
    let session = write_session(tmp.path(), "sessions");
    write_index(tmp.path(), &[(ID, "before")]);
    let home = Path::new("/nonexistent");
    assert_eq!(
        PLUGIN.resolve_title(&session, home),
        Some("before".to_string())
    );
    write_index(tmp.path(), &[(ID, "before"), (ID, "after rename")]);
    assert_eq!(
        PLUGIN.resolve_title(&session, home),
        Some("after rename".to_string())
    );
}

#[test]
fn title_ignores_lines_that_only_mention_the_id() {
    let tmp = tempfile::tempdir().unwrap();
    let session = write_session(tmp.path(), "sessions");
    write_index(tmp.path(), &[(ID, "real"), ("other-id", ID)]);
    assert_eq!(
        PLUGIN.resolve_title(&session, Path::new("/nonexistent")),
        Some("real".to_string())
    );
}

#[test]
fn archived_sessions_keep_their_resume_id() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let active = write_session(&home.join(".codex"), "sessions");
    let archived = write_session(&home.join(".codex"), "archived_sessions");
    assert!(!PLUGIN.is_archived(&active));
    assert!(PLUGIN.is_archived(&archived));
    assert_eq!(
        PLUGIN.resolve_resume_id(&archived, home).as_deref(),
        Some(ID)
    );
    assert_eq!(
        PLUGIN.resume_args(&archived, home),
        Some(vec![
            "codex".to_string(),
            "resume".to_string(),
            ID.to_string()
        ])
    );
}

#[cfg(unix)]
#[test]
fn running_in_maps_held_lock_files_to_threads() {
    let dir = tempfile::tempdir().unwrap();
    let held = dir.path().join("0199-held.lock");
    let free = dir.path().join("0199-free.lock");
    let coord = dir.path().join(".coordination.lock");
    for p in [&held, &free, &coord] {
        fs::write(p, "").unwrap();
    }
    let mut holders = HashMap::new();
    holders.insert(super::super::common::file_lock_key(&held).unwrap(), 4242);
    holders.insert(super::super::common::file_lock_key(&coord).unwrap(), 4243);
    assert_eq!(
        running_in(dir.path(), &holders),
        vec![("0199-held".to_string(), Some(4242))]
    );
    assert!(running_in(dir.path(), &HashMap::new()).is_empty());
}

const ROLLOUT: &str = concat!(
    r#"{"type":"session_meta","payload":{"id":"x","cwd":"/tmp/p","base_instructions":{"text":"user assistant"}}}"#,
    "\n",
    r#"{"type":"event_msg","payload":{"type":"user_message","message":"not a response item"}}"#,
    "\n",
    r#"{"type":"response_item","payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"rules"}]}}"#,
    "\n",
    r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>"}]}}"#,
    "\n",
    r##"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions"}]}}"##,
    "\n",
    r#"{"type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "fix the bug"}]}}"#,
    "\n",
    r#"{"type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{\"role\":\"user\"}"}}"#,
    "\n",
    r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"done"}]}}"#,
    "\n",
);

fn collect(visit_all: impl FnOnce(&mut dyn FnMut(Message) -> bool)) -> Vec<Message> {
    let mut messages = Vec::new();
    visit_all(&mut |m| {
        messages.push(m);
        true
    });
    messages
}

#[test]
fn messages_skip_non_message_lines_and_injected_prompts() {
    let messages = collect(|visit| {
        for_each_message(ROLLOUT.as_bytes(), visit);
    });
    assert_eq!(
        messages,
        vec![
            Message::user("fix the bug".to_string()),
            Message::assistant("done".to_string()),
        ]
    );
}

#[test]
fn messages_from_file_and_bytes_agree() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("rollout.jsonl");
    fs::write(&path, ROLLOUT).unwrap();
    let from_file = collect(|visit| PLUGIN.iter_messages(&path, visit));
    let from_bytes =
        collect(|visit| PLUGIN.iter_messages_from_bytes(&path, ROLLOUT.as_bytes(), visit));
    assert_eq!(from_file, from_bytes);
    assert_eq!(from_file.len(), 2);
}

#[test]
fn session_meta_is_reread_when_the_file_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("rollout.jsonl");
    fs::write(&path, ROLLOUT).unwrap();
    assert_eq!(
        PLUGIN.resolve_cwd(&path, tmp.path()).as_deref(),
        Some("/tmp/p")
    );
    assert_eq!(
        PLUGIN.resolve_resume_id(&path, tmp.path()).as_deref(),
        Some("x")
    );

    fs::write(
        &path,
        r#"{"type":"session_meta","payload":{"id":"y","cwd":"/tmp/q"}}"#.to_string() + "\n",
    )
    .unwrap();
    let later = SystemTime::now() + std::time::Duration::from_secs(60);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(later)
        .unwrap();
    assert_eq!(
        PLUGIN.resolve_cwd(&path, tmp.path()).as_deref(),
        Some("/tmp/q")
    );
    assert_eq!(
        PLUGIN.resolve_resume_id(&path, tmp.path()).as_deref(),
        Some("y")
    );
}

#[test]
fn session_meta_is_reread_when_only_the_size_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("rollout.jsonl");
    let fixed = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000);
    let write = |body: &str| {
        fs::write(&path, body).unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(fixed)
            .unwrap();
    };
    write("{\"payload\":{\"id\":\"a\"}}\n");
    assert_eq!(
        PLUGIN.resolve_resume_id(&path, tmp.path()).as_deref(),
        Some("a")
    );
    write("{\"payload\":{\"id\":\"longer\"}}\n");
    assert_eq!(
        PLUGIN.resolve_resume_id(&path, tmp.path()).as_deref(),
        Some("longer")
    );
}

#[test]
fn fields_are_read_independently_like_json_pointers() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp
        .path()
        .join(format!("rollout-2026-09-27T10-00-00-{ID}.jsonl"));
    fs::write(&path, "{\"payload\":{\"id\":123,\"cwd\":\"/tmp/p\"}}\n").unwrap();
    assert_eq!(
        PLUGIN.resolve_cwd(&path, tmp.path()).as_deref(),
        Some("/tmp/p")
    );
    // A readable line without a string id falls back to the file name.
    assert_eq!(
        PLUGIN.resolve_resume_id(&path, tmp.path()).as_deref(),
        Some(ID)
    );

    fs::write(
        &path,
        "{\"payload\":{\"id\":\"real\",\"cwd\":1,\"cwd\":\"/tmp/q\"}}\n",
    )
    .unwrap();
    let later = SystemTime::now() + std::time::Duration::from_secs(120);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(later)
        .unwrap();
    assert_eq!(
        PLUGIN.resolve_resume_id(&path, tmp.path()).as_deref(),
        Some("real")
    );
    assert_eq!(
        PLUGIN.resolve_cwd(&path, tmp.path()).as_deref(),
        Some("/tmp/q")
    );
}

#[test]
fn unreadable_first_line_has_no_resume_id() {
    let tmp = tempfile::tempdir().unwrap();
    for body in ["", "{broken\n"] {
        let path = tmp
            .path()
            .join(format!("rollout-2026-09-27T10-00-00-{ID}.jsonl"));
        fs::write(&path, body).unwrap();
        let later = SystemTime::now() + std::time::Duration::from_secs(body.len() as u64 + 1);
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert_eq!(PLUGIN.resolve_resume_id(&path, tmp.path()), None);
        assert_eq!(PLUGIN.resolve_cwd(&path, tmp.path()), None);
    }
}
