use super::*;
use crate::agents::common::mmap_file;
use crate::agents::find_plugin;
use std::path::PathBuf;
use std::sync::Once;

static INIT: Once = Once::new();

fn ensure_config() {
    INIT.call_once(|| {
        let home = crate::agents::common::canonical_home();
        crate::config::init(&home);
    });
}

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn opts(transcript_limit: usize, title_limit: usize) -> ResolveOpts {
    ResolveOpts::new("", transcript_limit, title_limit)
}

#[test]
fn test_resolve_fields_claude() {
    ensure_config();
    let path = fixture_path("claude_session.jsonl");
    let plugin = find_plugin("claude").unwrap();
    let home = Path::new("/Users/test");
    let fields = vec![
        Field::Agent,
        Field::Project,
        Field::Title,
        Field::Turns,
        Field::Size,
        Field::FirstPrompt,
    ];
    let result = resolve_fields(
        &path,
        plugin,
        SystemTime::now(),
        home,
        &fields,
        &opts(500, 30),
    );
    assert_eq!(result.get(&Field::Agent).unwrap(), "claude");
    assert_eq!(result.get(&Field::Project).unwrap(), "myproject");
    assert_eq!(result.get(&Field::Title).unwrap(), "fix-auth-bug");
    assert_eq!(result.get(&Field::Turns).unwrap(), "2");
    assert_eq!(result.get(&Field::FirstPrompt).unwrap(), "fix the auth bug");
    assert!(result.get(&Field::Size).unwrap().parse::<u64>().unwrap() > 0);
}

#[test]
fn test_resolve_project_codex_basename() {
    let path = fixture_path("codex_session.jsonl");
    let plugin = find_plugin("codex").unwrap();
    let home = Path::new("/Users/test");
    let fields = vec![Field::Project];
    let result = resolve_fields(
        &path,
        plugin,
        SystemTime::now(),
        home,
        &fields,
        &opts(500, 30),
    );
    assert_eq!(result.get(&Field::Project).unwrap(), "api-server");
}

#[test]
fn test_resolve_transcript_gemini() {
    let path = fixture_path("gemini_session.json");
    let plugin = find_plugin("gemini").unwrap();
    let fields = vec![Field::Transcript];
    let result = resolve_fields(
        &path,
        plugin,
        SystemTime::now(),
        Path::new("/"),
        &fields,
        &opts(500, 30),
    );
    let body = result.get(&Field::Transcript).unwrap();
    assert!(body.contains("review this plan"));
    assert!(body.contains("Looks good."));
}

#[test]
fn test_resolve_messages_cursor() {
    let path = fixture_path("cursor_session.jsonl");
    let plugin = find_plugin("cursor").unwrap();
    let fields = vec![Field::Messages];
    let result = resolve_fields(
        &path,
        plugin,
        SystemTime::now(),
        Path::new("/"),
        &fields,
        &opts(500, 30),
    );
    let arr: Vec<serde_json::Value> =
        serde_json::from_str(result.get(&Field::Messages).unwrap()).unwrap();
    assert_eq!(arr[0]["role"], "user");
    assert_eq!(arr[1]["role"], "assistant");
}

#[test]
fn test_resolve_turns_gemini() {
    let path = fixture_path("gemini_session.json");
    let plugin = find_plugin("gemini").unwrap();
    let fields = vec![Field::Turns];
    let result = resolve_fields(
        &path,
        plugin,
        SystemTime::now(),
        Path::new("/"),
        &fields,
        &opts(500, 30),
    );
    assert_eq!(result.get(&Field::Turns).unwrap(), "2");
}

#[test]
fn test_resolve_fields_gemini_jsonl() {
    let path = fixture_path("gemini_session.jsonl");
    let plugin = find_plugin("gemini").unwrap();
    let fields = vec![Field::Turns, Field::FirstPrompt, Field::Id];
    let result = resolve_fields(
        &path,
        plugin,
        SystemTime::now(),
        Path::new("/"),
        &fields,
        &opts(500, 30),
    );
    assert_eq!(result.get(&Field::Turns).unwrap(), "2");
    assert_eq!(
        result.get(&Field::FirstPrompt).unwrap(),
        "draft the migration plan"
    );
    assert_eq!(result.get(&Field::Id).unwrap(), "gemini-jsonl-001");
}

