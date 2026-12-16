use super::*;
use crate::agents::find_plugin;
use std::path::PathBuf;

fn prompt_matches(
    path: &Path,
    plugin: &dyn AgentPlugin,
    pattern: &Regex,
    data: Option<&[u8]>,
) -> bool {
    search_prompts(path, plugin, pattern, data).is_some()
}

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[test]
fn test_search_fulltext_matches() {
    let plugin = find_plugin("claude").unwrap();
    let pattern = BytesRegex::new("auth").unwrap();
    assert!(search_fulltext_matches(
        &fixture_path("claude_session.jsonl"),
        plugin,
        &pattern
    ));
    assert!(!search_fulltext_matches(
        &fixture_path("claude_session.jsonl"),
        plugin,
        &BytesRegex::new("ZZZZNOTEXIST").unwrap()
    ));
}

#[test]
fn test_search_prompts_matches_claude() {
    let path = fixture_path("claude_session.jsonl");
    let pattern = Regex::new("auth").unwrap();
    assert!(prompt_matches(
        &path,
        find_plugin("claude").unwrap(),
        &pattern,
        None
    ));
}

#[test]
fn test_search_prompts_matches_codex() {
    let path = fixture_path("codex_session.jsonl");
    let pattern = Regex::new("redis").unwrap();
    assert!(prompt_matches(
        &path,
        find_plugin("codex").unwrap(),
        &pattern,
        None
    ));
}

#[test]
fn test_search_prompts_matches_cursor() {
    let path = fixture_path("cursor_session.jsonl");
    let pattern = Regex::new("dark mode").unwrap();
    assert!(prompt_matches(
        &path,
        find_plugin("cursor").unwrap(),
        &pattern,
        None
    ));
}

#[test]
fn test_search_prompts_matches_gemini() {
    let path = fixture_path("gemini_session.json");
    let pattern = Regex::new("review this plan").unwrap();
    assert!(prompt_matches(
        &path,
        find_plugin("gemini").unwrap(),
        &pattern,
        None
    ));
}

#[test]
fn test_search_prompts_no_match() {
    let path = fixture_path("claude_session.jsonl");
    let pattern = Regex::new("ZZZZNOTEXIST").unwrap();
    assert!(!prompt_matches(
        &path,
        find_plugin("claude").unwrap(),
        &pattern,
        None
    ));
}

fn may_match(query: &str, raw: &str) -> bool {
    QueryPrefilter::new(query)
        .unwrap()
        .may_match(raw.as_bytes())
}

#[test]
fn prefilter_needs_a_literal_to_look_for() {
    assert!(QueryPrefilter::new("auth flow").is_some());
    assert!(QueryPrefilter::new("foo-bar #1 & ~x").is_some());
    assert!(QueryPrefilter::new("修正").is_some());
    for regex in ["a.b", "^fix", "end$", "a|b", "x+", "(a)", "[ab]", "a{2}"] {
        assert!(QueryPrefilter::new(regex).is_some(), "{regex}");
    }
    for query in ["", ".*", r"\w+", "a|", "x?", r"\d"] {
        assert!(QueryPrefilter::new(query).is_none(), "{query}");
    }
}

