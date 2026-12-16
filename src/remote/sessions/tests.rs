use super::*;

fn fake_remote() -> RemoteDef {
    RemoteDef {
        name: "mydev".to_string(),
        host: "mydev.example.com".to_string(),
        ai_history_path: "ai-history".to_string(),
    }
}

#[test]
fn retag_get_meta_prefixes_path_column() {
    let remote = fake_remote();
    let line = "/srv/sessions/abc.jsonl\tcodex-001";
    let out = retag_remote_get_meta_line(line, &[0], &[], &remote);
    assert_eq!(out, "mydev:/srv/sessions/abc.jsonl\tcodex-001");
}

#[test]
fn retag_get_meta_no_path_or_resume_passes_through() {
    // Neither index set: the line is forwarded verbatim.
    let remote = fake_remote();
    let line = "codex\tadd redis caching";
    assert_eq!(
        retag_remote_get_meta_line(line, &[], &[], &remote),
        "codex\tadd redis caching"
    );
}

#[test]
fn retag_get_meta_decodes_then_re_encodes_path() {
    // Remote emits a path with a literal tab, `escape_tsv`'d to `\t`.
    // Re-tagging must decode, prefix, and re-encode so the row stays
    // well-formed and the path column reads as `<remote>:<original>`.
    let remote = fake_remote();
    let line = "/srv/odd\\ttab.jsonl\tcodex-001";
    let out = retag_remote_get_meta_line(line, &[0], &[], &remote);
    assert_eq!(out, "mydev:/srv/odd\\ttab.jsonl\tcodex-001");
}

#[test]
fn retag_get_meta_wraps_resume_cmd_with_ssh() {
    // Remote-side resume_cmd is a shell command. Wrapping with
    // `ssh -t -- <host> <quoted command>` makes it executable from the
    // local machine via `sh`.
    let remote = fake_remote();
    let line = "abc-001\tcd '/srv/repo' && 'codex' 'resume' 'abc-001'";
    let out = retag_remote_get_meta_line(line, &[], &[1], &remote);
    // Column 0 (id) is unchanged; column 1 is wrapped.
    let cols: Vec<&str> = out.split('\t').collect();
    assert_eq!(cols[0], "abc-001");
    assert!(
        cols[1].starts_with("ssh -t -- 'mydev.example.com' "),
        "expected SSH wrap, got: {:?}",
        cols[1]
    );
    assert!(
        cols[1].contains("codex"),
        "wrapped resume_cmd should still contain the agent name: {:?}",
        cols[1]
    );
}

#[test]
fn retag_get_meta_handles_duplicate_path_columns() {
    // `-o path,id,path` has two `path` columns; both must be re-tagged.
    let remote = fake_remote();
    let line = "/srv/a.jsonl\tcodex-001\t/srv/a.jsonl";
    let out = retag_remote_get_meta_line(line, &[0, 2], &[], &remote);
    assert_eq!(out, "mydev:/srv/a.jsonl\tcodex-001\tmydev:/srv/a.jsonl");
}

#[test]
fn test_build_remote_args_minimal() {
    let remote = RemoteDef {
        name: "mydev".to_string(),
        host: "mydev.example.com".to_string(),
        ai_history_path: "ai-history".to_string(),
    };
    let fields = vec![Field::Agent, Field::Title, Field::ModifiedAt];
    let filter = FilterArgs {
        agent: None,
        project: None,
        title: None,
        all_words: false,
        dir: None,
        all: false,
        all_remote: false,
        query: None,
        prompt_only: false,
        raw_search: false,
        scan: 0,
        since: None,
        until: None,
        running: false,
        no_archived: false,
        subagents: false,
        remote: vec![],
        color: false,
        no_color: false,
        no_pager: false,
        debug: false,
    };
    let args = build_remote_args(&remote, &fields, &filter);
    assert_eq!(
        args,
        vec![
            "ai-history",
            "list",
            "--json",
            "-a",
            "-o",
            "agent,title,modified_at,path,running"
        ]
    );
}

#[test]
fn test_build_remote_args_with_filters() {
    let remote = RemoteDef {
        name: "dev".to_string(),
        host: "dev".to_string(),
        ai_history_path: "/usr/local/bin/ai-history".to_string(),
    };
    let fields = vec![Field::Agent, Field::Title];
    let filter = FilterArgs {
        agent: Some("claude".to_string()),
        project: None,
        title: None,
        all_words: false,
        dir: None,
        all: true,
        all_remote: false,
        query: Some("auth".to_string()),
        prompt_only: false,
        raw_search: false,
        scan: 10,
        since: Some("3d".to_string()),
        until: None,
        running: false,
        no_archived: false,
        subagents: false,
        remote: vec![],
        color: false,
        no_color: false,
        no_pager: false,
        debug: false,
    };
    let args = build_remote_args(&remote, &fields, &filter);
    assert!(args.contains(&"-q".to_string()));
    assert!(args.contains(&"auth".to_string()));
    assert!(args.contains(&"--agent".to_string()));
    assert!(args.contains(&"claude".to_string()));
    assert!(args.contains(&"-n".to_string()));
    assert!(args.contains(&"10".to_string()));
    assert!(args.contains(&"--since".to_string()));
    assert!(args.contains(&"3d".to_string()));
}