#[test]
fn test_resolve_matched_prompt_only() {
    let path = fixture_path("claude_session.jsonl");
    let plugin = find_plugin("claude").unwrap();
    let fields = vec![Field::Matched];
    let result = resolve_fields(
        &path,
        plugin,
        SystemTime::now(),
        Path::new("/"),
        &fields,
        &ResolveOpts::new("auth", 500, 30),
    );
    assert!(result.get(&Field::Matched).unwrap().contains("auth"));
}

#[test]
fn test_resolve_resume_command_claude() {
    let path = fixture_path("claude_session.jsonl");
    let plugin = find_plugin("claude").unwrap();
    let home = Path::new("/Users/test");
    let fields = vec![Field::ResumeCmd];
    let result = resolve_fields(
        &path,
        plugin,
        SystemTime::now(),
        home,
        &fields,
        &opts(500, 30),
    );
    assert_eq!(
        result.get(&Field::ResumeCmd),
        Some(&"cd '/Users/test/myproject' && 'claude' '--resume' 'claude_session'".to_string())
    );
}

#[test]
fn test_resolve_resume_command_codex() {
    let path = fixture_path("codex_session.jsonl");
    let plugin = find_plugin("codex").unwrap();
    let home = Path::new("/Users/test");
    let fields = vec![Field::ResumeCmd];
    let result = resolve_fields(
        &path,
        plugin,
        SystemTime::now(),
        home,
        &fields,
        &opts(500, 30),
    );
    assert_eq!(
        result.get(&Field::ResumeCmd),
        Some(&"cd '/Users/test/api-server' && 'codex' 'resume' 'codex-sess-001'".to_string())
    );
}

#[test]
fn test_truncate_chars() {
    assert_eq!(truncate_chars("short", 30), "short");
    assert_eq!(truncate_chars("hello world", 5), "hello..");
    assert_eq!(truncate_chars("exact", 5), "exact");
    assert_eq!(truncate_chars("日本語テスト", 3), "日本語..");
    assert_eq!(truncate_chars("anything", 0), "anything");
}

#[test]
fn test_title_fallback_truncated() {
    let path = fixture_path("codex_session.jsonl");
    let plugin = find_plugin("codex").unwrap();
    let home = Path::new("/Users/test");
    let fields = vec![Field::Title];
    let result = resolve_fields(
        &path,
        plugin,
        SystemTime::now(),
        home,
        &fields,
        &opts(500, 10),
    );
    let title = result.get(&Field::Title).unwrap();
    assert!(title.ends_with("..") || title.chars().count() <= 10);
}

#[test]
fn test_title_fallback_without_first_prompt_field() {
    let path = fixture_path("codex_session.jsonl");
    let plugin = find_plugin("codex").unwrap();
    let home = Path::new("/Users/test");
    let fields = vec![Field::Title];
    let result = resolve_fields(
        &path,
        plugin,
        SystemTime::now(),
        home,
        &fields,
        &opts(500, 30),
    );
    let title = result.get(&Field::Title).unwrap();
    assert!(
        !title.is_empty(),
        "Title should not be empty when first prompt exists"
    );
}

#[test]
fn test_title_explicit_truncated_by_limit() {
    let path = fixture_path("claude_session.jsonl");
    let plugin = find_plugin("claude").unwrap();
    let home = Path::new("/Users/test");
    let fields = vec![Field::Title];
    let result = resolve_fields(
        &path,
        plugin,
        SystemTime::now(),
        home,
        &fields,
        &opts(500, 5),
    );
    assert_eq!(result.get(&Field::Title).unwrap(), "fix-a..");
}

#[test]
fn test_title_explicit_no_truncate_when_short() {
    let path = fixture_path("claude_session.jsonl");
    let plugin = find_plugin("claude").unwrap();
    let home = Path::new("/Users/test");
    let fields = vec![Field::Title];
    let result = resolve_fields(
        &path,
        plugin,
        SystemTime::now(),
        home,
        &fields,
        &opts(500, 50),
    );
    assert_eq!(result.get(&Field::Title).unwrap(), "fix-auth-bug");
}

#[test]
fn test_title_no_limit() {
    let path = fixture_path("codex_session.jsonl");
    let plugin = find_plugin("codex").unwrap();
    let home = Path::new("/Users/test");
    let fields = vec![Field::Title];
    let result = resolve_fields(
        &path,
        plugin,
        SystemTime::now(),
        home,
        &fields,
        &opts(500, 0),
    );
    let title = result.get(&Field::Title).unwrap();
    assert!(!title.is_empty());
    assert!(!title.ends_with(".."), "title_limit=0 should not truncate");
}

