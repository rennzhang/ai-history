use super::*;

#[test]
fn subagent_transcripts_are_recognized_by_layout() {
    let home = Path::new("/h");
    let child = Path::new("/h/.claude/projects/-tmp-p/sess-1/subagents/agent-a1.jsonl");
    assert_eq!(subagent_parent(child), Some("sess-1"));
    assert_eq!(PLUGIN.resume_args(child, home), None);
    // A project directory named `subagents` holds top-level transcripts.
    let top = Path::new("/h/.claude/projects/subagents/sess-2.jsonl");
    assert_eq!(subagent_parent(top), None);
    assert_eq!(
        PLUGIN.resolve_resume_id(top, home).as_deref(),
        Some("sess-2")
    );
}

fn fixture(name: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(path).unwrap()
}

#[test]
fn cwd_found_after_header_records() {
    let data = fixture("claude_session_headers.jsonl");
    assert_eq!(
        ClaudePlugin::extract_cwd_from_bytes(&data).as_deref(),
        Some("/Users/test/headers-project")
    );
}

#[test]
fn cwd_scan_is_bounded() {
    let mut data = Vec::new();
    for _ in 0..CWD_SCAN_LINES {
        data.extend_from_slice(b"{\"type\":\"mode\",\"mode\":\"default\"}\n");
    }
    data.extend_from_slice(b"{\"type\":\"user\",\"cwd\":\"/late\"}\n");
    assert_eq!(ClaudePlugin::extract_cwd_from_bytes(&data), None);
}

#[test]
fn title_uses_latest_ai_title() {
    let data = fixture("claude_session_headers.jsonl");
    assert_eq!(
        ClaudePlugin::extract_title_from_bytes(&data).as_deref(),
        Some("Add uploader retry with logging")
    );
}

#[test]
fn custom_title_wins_over_ai_title_regardless_of_position() {
    let big = "x".repeat(16 * 1024);
    let data = format!(
        "{{\"type\":\"custom-title\",\"customTitle\":\"my-name\"}}\n\
             {{\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":\"{big}\"}}}}\n\
             {{\"type\":\"ai-title\",\"aiTitle\":\"generated\"}}\n"
    );
    assert_eq!(
        ClaudePlugin::extract_title_from_bytes(data.as_bytes()).as_deref(),
        Some("my-name")
    );
}

fn padded_session(title_line: &str, padding: usize) -> Vec<u8> {
    let mut data =
        b"{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"prompt\"}}\n".to_vec();
    data.extend_from_slice(title_line.as_bytes());
    data.push(b'\n');
    let filler = "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"";
    let fill_len = padding.saturating_sub(filler.len() + "\"}]}}\n".len());
    data.extend_from_slice(filler.as_bytes());
    data.extend(std::iter::repeat_n(b'x', fill_len));
    data.extend_from_slice(b"\"}]}}\n");
    data
}

#[test]
fn title_starting_at_tail_window_start_is_found() {
    let title = "{\"type\":\"custom-title\",\"customTitle\":\"in-window\"}";
    // The title line starts exactly TITLE_SCAN_TAIL_BYTES before the end.
    let data = padded_session(title, TITLE_SCAN_TAIL_BYTES - title.len() - 1);
    assert_eq!(
        ClaudePlugin::extract_title_from_bytes(&data).as_deref(),
        Some("in-window")
    );
}

#[test]
fn title_outside_tail_window_falls_back_to_first_prompt() {
    let title = "{\"type\":\"ai-title\",\"aiTitle\":\"too-far\"}";
    // The title line starts one byte before the window.
    let data = padded_session(title, TITLE_SCAN_TAIL_BYTES - title.len());
    assert_eq!(
        ClaudePlugin::extract_title_from_bytes(&data).as_deref(),
        Some("prompt")
    );
}

#[test]
fn empty_latest_custom_title_does_not_revive_older_one() {
    let data = b"{\"type\":\"custom-title\",\"customTitle\":\"old\"}\n\
{\"type\":\"ai-title\",\"aiTitle\":\"generated\"}\n\
{\"type\":\"custom-title\",\"customTitle\":\"\"}\n";
    assert_eq!(
        ClaudePlugin::extract_title_from_bytes(data).as_deref(),
        Some("generated")
    );
}

#[test]
fn custom_title_keeps_whitespace_but_blank_is_empty() {
    let data = b"{\"type\":\"ai-title\",\"aiTitle\":\"generated\"}\n\
{\"type\":\"custom-title\",\"customTitle\":\" padded \"}\n";
    assert_eq!(
        ClaudePlugin::extract_title_from_bytes(data).as_deref(),
        Some(" padded ")
    );
    let blank = b"{\"type\":\"ai-title\",\"aiTitle\":\"generated\"}\n\
{\"type\":\"custom-title\",\"customTitle\":\"   \"}\n";
    assert_eq!(
        ClaudePlugin::extract_title_from_bytes(blank).as_deref(),
        Some("generated")
    );
}

#[test]
fn message_text_ending_in_title_is_not_a_record() {
    let data = b"{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hello\"}}\n\
{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"x\\n{\\\"type\\\":\\\"ai-title\\\",\\\"aiTitle\\\":\\\"fake\\\"}\"}]}}\n";
    assert_eq!(
        ClaudePlugin::extract_title_from_bytes(data).as_deref(),
        Some("hello")
    );
}

#[test]
fn title_record_type_must_match() {
    let data = b"{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hello\"}}\n\
{\"note\":{\"type\":\"ai-title\",\"aiTitle\":\"nested\"},\"type\":\"summary\"}\n";
    assert_eq!(
        ClaudePlugin::extract_title_from_bytes(data).as_deref(),
        Some("hello")
    );
}

#[test]
fn title_falls_back_to_first_prompt() {
    let data =
        b"{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"first prompt\"}}\n";
    assert_eq!(
        ClaudePlugin::extract_title_from_bytes(data).as_deref(),
        Some("first prompt")
    );
}

#[cfg(unix)]
#[test]
fn running_in_checks_liveness_and_pid_reuse() {
    let dir = tempfile::tempdir().unwrap();
    let me = std::process::id();
    let write = |name: &str, body: String| std::fs::write(dir.path().join(name), body).unwrap();
    write(
        "a.json",
        format!(r#"{{"pid":{me},"sessionId":"alive","procStart":"100"}}"#),
    );
    write(
        "b.json",
        format!(r#"{{"pid":{me},"sessionId":"reused","procStart":"999"}}"#),
    );
    write(
        "c.json",
        format!(r#"{{"pid":{me},"sessionId":"no-start"}}"#),
    );
    write(
        "d.json",
        format!(r#"{{"pid":{},"sessionId":"dead"}}"#, i32::MAX),
    );
    write("e.json", format!(r#"{{"pid":{me},"sessionId":""}}"#));
    write(
        "f.txt",
        format!(r#"{{"pid":{me},"sessionId":"not-json-ext"}}"#),
    );

    let mut got = running_in(dir.path(), |pid| (pid == me).then_some(100));
    got.sort();
    assert_eq!(
        got,
        vec![
            ("alive".to_string(), Some(me)),
            ("no-start".to_string(), Some(me)),
        ]
    );

    // Start time unavailable (e.g. non-Linux): fall back to liveness only.
    let mut got = running_in(dir.path(), |_| None);
    got.sort();
    let ids: Vec<&str> = got.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(ids, vec!["alive", "no-start", "reused"]);
}
