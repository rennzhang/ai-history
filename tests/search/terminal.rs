use super::*;

#[cfg(unix)]
fn terminal_search(home: &Path, args: &[&str], env: &[(&str, &str)]) -> String {
    use std::io::Read;
    use std::os::fd::FromRawFd;
    use std::process::Stdio;
    let mut master = -1;
    let mut slave = -1;
    // SAFETY: openpty initializes both descriptors; no termios/window override.
    assert_eq!(
        unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        },
        0
    );
    // SAFETY: the descriptors are valid, distinct, and each is owned only here.
    let (mut master, slave) =
        unsafe { (fs::File::from_raw_fd(master), fs::File::from_raw_fd(slave)) };
    let mut cmd = std::process::Command::new(assert_cmd::cargo::cargo_bin("ai-history"));
    cmd.current_dir(home)
        .env("HOME", home)
        .env("AI_HISTORY_PAGER", "cat")
        .arg("search")
        .args(args);
    for key in [
        "CLAUDE_CONFIG_DIR",
        "CODEX_HOME",
        "GEMINI_CLI_HOME",
        "COPILOT_HOME",
        "CURSOR_DATA_DIR",
        "GROK_HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "NO_COLOR",
        "AI_HISTORY_COLOR",
    ] {
        cmd.env_remove(key);
    }
    cmd.envs(env.iter().copied());
    let child = cmd
        .stdin(Stdio::null())
        .stdout(slave)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(cmd); // Close the parent's slave so reading the master can reach EOF.
    let mut bytes = Vec::new();
    let mut buf = [0; 4096];
    loop {
        match master.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => bytes.extend_from_slice(&buf[..n]),
            Err(e) if e.raw_os_error() == Some(libc::EIO) => break, // Linux PTY EOF
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => panic!("PTY read: {e}"),
        }
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(bytes).unwrap().replace("\r\n", "\n")
}

#[cfg(unix)]
#[test]
fn search_terminal_colors_layout_and_pager_obey_color_controls() {
    let tmp = fixture();
    for args in [
        vec!["needle", "--max-matches", "1", "--no-pager"],
        vec!["needle", "--max-matches", "1"],
    ] {
        let out = terminal_search(tmp.path(), &args, &[]);
        assert!(out.starts_with("\x1b[1m\x1b[36mclaude  "), "{out:?}");
        assert!(out.contains("\n\n  \x1b[2mone · user"), "{out:?}");
        assert!(
            out.contains("認証 \x1b[1;33mneedle\x1b[0m twice NEEDLE"),
            "{out:?}"
        );
        assert!(
            out.contains("\n  \x1b[2m└ 展开：ai-history get one --at "),
            "{out:?}"
        );
        let plain = terminal_search(tmp.path(), &args, &[("NO_COLOR", "1")]);
        assert!(!plain.contains('\x1b'));
        assert!(plain.contains("\n  one · user · 認証 needle twice NEEDLE"));
        assert!(plain.contains("\n  └ 展开：ai-history get one --at "));
        assert!(!plain.contains("bytes"));
        assert!(!plain.contains(".jsonl"));
        assert!(!plain.contains("#2"));
    }
    for args in [vec!["needle", "--no-color"], vec!["needle", "--color"]] {
        let out = terminal_search(tmp.path(), &args, &[("NO_COLOR", "1")]);
        assert!(!out.contains('\x1b')); // Existing NO_COLOR precedence is preserved.
    }
    let out = terminal_search(tmp.path(), &["needle", "--no-color"], &[]);
    assert!(!out.contains('\x1b'));
}

#[test]
fn search_structured_output_stays_plain_even_with_color_forced() {
    let tmp = fixture();
    for format in ["--json", "--tsv"] {
        let run = |extra: &[&str]| {
            ai_history(tmp.path())
                .args(["search", "needle", format])
                .args(extra)
                .assert()
                .success()
                .get_output()
                .stdout
                .clone()
        };
        let plain = run(&[]);
        assert_eq!(run(&["--color"]), plain);
        assert_eq!(run(&["--verbose"]), plain);
        assert_eq!(run(&["--color", "-v"]), plain);
        assert!(!plain.contains(&0x1b));
        assert!(!String::from_utf8(plain).unwrap().contains("_snippet_match"));
    }
    let output = ai_history(tmp.path())
        .args([
            "search",
            "needle",
            "--json",
            "--search-wire",
            "--max-matches",
            "1",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let wire: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(wire["_snippet_match"], json!([7, 13]));
}

#[cfg(unix)]
#[test]
fn search_compact_groups_passages_and_verbose_restores_locations() {
    let tmp = test_tempdir();
    let path = write_session(
        tmp.path(),
        "one",
        tmp.path(),
        &[
            json!({"type":"user", "message":{"content":"needle A"}}),
            json!({"type":"assistant", "message":{"content":"needle B"}}),
        ],
    );
    let older = write_session(
        tmp.path(),
        "two",
        tmp.path(),
        &[json!({"type":"user", "message":{"content":"needle C"}})],
    );
    fs::File::options()
        .write(true)
        .open(&older)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))
        .unwrap();
    let plain = terminal_search(tmp.path(), &["needle", "--no-color"], &[]);
    assert!(
        plain.contains("\n  one · user · needle A\n  └ 展开：ai-history get one --at "),
        "{plain:?}"
    );
    assert!(
        plain.contains("\n  one · assistant · needle B"),
        "{plain:?}"
    );
    assert_eq!(plain.matches("claude  ").count(), 2, "{plain:?}");
    assert!(!plain.contains("text #"));
    assert!(!plain.contains("bytes"));
    assert!(!plain.contains(&path));
    let verbose = terminal_search(tmp.path(), &["needle", "-v", "--no-color"], &[]);
    assert!(verbose.contains(&path));
    assert!(verbose.contains(&older));
    assert!(
        verbose.contains("\n  text #2  bytes 0..6\n  └ 展开：ai-history get one --at v1:"),
        "{verbose:?}"
    );
    assert!(
        verbose.contains("\n\n  one · assistant · needle B"),
        "{verbose:?}"
    );
    let colored = terminal_search(tmp.path(), &["needle", "--verbose"], &[]);
    assert!(colored.contains("\x1b[2mtext #2  bytes 0..6\x1b[0m"));
    assert!(colored.contains("\x1b[1;33mneedle\x1b[0m"));
}