#[test]
fn test_cursor_title_unwraps_user_query() {
    let path = fixture_path("cursor_user_query.jsonl");
    let plugin = find_plugin("cursor").unwrap();
    let fields = vec![Field::Title];
    let result = resolve_fields(
        &path,
        plugin,
        SystemTime::now(),
        Path::new("/"),
        &fields,
        &opts(500, 80),
    );
    assert_eq!(result.get(&Field::Title).unwrap(), "wrapped prompt line");
}

#[test]
fn test_claude_user_content_array() {
    let path = fixture_path("claude_user_array.jsonl");
    let plugin = find_plugin("claude").unwrap();
    let fields = vec![Field::FirstPrompt];
    let result = resolve_fields(
        &path,
        plugin,
        SystemTime::now(),
        Path::new("/Users/test"),
        &fields,
        &opts(500, 30),
    );
    assert_eq!(
        result.get(&Field::FirstPrompt).unwrap(),
        "from array content"
    );
}

#[test]
fn test_title_fallback_to_stem() {
    let plugin = find_plugin("cursor").unwrap();
    let dir = std::env::temp_dir().join(format!("ai-history-title-stem-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let empty = dir.join("only_assistant.jsonl");
    std::fs::write(
        &empty,
        r#"{"role":"assistant","message":{"content":[{"type":"text","text":"hi"}]}}"#,
    )
    .unwrap();
    let fields = vec![Field::Title];
    let result = resolve_fields(
        &empty,
        plugin,
        SystemTime::now(),
        Path::new("/"),
        &fields,
        &opts(500, 30),
    );
    assert_eq!(result.get(&Field::Title).unwrap(), "only_assistant");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_resolve_matched_mmap_basic() {
    let path = fixture_path("claude_session.jsonl");
    let re = BytesRegex::new("(?iu)auth").unwrap();
    let result = resolve_matched_mmap(&path, find_plugin("claude").unwrap(), &re, None, None);
    assert!(!result.is_empty());
    assert!(result.contains("auth"));
}

#[test]
fn test_resolve_matched_mmap_no_match() {
    let path = fixture_path("claude_session.jsonl");
    let re = BytesRegex::new("ZZZZNOTEXIST").unwrap();
    let result = resolve_matched_mmap(&path, find_plugin("claude").unwrap(), &re, None, None);
    assert!(result.is_empty());
}

#[test]
fn test_resolve_matched_mmap_nonexistent_file() {
    let re = BytesRegex::new("test").unwrap();
    let result = resolve_matched_mmap(
        Path::new("/nonexistent"),
        find_plugin("claude").unwrap(),
        &re,
        None,
        None,
    );
    assert!(result.is_empty());
}

#[test]
fn test_resolve_matched_mmap_returns_first_match_only() {
    let dir = std::env::temp_dir().join(format!("ai-history-matched-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("many_matches.txt");
    let content = (0..10)
        .map(|i| format!("line {} hello world", i))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&path, content).unwrap();
    let re = BytesRegex::new("hello").unwrap();
    let result = resolve_matched_mmap(&path, find_plugin("claude").unwrap(), &re, None, None);
    // Returns only the first match context (no " | " separator)
    assert!(result.contains("hello"));
    assert!(
        !result.contains(" | "),
        "Should return single excerpt, got: {}",
        result
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_resolve_matched_prompts() {
    let path = fixture_path("claude_session.jsonl");
    let plugin = find_plugin("claude").unwrap();
    let re = Regex::new("(?i)auth").unwrap();
    let result = crate::search::search_prompts(&path, plugin, &re, None).unwrap_or_default();
    assert!(result.contains("auth"));
}

#[test]
fn test_resolve_matched_prompts_no_assistant_match() {
    // "fix" appears only in assistant response "I'll fix that for you."
    let path = fixture_path("claude_session.jsonl");
    let plugin = find_plugin("claude").unwrap();
    let re = Regex::new("(?i)fix that").unwrap();
    let result = crate::search::search_prompts(&path, plugin, &re, None).unwrap_or_default();
    // Should NOT match since it's in assistant text, not user prompt
    assert!(result.is_empty());
}

#[test]
fn test_extract_match_context_basic() {
    let text = "hello world, this is a test string";
    let start = text.find("test").unwrap();
    let end = start + "test".len();
    let result = extract_match_context(text, start, end, 10);
    assert!(result.contains("test"));
}

#[test]
fn test_extract_match_context_no_before_context() {
    // When match is long enough that before_chars == 0
    let text = "abcdefghijklmnopqrstuvwxyz";
    // Match the entire string (match_len_chars >= max_context)
    let result = extract_match_context(text, 0, text.len(), 5);
    assert!(!result.is_empty());
}

#[test]
fn test_extract_match_context_multibyte() {
    let text = "こんにちは世界テスト文字列";
    // Find "テスト" in the string
    let start = text.find("テスト").unwrap();
    let end = start + "テスト".len();
    let result = extract_match_context(text, start, end, 10);
    assert!(result.contains("テスト"));
}

#[test]
fn test_extract_match_context_invalid_boundary() {
    let text = "café";
    // 'é' is 2 bytes (0xC3 0xA9); byte offset 3 is the start of 'é' and byte offset 4 is mid-character
    let result = extract_match_context(text, 4, 5, 10);
    assert_eq!(result, "");
}

#[test]
fn test_extract_match_context_at_start() {
    let text = "hello world";
    let result = extract_match_context(text, 0, 5, 10);
    assert!(result.starts_with("hello"));
}

#[test]
fn test_extract_match_context_at_end() {
    let text = "hello world";
    let result = extract_match_context(text, 6, 11, 10);
    assert!(result.ends_with("world"));
}

#[test]
fn test_extract_context_from_bytes_ascii() {
    let data = b"hello world test string";
    let start = 12; // "test"
    let end = 16;
    let result = extract_context_from_bytes(data, start, end, 10);
    assert!(result.contains("test"));
}

#[test]
fn test_extract_context_from_bytes_multibyte() {
    let text = "前後のテスト文字列です";
    let data = text.as_bytes();
    let start = text.find("テスト").unwrap();
    let end = start + "テスト".len();
    let result = extract_context_from_bytes(data, start, end, 10);
    assert!(result.contains("テスト"));
}

#[test]
fn test_extract_context_from_bytes_boundary_snap() {
    // Simulate bytes::Regex returning mid-char offset
    let text = "cafébar";
    let data = text.as_bytes();
    // 'é' = bytes [4,5], so offset 5 is mid-char in the 'é'
    // This should snap and still produce output
    let result = extract_context_from_bytes(data, 4, 6, 10);
    assert!(!result.is_empty());
}

#[test]
fn test_claude_first_user_prompt_from_mmap() {
    use crate::agents::claude::ClaudePlugin;
    let path = fixture_path("claude_session.jsonl");
    let mmap = mmap_file(&path).unwrap();
    let result = ClaudePlugin::first_user_prompt_from_mmap(&mmap);
    assert_eq!(result, Some("fix the auth bug".to_string()));
}

#[test]
fn test_claude_first_user_prompt_from_mmap_skips_system() {
    use crate::agents::claude::ClaudePlugin;
    let path = fixture_path("claude_session.jsonl");
    let mmap = mmap_file(&path).unwrap();
    let result = ClaudePlugin::first_user_prompt_from_mmap(&mmap);
    // Should skip the <command-name> line and return first real user prompt
    assert_eq!(result, Some("fix the auth bug".to_string()));
}

#[test]
fn test_claude_first_user_prompt_from_mmap_content_array() {
    use crate::agents::claude::ClaudePlugin;
    let path = fixture_path("claude_user_array.jsonl");
    let mmap = mmap_file(&path).unwrap();
    let result = ClaudePlugin::first_user_prompt_from_mmap(&mmap);
    assert_eq!(result, Some("from array content".to_string()));
}

#[test]
fn test_resolve_opts_default() {
    let opts = ResolveOpts::default();
    assert_eq!(opts.transcript_limit, 0);
    assert_eq!(opts.title_limit, 0);
    assert!(opts.query_re.is_none());
}

#[test]
fn test_resolve_opts_default_with_title_limit() {
    let opts = ResolveOpts::default_with_title_limit(50);
    assert_eq!(opts.title_limit, 50);
    assert_eq!(opts.transcript_limit, 0);
    assert!(opts.query_re.is_none());
}

#[test]
fn test_resolve_opts_new_with_query() {
    let opts = ResolveOpts::new("auth", 500, 30);
    assert_eq!(opts.transcript_limit, 500);
    assert_eq!(opts.title_limit, 30);
    assert!(opts.query_re.is_some());
}

#[test]
fn test_resolve_opts_new_empty_query() {
    let opts = ResolveOpts::new("", 0, 0);
    assert!(opts.query_re.is_none());
}
