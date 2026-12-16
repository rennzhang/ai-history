use super::*;
use std::path::PathBuf;

fn test_home() -> PathBuf {
    PathBuf::from("/Users/test")
}

#[test]
fn test_expand_pattern_home() {
    let home = test_home();
    assert_eq!(
        expand_pattern("~/.claude/projects/*/*.jsonl", &home).unwrap(),
        "/Users/test/.claude/projects/*/*.jsonl"
    );
}

#[test]
fn test_expand_pattern_absolute() {
    let home = test_home();
    assert_eq!(
        expand_pattern("/custom/path/*.jsonl", &home).unwrap(),
        "/custom/path/*.jsonl"
    );
}

#[test]
fn test_expand_pattern_relative_error() {
    let home = test_home();
    assert!(expand_pattern("relative/path", &home).is_err());
}

#[test]
fn test_derive_path_markers() {
    let patterns = vec!["/Users/test/.myagent/sessions/**/*.jsonl".to_string()];
    let markers = derive_path_markers(&patterns);
    assert_eq!(markers, vec!["/Users/test/.myagent/sessions"]);
}

#[test]
fn test_derive_path_markers_fixed_prefix() {
    let patterns = vec!["/custom/path/sessions/*.jsonl".to_string()];
    let markers = derive_path_markers(&patterns);
    assert_eq!(markers, vec!["/custom/path/sessions"]);
}

#[test]
fn test_derive_path_markers_longer_wins() {
    // mydev path has a longer fixed prefix than local
    let local = vec!["/Users/test/.claude/projects/*/*.jsonl".to_string()];
    let remote = vec!["/Users/test/mnt/mydev/home/user/.claude/projects/*/*.jsonl".to_string()];
    let local_markers = derive_path_markers(&local);
    let remote_markers = derive_path_markers(&remote);
    assert!(remote_markers[0].len() > local_markers[0].len());
}

#[test]
fn test_load_config_no_ahrc() {
    // Without ~/.ai-historyrc, should return built-in defaults
    let home = PathBuf::from("/nonexistent/home");
    let (agents, remotes) = load_config(&home);
    assert_eq!(agents.len(), 9);
    assert_eq!(agents[0].id, "claude");
    assert_eq!(agents[1].id, "codex");
    assert!(!agents[0].disabled);
    assert!(remotes.is_empty());
}

#[test]
fn test_disabled_agent_does_not_fall_through_to_shorter_marker() {
    // agy (marker /.gemini/antigravity-cli/) disabled must NOT make its files
    // match gemini (marker /.gemini/).
    let home = test_home();
    let (mut agents, _) = load_config(&home);
    agents.iter_mut().find(|a| a.id == "agy").unwrap().disabled = true;
    let agy_path = Path::new(
        "/Users/test/.gemini/antigravity-cli/brain/uuid/.system_generated/logs/transcript.jsonl",
    );
    assert!(best_agent_for_path(&agents, agy_path).is_none());
    // gemini's own files still resolve to gemini
    let gemini_path = Path::new("/Users/test/.gemini/tmp/proj/chats/session-1.json");
    assert_eq!(
        best_agent_for_path(&agents, gemini_path).map(|a| a.id.as_str()),
        Some("gemini")
    );
    // and with agy enabled, the longer marker wins
    agents.iter_mut().find(|a| a.id == "agy").unwrap().disabled = false;
    assert_eq!(
        best_agent_for_path(&agents, agy_path).map(|a| a.id.as_str()),
        Some("agy")
    );
}

#[test]
fn test_parse_ahrc_disabled() {
    let toml_str = r#"
[agents.codex]
disabled = true
"#;
    let config: AhrcConfig = toml::from_str(toml_str).unwrap();
    assert!(config.agents["codex"].disabled.unwrap());
}

#[test]
fn test_parse_ahrc_extra_patterns() {
    let toml_str = r#"
[agents.claude]
extra_patterns = ["~/.claude-dev/projects/*/*.jsonl"]
"#;
    let config: AhrcConfig = toml::from_str(toml_str).unwrap();
    assert_eq!(
        config.agents["claude"].extra_patterns.as_ref().unwrap()[0],
        "~/.claude-dev/projects/*/*.jsonl"
    );
}

#[test]
fn test_extra_patterns_extend_path_markers() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    std::fs::write(
        home.join(".ai-historyrc"),
        r#"
[agents.opencode]
extra_patterns = ["~/backup/sessions.db", "~/*.db"]
"#,
    )
    .unwrap();
    let (agents, _) = load_config(home);
    let opencode = agents.iter().find(|a| a.id == "opencode").unwrap();
    let backup = home.join("backup/sessions.db");
    assert!(opencode.matches_path(&backup.join("ses_x")));
    // A marker at HOME itself would match every agent's files; the pattern
    // is still scanned, but its matches must map back to the agent.
    assert!(
        !opencode
            .path_markers
            .contains(&home.to_string_lossy().to_string())
    );
    let broad = home.join("*.db").to_string_lossy().to_string();
    assert!(opencode.glob_patterns.contains(&broad));
    assert_eq!(opencode.unattributed_patterns, vec![broad]);
}

#[test]
fn test_extra_path_marker() {
    let home = Path::new("/data/home/me");
    let others = vec![
        "/data/home/me/.claude/projects/*/*.jsonl".to_string(),
        "/data/home/me/.codex/sessions/**/*.jsonl".to_string(),
    ];
    // A literal prefix inside another agent's directory name.
    assert_eq!(
        extra_path_marker("/data/home/me/.c*.db", home, &others),
        None
    );
    assert_eq!(
        extra_path_marker("/data/home/me/.*.jsonl", home, &others),
        None
    );
    assert_eq!(
        extra_path_marker("/data/home/me/backup/sessions.db", home, &others).as_deref(),
        Some("/data/home/me/backup/sessions.db")
    );
    // An exact file directly under HOME is still distinguishable.
    assert_eq!(
        extra_path_marker("/data/home/me/opencode-backup.db", home, &others).as_deref(),
        Some("/data/home/me/opencode-backup.db")
    );
    // Globs within the file name keep the literal prefix, so agents
    // sharing a directory stay distinct.
    assert_eq!(
        extra_path_marker("/data/home/me/archive/claude-*.jsonl", home, &others).as_deref(),
        Some("/data/home/me/archive/claude-")
    );
    assert_eq!(
        extra_path_marker("/data/home/me/backup/*/x.db", home, &others).as_deref(),
        Some("/data/home/me/backup")
    );
    // Glob in the middle of a component: cut to the directory (HOME).
    assert_eq!(
        extra_path_marker("/data/home/me/.c*/x.db", home, &others),
        None
    );
    assert_eq!(extra_path_marker("/data/home/me/*.db", home, &others), None);
    // An alias of HOME (e.g. /home/me -> /data/home/me) is also rejected.
    assert_eq!(extra_path_marker("/home/me/*.jsonl", home, &others), None);
    assert_eq!(
        extra_path_marker("/tmp/archive/*/*.jsonl", home, &others).as_deref(),
        Some("/tmp/archive")
    );
}

#[test]
fn test_parse_ahrc_custom_agent() {
    let toml_str = r#"
[agents.mybot]
plugin = "claude"
file_patterns = ["~/.mybot/sessions/*.jsonl"]
"#;
    let config: AhrcConfig = toml::from_str(toml_str).unwrap();
    let mybot = &config.agents["mybot"];
    assert_eq!(mybot.plugin.as_deref(), Some("claude"));
    assert_eq!(
        mybot.file_patterns.as_ref().unwrap()[0],
        "~/.mybot/sessions/*.jsonl"
    );
}