/// An explicit `--format pretty` must beat the TTY check: a pipe gets the
/// multi-line blocks, while the same command without the flag keeps TSV.
#[test]
fn explicit_format_pretty_forces_blocks_when_piped() {
    let tmp = fixture();
    let run = |args: &[&str]| {
        String::from_utf8(
            ai_history(tmp.path())
                .args(args)
                .assert()
                .success()
                .get_output()
                .stdout
                .clone(),
        )
        .unwrap()
    };
    let pretty = run(&[
        "search",
        "needle",
        "--format",
        "pretty",
        "--max-matches",
        "1",
    ]);
    assert!(
        pretty.contains("\n  └ 展开：ai-history get one --at "),
        "{pretty:?}"
    );
    assert!(pretty.contains("\n  one · user · "), "{pretty:?}");
    assert!(!pretty.contains('\t'), "no TSV row: {pretty:?}");

    let tsv = run(&["search", "needle", "--max-matches", "1"]);
    assert!(tsv.contains('\t'), "{tsv:?}");
    assert!(!tsv.contains("└ 展开："), "{tsv:?}");
}

#[cfg(unix)]
#[test]
fn search_remote_runs_on_host_and_merges_with_global_limit() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = fixture();
    let bin = tmp.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(
        tmp.path().join(".ai-historyrc"),
        "[remotes.test]\nhost = 'example.test'\nai_history_path = 'remote-ai-history'\n",
    )
    .unwrap();
    let hit = json!({"path":"/remote/one.jsonl", "agent":"claude", "project":"remote",
        "id":"one", "title":"remote session", "modified_at":"2099-01-01 00:00",
        "text_index":2, "match_start":0, "match_end":6, "snippet":"needle", "kind":"user", "position":format!("v1:2:1:0:6:{}", "a".repeat(64)), "_snippet_match":[0,6]});
    let script = bin.join("ssh");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$HOME/ssh-args\"\ncat <<'RESULT'\n{hit}\nRESULT\n"
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let output = ai_history(tmp.path())
        .env("PATH", &path)
        .args(["search", "needle", "-A", "--max-matches", "1", "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let hit: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(hit["path"], "test:/remote/one.jsonl");
    let ssh_args = fs::read_to_string(tmp.path().join("ssh-args")).unwrap();
    // The default kinds are forwarded explicitly, so a remote running an
    // older ai-history answers with the same records.
    assert!(ssh_args.contains(
        "'remote-ai-history' 'search' '--json' '-a' '--kind' 'user,assistant' '-q' 'needle'"
    ));
    assert!(ssh_args.contains("'--max-matches' '1'"));
    assert!(ssh_args.contains("'--search-wire'"));
    assert!(hit.get("_snippet_match").is_none());
    let terminal = terminal_search(
        tmp.path(),
        &["needle", "--remote", "test", "--max-matches", "1"],
        &[("PATH", &path)],
    );
    assert!(terminal.contains("claude  remote  2099-01-01 00:00  remote session"));
    assert!(terminal.contains("remote:test"));
    assert!(terminal.contains('·'));
    assert!(terminal.contains("└ 展开：ai-history get 'test:/remote/one.jsonl' --at "));
    let verbose = terminal_search(
        tmp.path(),
        &[
            "needle",
            "--remote",
            "test",
            "--max-matches",
            "1",
            "--verbose",
        ],
        &[("PATH", &path)],
    );
    assert!(verbose.contains("test:/remote/one.jsonl"));
    assert!(verbose.contains("text #2  bytes 0..6"));
    assert!(terminal.contains("\x1b[1;33mneedle\x1b[0m"));
    assert!(!ssh_args.contains("'--remote'"));
    assert!(!ssh_args.contains("'-A'"));
    // Search succeeds on empty results; every failed SSH command is an error,
    // even if stderr includes an older command's empty-result message.
    fs::write(&script, "#!/bin/sh\necho 'No sessions found' >&2\nexit 1\n").unwrap();
    ai_history(tmp.path())
        .env("PATH", &path)
        .args(["search", "needle", "--remote", "test"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("No sessions found"));
    // A remote running an old version must not be silently treated as zero matches.
    fs::write(&script, "#!/bin/sh\necho unsupported >&2\nexit 2\n").unwrap();
    ai_history(tmp.path())
        .env("PATH", &path)
        .args(["search", "needle", "--remote", "test"])
        .assert()
        .failure()
        .stdout(predicate::str::is_empty().or(predicate::str::contains("\"ok\":false")))
        .stderr(predicate::str::contains("unsupported"));
    fs::write(&script, "#!/bin/sh\necho '{\"id\":\"old list schema\"}'\n").unwrap();
    ai_history(tmp.path())
        .env("PATH", &path)
        .args(["search", "needle", "--remote", "test"])
        .assert()
        .failure()
        .stdout(predicate::str::is_empty().or(predicate::str::contains("\"ok\":false")))
        .stderr(predicate::str::contains("Update ai-history"));
}