#[test]
fn test_parse_remote_sessions_empty() {
    let sessions = parse_remote_sessions("test", "").unwrap();
    assert!(sessions.is_empty());
}

#[test]
fn test_parse_remote_sessions_json() {
    let json = r#"{"agent":"claude","title":"fix bug","modified_at":"2026-03-20 10:30","path":"~/.claude/projects/abc.jsonl","id":"abc123"}"#;
    let sessions = parse_remote_sessions("mydev", json).unwrap();
    assert_eq!(sessions.len(), 1);
    let s = &sessions[0];
    assert_eq!(
        s.fields.get(&Field::Agent).map(|v| v.as_str()),
        Some("claude")
    );
    assert_eq!(
        s.fields.get(&Field::Title).map(|v| v.as_str()),
        Some("fix bug")
    );
    // Path should be tagged with remote name
    assert!(s.fields.get(&Field::Path).unwrap().starts_with("mydev:"));
}

#[test]
fn test_parse_remote_sessions_multi_line() {
    let json = r#"{"agent":"claude","title":"one","modified_at":"2026-03-20 10:30","id":"1","path":"/p/a.jsonl"}
{"agent":"codex","title":"two","modified_at":"2026-03-19 09:00","id":"2","path":"/p/b.jsonl"}
"#;
    let sessions = parse_remote_sessions("dev", json).unwrap();
    assert_eq!(sessions.len(), 2);
}

#[test]
fn test_parse_remote_sessions_skips_records_with_missing_path() {
    // Records without a usable `path` field would be tagged as `dev:` and
    // collide with each other; skip them and warn.
    let json = r#"{"agent":"claude","id":"1"}
{"agent":"claude","id":"2","path":"/real/path.jsonl"}
{"agent":"claude","id":"3","path":""}
"#;
    let sessions = parse_remote_sessions("dev", json).unwrap();
    assert_eq!(sessions.len(), 1);
    assert!(
        sessions[0]
            .fields
            .get(&Field::Path)
            .unwrap()
            .ends_with("/real/path.jsonl")
    );
}

#[test]
fn check_unknown_remote_with_no_configured_still_flags_typo() {
    // Plan requirement: "Unknown remote prefix produces clear error".
    // When no remotes are configured the message explains that.
    let err = check_unknown_remote_with("typo:/tmp/foo", &[]).unwrap_err();
    assert!(err.contains("Unknown remote 'typo'"));
    assert!(err.contains("No remotes configured"));

    let err = check_unknown_remote_with("typo:abc-123", &[]).unwrap_err();
    assert!(err.contains("Unknown remote 'typo'"));
}

#[test]
fn check_unknown_remote_with_configured_flags_typo_path() {
    let err = check_unknown_remote_with("typo:/tmp/foo", &["mydev"]).unwrap_err();
    assert!(err.contains("Unknown remote 'typo'"));
    assert!(err.contains("mydev"));
}

#[test]
fn check_unknown_remote_with_configured_flags_typo_session_id() {
    // Regression: `ai-history resume typo:SESSION_ID` must surface a typo error
    // even though the value side has no leading slash.
    let err = check_unknown_remote_with("typo:abc-123", &["mydev"]).unwrap_err();
    assert!(err.contains("Unknown remote 'typo'"));
}

#[test]
fn check_unknown_remote_with_configured_passes_known_remote() {
    assert!(check_unknown_remote_with("mydev:/tmp/foo", &["mydev"]).is_ok());
    assert!(check_unknown_remote_with("mydev:abc-123", &["mydev"]).is_ok());
}

#[test]
fn check_unknown_remote_with_configured_passes_when_name_has_slash() {
    // The `./` workaround for unusual local files with a colon.
    assert!(check_unknown_remote_with("./a:b.jsonl", &["mydev"]).is_ok());
    assert!(check_unknown_remote_with("/abs/path:foo", &["mydev"]).is_ok());
}

#[test]
fn check_unknown_remote_with_passes_no_colon() {
    assert!(check_unknown_remote_with("abc-123", &["mydev"]).is_ok());
    assert!(check_unknown_remote_with("/path/foo.jsonl", &["mydev"]).is_ok());
}