#[test]
fn prompt_prefilter_verbatim_match_is_case_insensitive() {
    assert!(may_match("OAuth", r#"{"text":"fix oauth flow"}"#));
    assert!(may_match("修正", r#"{"text":"バグ修正"}"#));
    // Unicode simple case folding: KELVIN SIGN matches `k`
    assert!(may_match("k", "{\"text\":\"\u{212a}\"}"));
    assert!(!may_match("OAuth", r#"{"text":"fix login flow"}"#));
}

#[test]
fn prompt_prefilter_ignores_escapes_that_cannot_match() {
    // `\n`, `\"`, `\\`, a control character and CJK written as `\uXXXX`
    // cannot decode to a character of these queries
    let raw = r#"{"text":"line\none \"quoted\" C:\\dir \u001b[0m \u30d0\u30b0"}"#;
    assert!(!may_match("error", raw));
    assert!(!may_match("修正", raw));
}

#[test]
fn prompt_prefilter_keeps_sessions_with_matching_escapes() {
    // non-ASCII written as `\uXXXX`
    assert!(may_match("修正", r#"{"text":"\u4fee\u6b63"}"#));
    // an escaped ASCII letter, and one that only folds to the query
    assert!(may_match("abc", r#"{"text":"\u0041bc"}"#));
    assert!(may_match("k", r#"{"text":"\u212a"}"#));
    // short escapes of characters in the query
    assert!(may_match(r#"say "hi""#, r#"{"text":"say \"hi\""}"#));
    assert!(may_match("src/main", r#"{"text":"src\/main"}"#));
    // `<` escaped by Go's encoding/json
    assert!(may_match("<b>", r#"{"text":"\u003cb\u003e"}"#));
    // surrogate halves and malformed escapes are kept conservatively
    assert!(may_match("x", r#"{"text":"\ud83d\ude00"}"#));
    assert!(may_match("x", r#"{"text":"\u12"}"#));
    assert!(may_match("x", "{\"text\":\"trailing\\"));
}

/// `QueryPrefilter::new` looks for case-insensitive equivalents only
/// among characters with case mappings below `CASED_LIMIT`; no other
/// character may be case-insensitively equal to a different one.
#[test]
fn characters_without_case_mapping_fold_only_to_themselves() {
    assert!(
        (CASED_LIMIT..=0x10FFFF)
            .filter_map(char::from_u32)
            .all(|c| !has_case_mapping(c))
    );
    let cased: String = (0..=0x10FFFF)
        .filter_map(char::from_u32)
        .filter(|&c| has_case_mapping(c))
        .map(|c| regex::escape(c.encode_utf8(&mut [0; 4])))
        .collect::<Vec<_>>()
        .join("|");
    let any_cased = BytesRegex::new(&format!("(?iu)^(?:{cased})$")).unwrap();
    for c in (0..=0x10FFFF).filter_map(char::from_u32) {
        if !has_case_mapping(c) {
            let bytes = c.encode_utf8(&mut [0; 4]).as_bytes().to_vec();
            assert!(!any_cased.is_match(&bytes), "U+{:04X}", c as u32);
        }
    }
}

#[test]
fn prompt_prefilter_candidate_lines() {
    let prefilter = QueryPrefilter::new("auth").unwrap();
    let other = r#"{"a":"an unrelated line"}"#;
    let raw = [
        other,
        r#"{"a":"fix AUTH"}"#,
        other,
        other,
        r#"{"a":"\u0061uth auth"}"#,
        other,
    ]
    .join("\n");
    assert_eq!(
        prefilter.candidate_lines(raw.as_bytes()).unwrap().as_ref(),
        [r#"{"a":"fix AUTH"}"#, r#"{"a":"\u0061uth auth"}"#, ""]
            .join("\n")
            .as_bytes()
    );
    assert!(prefilter.candidate_lines(other.as_bytes()).is_none());
    // most of the file is needed: the raw bytes are returned uncopied
    let dense = [r#"{"a":"auth"}"#, r#"{"a":"auth"}"#, other].join("\n");
    assert!(matches!(
        prefilter.candidate_lines(dense.as_bytes()),
        Some(Cow::Borrowed(_))
    ));
    // a single huge line with many hits is found once
    let huge = format!("{other}\n{{\"a\":\"{}\"}}", "auth".repeat(100_000));
    let lines = prefilter.candidate_lines(huge.as_bytes()).unwrap();
    assert_eq!(lines.len(), huge.len());
}

fn fixture_sessions(tmp: &Path) -> Vec<(&'static str, PathBuf)> {
    let mut cases: Vec<(&'static str, PathBuf)> = [
        ("claude", "claude_session.jsonl"),
        ("claude", "claude_user_array.jsonl"),
        ("claude", "claude_session_headers.jsonl"),
        ("codex", "codex_session.jsonl"),
        ("cursor", "cursor_session.jsonl"),
        ("cursor", "cursor_user_query.jsonl"),
        ("gemini", "gemini_session.json"),
        ("gemini", "gemini_session.jsonl"),
    ]
    .into_iter()
    .map(|(agent, name)| (agent, fixture_path(name)))
    .collect();
    cases.push(("copilot", copilot_fixture(tmp)));
    let write = |name: &str, lines: &[&str]| {
        let path = tmp.join(name);
        std::fs::write(&path, lines.join("\n")).unwrap();
        path
    };
    cases.push((
        "claude",
        write(
            "claude_tools.jsonl",
            &[
                r#"{"type":"user","message":{"role":"user","content":"run the tests"}}"#,
                r#"{"type":"assistant","message":{"content":[{"type":"text","text":"running"},{"type":"tool_use","id":"toolu_secret_id","name":"Bash","input":{"command":"cargo test tool-arg-needle"}}]}}"#,
                r#"{"type":"user","message":{"content":[{"tool_use_id":"toolu_secret_id","type":"tool_result","content":"ok tool-out-needle"}]}}"#,
                r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_x","content":[{"type":"text","text":"done"}]}]}}"#,
                r#"{"type":"assistant","message":{"content":[{"type":"web_search_tool_result","tool_use_id":"s2","content":[{"type":"web_search_result","url":"u","encrypted_content":"ENCRYPTEDBLOB"}]}]}}"#,
                r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_y","content":[{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0KGgoAAAA"}}]}]}}"#,
            ],
        ),
    ));
    cases.push((
        "codex",
        write(
            "codex_tools.jsonl",
            &[
                r#"{"type":"session_meta","payload":{"id":"s1","base_instructions":{"text":"injected-instructions"}}}"#,
                r#"{"type":"response_item","payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"injected-instructions"}]}}"#,
                r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"fix the auth \u4fee\u6b63"}]}}"#,
                r#"{"type":"response_item","payload":{"type":"function_call","name":"exec_command","arguments":"{\"cmd\":\"grep tool-arg-needle\"}","call_id":"call_id_1"}}"#,
                r#"{"type":"response_item","payload":{"type":"function_call_output","call_id":"call_id_1","output":"tool-out-needle: No such file"}}"#,
                r#"{"type":"response_item","payload":{"type":"custom_tool_call_output","call_id":"c2","output":[{"type":"input_text","text":"dark mode done"}]}}"#,
            ],
        ),
    ));
    cases.push((
        "cursor",
        write(
            "cursor_tools.jsonl",
            &[
                r#"{"role":"user","message":{"content":[{"type":"text","text":"<user_query>\nfix the parser\n</user_query>"}]}}"#,
                r#"{"role":"assistant","message":{"content":[{"type":"text","text":"ok"},{"type":"tool_use","name":"Shell","input":{"command":"ls tool-arg-needle tool-out-needle"}}]}}"#,
            ],
        ),
    ));
    cases.push((
        "gemini",
        write(
            "session-2026-06-11T02-44-tools.jsonl",
            &[
                r#"{"sessionId":"g-tools","projectHash":"x","startTime":"2026-06-11T02:44:54.529Z","lastUpdated":"2026-06-11T02:44:54.529Z","kind":"main"}"#,
                r#"{"id":"m1","type":"user","content":[{"text":"use redis"}]}"#,
                r#"{"id":"m2","type":"gemini","content":"","toolCalls":[{"id":"call_id_g","name":"run_shell_command","args":{"command":"cat tool-arg-needle"},"result":[{"functionResponse":{"id":"call_id_g","name":"run_shell_command","response":{"output":"tool-out-needle","content":[{"type":"image","source":{"data":"iVBORw0KGgoAAAA"}},{"inlineData":{"mimeType":"image/png","data":"iVBORw0KGgoBBBB"}}]}}}]}]}"#,
            ],
        ),
    ));
    let grok = tmp.join("grok.jsonl");
    std::fs::write(
        &grok,
        [
            r#"{"type":"system","content":"You are Grok"}"#,
            r#"{"type":"user","content":[{"type":"text","text":"<user_query>\nfix the auth \u4fee\u6b63\n</user_query>"}]}"#,
            r#"{"type":"assistant","content":"the redis cache"}"#,
        ]
        .join("\n"),
    )
    .unwrap();
    cases.push(("grok", grok));
    let agy = tmp.join("agy.jsonl");
    std::fs::write(
        &agy,
        [
            r#"{"source":"USER_EXPLICIT","type":"USER_INPUT","content":"<USER_REQUEST>\nreview this plan\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nthe auth time\n</ADDITIONAL_METADATA>"}"#,
            r#"{"source":"MODEL","type":"PLANNER_RESPONSE","content":"dark mode done"}"#,
        ]
        .join("\n"),
    )
    .unwrap();
    cases.push(("agy", agy));
    cases.push((
        "grok",
        write(
            "grok_tools.jsonl",
            &[
                r#"{"type":"assistant","content":"","tool_calls":[{"id":"call_id_x","name":"run_terminal_cmd","arguments":"{\"command\":\"echo tool-arg-needle\"}"}]}"#,
                r#"{"type":"tool_result","tool_call_id":"call_id_x","content":"tool-out-needle"}"#,
            ],
        ),
    ));
    cases.push((
        "agy",
        write(
            "agy_tools.jsonl",
            &[
                r#"{"source":"MODEL","type":"PLANNER_RESPONSE","tool_calls":[{"name":"view_file","args":{"AbsolutePath":"\"/tmp/tool-arg-needle\""}}]}"#,
                r#"{"source":"MODEL","type":"GENERIC","content":"File Path: tool-out-needle"}"#,
                r#"{"source":"SYSTEM","type":"SYSTEM_MESSAGE","content":"injected-instructions"}"#,
            ],
        ),
    ));
    cases
}

#[test]
fn occurrence_search_covers_all_file_plugins_and_matches_log_semantics() {
    let tmp = tempfile::tempdir().unwrap();
    let mut count = 0;
    for (agent, path) in fixture_sessions(tmp.path()) {
        let plugin = find_plugin(agent).unwrap();
        let mut old = Vec::new();
        plugin.iter_search_texts(&path, &mut |text| {
            if !text.is_empty() {
                old.push(text.to_string());
            }
            true
        });
        let mut typed = Vec::new();
        let mut previous = (0, 0);
        plugin.iter_search_records(
            &path,
            &mut crate::agents::entries::RecordVisitor::new(
                &mut |record, fragment, kind, text, _fingerprint| {
                    assert!(
                        record > previous.0 || (record == previous.0 && fragment == previous.1 + 1)
                    );
                    assert!(
                        kind != crate::agents::entries::SearchKind::Unknown || agent == "agy",
                        "{agent}: {text}"
                    );
                    previous = (record, fragment);
                    typed.push(text.to_string());
                    true
                },
            ),
        );
        assert_eq!(old, typed, "typed extraction drift: {agent}");
        for query in [
            "auth",
            "redis",
            "tool-arg-needle",
            "tool-out-needle",
            "(?s).+",
        ] {
            let pattern = Regex::new(&format!("(?i){query}")).unwrap();
            let first = search_texts(&path, plugin, &pattern, None);
            let mut occurrences = Vec::new();
            crate::search_hits::visit_typed_occurrences(
                &path,
                plugin,
                &pattern,
                &[],
                usize::MAX,
                &mut |index, _kind, loc, text| {
                    let (start, end) = (loc.start, loc.end);
                    assert!(index > 0);
                    occurrences.push(extract_match_context(text, start, end, 30));
                },
            );
            assert_eq!(first.as_ref(), occurrences.first(), "{agent}: {query}");
            count += occurrences.len();
        }
    }
    assert!(count > 20);
}

/// The prefilter never rejects a session that the message search accepts,
/// for prompt-only and full-text searches and for literal and regex queries.
#[test]
fn prefilter_has_no_false_negatives_on_fixtures() {
    let tmp = tempfile::tempdir().unwrap();
    let queries = [
        "auth",
        "AUTH",
        "redis",
        "dark mode",
        "review this plan",
        "parser",
        "the",
        "a",
        "e",
        "-",
        "#",
        "修正",
        "done",
        "ZZZZNOTEXIST",
        "tool-arg-needle",
        "tool-out-needle",
        "No such file",
        "call_id",
        "au.h",
        r"dark\s+mode",
        "(redis|parser)",
        "^fix",
        "修正|auth",
        "[a-z]+ mode",
        r"\bdone\b",
        ".*",
    ];
    for (agent, path) in fixture_sessions(tmp.path()) {
        let name = path.display();
        let plugin = find_plugin(agent).unwrap();
        assert!(plugin.prompts_in_session_json(), "{agent}");
        let raw = plugin.session_bytes(&path).unwrap();
        let is_session_file = plugin.search_path(&path) == path;
        for query in queries {
            let pattern = Regex::new(&format!("(?i){query}")).unwrap();
            let prefilter = QueryPrefilter::new(query);

            // prompt-only search
            let expected = search_prompts(&path, plugin, &pattern, None);
            if is_session_file {
                assert_eq!(
                    search_prompts(&path, plugin, &pattern, Some(&raw)),
                    expected,
                    "{name} prompts: {query}"
                );
            }
            if let Some(prefilter) = &prefilter {
                if expected.is_some() {
                    assert!(prefilter.may_match(&raw), "{name} prompts: {query}");
                }
                if plugin.prompts_per_jsonl_line() {
                    assert!(is_session_file, "{name}");
                    let found = prefilter
                        .candidate_lines(&raw)
                        .and_then(|lines| search_prompts(&path, plugin, &pattern, Some(&lines)));
                    assert_eq!(found, expected, "{name} prompt lines: {query}");
                }
            }

            // default full-text search
            // search texts are read from `session_bytes`
            let expected = search_texts(&path, plugin, &pattern, None);
            assert_eq!(
                search_texts(&path, plugin, &pattern, Some(&raw)),
                expected,
                "{name} texts: {query}"
            );
            let Some(prefilter) = &prefilter else {
                continue;
            };
            if plugin.search_texts_in_session_json() && expected.is_some() {
                assert!(prefilter.may_match(&raw), "{name} texts: {query}");
            }
            if plugin.search_texts_per_jsonl_line() {
                let check = LineCheck::new(query);
                let mut found = None;
                let keep = |line: &[u8]| plugin.line_may_hold_search_texts(line);
                prefilter.for_each_candidate_line(&raw, keep, |line| {
                    if check.as_ref().is_some_and(|c| !c.may_match(line)) {
                        return true;
                    }
                    found = search_texts(&path, plugin, &pattern, Some(line));
                    found.is_none()
                });
                assert_eq!(found, expected, "{name} text lines: {query}");
            }
        }
    }
}

/// Tool call inputs and tool outputs are searched by default; JSON keys,
/// identifiers and injected instructions are not.
#[test]
fn search_texts_cover_tool_io_but_not_metadata() {
    let tmp = tempfile::tempdir().unwrap();
    let hits = |agent: &str, path: &Path, query: &str| {
        let plugin = find_plugin(agent).unwrap();
        let pattern = Regex::new(&format!("(?i){query}")).unwrap();
        search_texts(path, plugin, &pattern, None).is_some()
    };
    for (agent, path) in fixture_sessions(tmp.path()) {
        for query in ["tool-arg-needle", "tool-out-needle"] {
            // Only the synthetic `*_tools.*` fixtures carry the needles;
            // match on the file name so the repository path cannot
            // accidentally mark every fixture as a tools case.
            if path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().contains("tools"))
            {
                assert!(
                    hits(agent, &path, query),
                    "{agent} {}: {query}",
                    path.display()
                );
            }
        }
        for noise in [
            "ENCRYPTEDBLOB",
            "iVBORw0KGgo",
            "tool_use_id",
            "call_id",
            "base_instructions",
            "toolu_secret_id",
            "injected-instructions",
        ] {
            assert!(
                !hits(agent, &path, noise),
                "{agent} {}: {noise}",
                path.display()
            );
        }
    }
}

#[test]
fn line_check_decodes_escapes_and_skips_anchored_queries() {
    let check = LineCheck::new("au.h").unwrap();
    assert!(check.may_match(br#"{"text":"OAuth"}"#));
    assert!(check.may_match(br#"{"text":"au\th"}"#));
    assert!(check.may_match(br#"{"text":"\u0041uth"}"#));
    assert!(!check.may_match(br#"{"text":"au\nno"}"#));
    let check = LineCheck::new("修正").unwrap();
    assert!(check.may_match(br#"{"text":"\u4fee\u6b63"}"#));
    assert!(check.may_match("{\"text\":\"\u{4fee}\u{6b63}\"}".as_bytes()));
    let check = LineCheck::new(r"😀x").unwrap();
    assert!(check.may_match(br#"{"text":"\ud83d\ude00X"}"#));
    for anchored in ["^fix", "end$", r"\bdone\b", r"(?m)^x"] {
        assert!(LineCheck::new(anchored).is_none(), "{anchored}");
    }
}

#[test]
fn case_variant_prefixes_are_deduplicated() {
    let literals = regex_prefixes("redis|postgres").unwrap();
    assert_eq!(literals.len(), 2, "{literals:?}");
    assert!(dedup_case_variants(vec!["ab".into(), "AB".into(), "ac".into()]).len() == 2);
}

#[test]
fn regex_queries_build_prefilters_from_prefixes() {
    assert!(QueryPrefilter::new(".*").is_none());
    assert!(QueryPrefilter::new("a|").is_none());
    let prefilter = QueryPrefilter::new(r"oauth\s+flow|redis").unwrap();
    assert!(prefilter.may_match(br#"{"text":"use REDIS"}"#));
    assert!(prefilter.may_match(br#"{"text":"the OAuth flow"}"#));
    assert!(!prefilter.may_match(br#"{"text":"nothing here"}"#));
    // an escape that may decode to a literal character keeps the session
    assert!(prefilter.may_match(br#"{"text":"\u0052EDIS"}"#));
}

#[test]
fn test_search_nonexistent_file() {
    let plugin = find_plugin("claude").unwrap();
    let pattern = BytesRegex::new("test").unwrap();
    assert!(!search_fulltext_matches(
        Path::new("/nonexistent/file"),
        plugin,
        &pattern
    ));
}

fn copilot_fixture(tmp: &Path) -> PathBuf {
    let copilot = tmp.join(".copilot/session-state/cp-named");
    std::fs::create_dir_all(&copilot).unwrap();
    std::fs::copy(
        fixture_path("copilot_workspace.yaml"),
        copilot.join("workspace.yaml"),
    )
    .unwrap();
    std::fs::copy(
        fixture_path("copilot_events.jsonl"),
        copilot.join("events.jsonl"),
    )
    .unwrap();
    copilot.join("workspace.yaml")
}

mod regressions;
