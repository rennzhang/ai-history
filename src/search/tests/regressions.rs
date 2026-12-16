use super::*;

/// Search as the pipeline does it: prefilter, per-line keep and line
/// check, then the plugin's search texts.
fn pipeline_search(agent: &str, path: &Path, query: &str) -> Option<String> {
    let plugin = find_plugin(agent).unwrap();
    let pattern = Regex::new(&format!("(?i){query}")).unwrap();
    let raw = plugin.session_bytes(path).unwrap();
    let Some(prefilter) = QueryPrefilter::new(query) else {
        return search_texts(path, plugin, &pattern, Some(&raw));
    };
    if plugin.search_texts_per_jsonl_line() {
        let check = LineCheck::new(query);
        let keep = |line: &[u8]| plugin.line_may_hold_search_texts(line);
        let mut found = None;
        prefilter.for_each_candidate_line(&raw, keep, |line| {
            if check.as_ref().is_some_and(|c| !c.may_match(line)) {
                return true;
            }
            found = search_texts(path, plugin, &pattern, Some(line));
            found.is_none()
        });
        return found;
    }
    if plugin.search_texts_in_session_json() && !prefilter.may_match(&raw) {
        return None;
    }
    search_texts(path, plugin, &pattern, Some(&raw))
}

#[test]
fn empty_texts_do_not_end_the_search() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("session-2026-06-11T02-44-empty.jsonl");
    std::fs::write(
        &path,
        [
            r#"{"sessionId":"g-empty","projectHash":"x","startTime":"2026-06-11T02:44:54.529Z","lastUpdated":"2026-06-11T02:44:54.529Z","kind":"main"}"#,
            r#"{"id":"m1","type":"gemini","content":"","toolCalls":[{"id":"c1","name":"run","args":{"command":"ls"}}]}"#,
        ]
        .join("\n"),
    )
    .unwrap();
    for query in [".*", "x*"] {
        let found = pipeline_search("gemini", &path, query);
        assert!(found.is_some_and(|m| !m.is_empty()), "{query}");
    }
}

#[test]
fn default_search_finds_review_regressions() {
    let tmp = tempfile::tempdir().unwrap();
    check_message_content(tmp.path());
    check_record_encoding(tmp.path());
}

fn check(cases: &[(&str, PathBuf, &str)]) {
    for (agent, path, query) in cases {
        assert!(
            pipeline_search(agent, path, query).is_some(),
            "{agent} {}: {query}",
            path.display()
        );
    }
}

fn write_lines(tmp: &Path, name: &str, lines: &[&str]) -> PathBuf {
    let path = tmp.join(name);
    std::fs::write(&path, lines.join("\n")).unwrap();
    path
}

fn check_message_content(tmp: &Path) {
    check(&[
        // whitespace around `:` in a record
        (
            "claude",
            write_lines(
                tmp,
                "spaced.jsonl",
                &[r#"{"type": "user", "message": {"content": "needle here"}}"#],
            ),
            "needle",
        ),
        (
            "codex",
            write_lines(
                tmp,
                "spaced_codex.jsonl",
                &[
                    r#"{"timestamp": "t", "type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "needle here"}]}}"#,
                ],
            ),
            "needle",
        ),
        // tool argument keys that are also part-level opaque keys
        (
            "claude",
            write_lines(
                tmp,
                "args.jsonl",
                &[
                    r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Move","input":{"source":"unique.txt","destination":"target.txt"}}]}}"#,
                ],
            ),
            "unique",
        ),
        // later text blocks of a message
        (
            "claude",
            write_lines(
                tmp,
                "blocks.jsonl",
                &[
                    r#"{"type":"user","message":{"content":[{"type":"text","text":"first"},{"type":"text","text":"needle here"}]}}"#,
                ],
            ),
            "needle",
        ),
        (
            "cursor",
            write_lines(
                tmp,
                "cursor_blocks.jsonl",
                &[
                    r#"{"role":"assistant","message":{"content":[{"type":"text","text":"first"},{"type":"text","text":"needle here"}]}}"#,
                ],
            ),
            "needle",
        ),
        // tool results in a Gemini user turn
        (
            "gemini",
            write_lines(
                tmp,
                "session-2026-06-11T02-44-fr.jsonl",
                &[
                    r#"{"sessionId":"g-fr","projectHash":"x","startTime":"2026-06-11T02:44:54.529Z","lastUpdated":"2026-06-11T02:44:54.529Z","kind":"main"}"#,
                    r#"{"id":"m1","type":"user","content":[{"functionResponse":{"id":"x1","name":"read_file","response":{"output":"needle here"}}}]}"#,
                ],
            ),
            "needle",
        ),
    ]);
}
fn check_record_encoding(tmp: &Path) {
    check(&[
        // record types written with escapes
        (
            "claude",
            write_lines(
                tmp,
                "escaped_type.jsonl",
                &[r#"{"type":"\u0075ser","message":{"content":"needle here"}}"#],
            ),
            "needle",
        ),
        (
            "codex",
            write_lines(
                tmp,
                "escaped_type_codex.jsonl",
                &[
                    r#"{"timestamp":"t","type":"response\u005fitem","payload":{"type":"function_call_output","output":"needle here"}}"#,
                ],
            ),
            "needle",
        ),
        // server-tool results
        (
            "claude",
            write_lines(
                tmp,
                "server_tool.jsonl",
                &[
                    r#"{"type":"assistant","message":{"content":[{"type":"server_tool_use","id":"s1","name":"web_search","input":{"query":"q"}},{"type":"web_search_tool_result","tool_use_id":"s1","content":[{"type":"web_search_result","url":"https://example.com/needle-page","title":"t","encrypted_content":"ENCRYPTEDBLOB"}]}]}}"#,
                ],
            ),
            "needle-page",
        ),
        // roles inside a tool's output are not the payload's role
        (
            "codex",
            write_lines(
                tmp,
                "nested_role.jsonl",
                &[
                    r#"{"timestamp":"t","type":"response_item","payload":{"type":"function_call_output","call_id":"c1","output":[{"role":"developer","value":"needle here"}]}}"#,
                    r#"{"timestamp":"t","type":"response_item","payload":{"type":"function_call_output","call_id":"c2","output":[{"role":"user","text":"<x> other needle"}]}}"#,
                ],
            ),
            "needle",
        ),
        // a tool's own data with a `type` field is not a content part
        (
            "claude",
            write_lines(
                tmp,
                "typed_output.jsonl",
                &[
                    r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"file","source":"unique.txt","content":"ok"}]}]}}"#,
                ],
            ),
            "unique",
        ),
        // prefixes follow the search's case-insensitive flag
        (
            "claude",
            write_lines(
                tmp,
                "flags.jsonl",
                &[r#"{"type":"user","message":{"content":"afoo"}}"#],
            ),
            "[a&&A]foo|bar",
        ),
    ]);
}
