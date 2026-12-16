use super::*;

fn get_at(home: &Path, hit: &Value, context: &str) -> Vec<Value> {
    let out = ai_history(home)
        .args([
            "get",
            hit["path"].as_str().unwrap(),
            "--at",
            hit["position"].as_str().unwrap(),
            "-C",
            context,
            "--json",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}

#[test]
fn kinds_filter_before_limits_and_keep_positions_identical() {
    let tmp = fixture();
    // `all` is every structural kind; the default kinds are a subset of it.
    let all = search(
        tmp.path(),
        &[
            "needle",
            "--max-matches",
            "0",
            "--kind",
            "user,assistant,tool-input,tool-output",
        ],
    );
    assert_eq!(
        all.iter()
            .map(|h| h["kind"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "user",
            "user",
            "assistant",
            "assistant",
            "tool-input",
            "tool-output"
        ]
    );
    for (kind, count) in [
        ("user", 2),
        ("assistant", 2),
        ("tool-input", 1),
        ("tool-output", 1),
        ("unknown", 0),
    ] {
        let hits = search(tmp.path(), &["needle", "--kind", kind]);
        assert_eq!(hits.len(), count);
        for h in &hits {
            assert!(
                all.iter()
                    .any(|original| original["position"] == h["position"]
                        && original["text_index"] == h["text_index"])
            );
            let source = get_at(tmp.path(), h, "0");
            let selected = source.iter().find(|v| v["selected"] == true).unwrap();
            assert_eq!(selected["kind"], kind);
            let text = selected["text"].as_str().unwrap();
            let start = h["match_start"].as_u64().unwrap() as usize;
            let end = h["match_end"].as_u64().unwrap() as usize;
            assert_eq!(text[start..end].to_lowercase(), "needle");
        }
    }
    assert_eq!(
        search(tmp.path(), &["needle", "-p"]),
        search(tmp.path(), &["needle", "--kind", "user"])
    );
    assert_eq!(
        search(
            tmp.path(),
            &["needle", "--kind", "tool-output", "--max-matches", "1"]
        )
        .len(),
        1
    );
    assert_eq!(
        search(tmp.path(), &["needle", "--kind", "user,assistant"]).len(),
        4
    );
    let tiny = search(tmp.path(), &["needle", "--snippet-length", "1"]);
    assert_eq!(all[0]["position"], tiny[0]["position"]);
    for args in [
        vec!["--kind", "bogus"],
        vec!["-p", "--kind", "assistant"],
        vec!["--kind", ""],
    ] {
        ai_history(tmp.path())
            .args(["search", "needle"])
            .args(args)
            .assert()
            .failure();
    }
}

#[test]
fn get_at_context_includes_tools_and_checks_staleness() {
    let tmp = fixture();
    let hit = search(tmp.path(), &["needle", "--kind", "tool-input"]).remove(0);
    let rows = get_at(tmp.path(), &hit, "1");
    assert_eq!(rows.iter().filter(|v| v["selected"] == true).count(), 1);
    assert!(rows.iter().any(|v| v["kind"] == "user"));
    assert!(rows.iter().any(|v| v["kind"] == "assistant"));
    assert!(rows.iter().any(|v| v["kind"] == "tool-output"));
    assert!(!rows.iter().any(|v| v["text"] == "start"));
    let path = hit["path"].as_str().unwrap();
    let token = hit["position"].as_str().unwrap();
    ai_history(tmp.path())
        .args(["get", path, "--at", token, "-C", "0", "--no-color"])
        .assert()
        .success()
        .stdout(predicate::str::contains("> [tool-input]"))
        .stdout(predicate::str::contains("echo needle"));
    let mut content = fs::read_to_string(path).unwrap();
    content.push_str("\n{\"type\":\"assistant\",\"message\":{\"content\":\"appended\"}}\n");
    fs::write(path, &content).unwrap();
    assert!(
        get_at(tmp.path(), &hit, "0")
            .iter()
            .any(|v| v["selected"] == true)
    );
    fs::write(path, content.replace("echo needle", "echo changed")).unwrap();
    ai_history(tmp.path())
        .args(["get", path, "--at", token])
        .assert()
        .failure()
        .stdout(predicate::str::is_empty().or(predicate::str::contains("\"ok\":false")))
        .stderr(predicate::str::contains("stale"));
}

#[test]
fn get_at_unicode_zero_width_and_invalid_options() {
    let tmp = fixture();
    for query in ["認証", "^", "$", "NEEDLE"] {
        let hits = search(tmp.path(), &[query, "--kind", "user"]);
        for h in &hits {
            assert!(
                get_at(tmp.path(), h, "0")
                    .iter()
                    .any(|v| v["selected"] == true)
            );
        }
    }
    let hit = search(tmp.path(), &["認証"]).remove(0);
    let path = hit["path"].as_str().unwrap();
    let token = hit["position"].as_str().unwrap();
    for extra in ["--raw", "--follow", "--tsv"] {
        ai_history(tmp.path())
            .args(["get", path, "--at", token, extra])
            .assert()
            .failure();
    }
    for extra in [
        ["--head", "1"],
        ["-o", "title"],
        ["--highlight", "x"],
        ["-C", "1001"],
    ] {
        ai_history(tmp.path())
            .args(["get", path, "--at", token])
            .args(extra)
            .assert()
            .failure();
    }
    ai_history(tmp.path())
        .args(["get", path, "-C", "2"])
        .assert()
        .failure();
    for bad in ["1", "v2:1:1:0:1:abcd", "v1:0:0:0:0:a", "v1:1:1:5:1:a"] {
        ai_history(tmp.path())
            .args(["get", path, "--at", bad])
            .assert()
            .failure();
    }
    // A valid digest does not authorize splitting a UTF-8 codepoint.
    let parts: Vec<_> = token.split(':').collect();
    let malformed = format!("v1:{}:{}:1:2:{}", parts[1], parts[2], parts[5]);
    ai_history(tmp.path())
        .args(["get", path, "--at", &malformed])
        .assert()
        .failure()
        .stdout(predicate::str::is_empty().or(predicate::str::contains("\"ok\":false")));
}

#[cfg(unix)]
#[test]
fn interactive_search_selects_occurrence_and_handles_cancel() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = fixture();
    let selector = tmp.path().join("selector");
    fs::write(&selector, "#!/bin/sh\nsed -n '1p'\n").unwrap();
    fs::set_permissions(&selector, fs::Permissions::from_mode(0o755)).unwrap();
    ai_history(tmp.path())
        .args([
            "search",
            "needle",
            "--kind",
            "tool-output",
            "-i",
            "-s",
            selector.to_str().unwrap(),
            "--no-pager",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("> [tool-output]"))
        .stdout(predicate::str::contains("output needle"));
    fs::write(&selector, "#!/bin/sh\ncat >/dev/null\nexit 130\n").unwrap();
    ai_history(tmp.path())
        .args(["search", "needle", "-i", "-s", selector.to_str().unwrap()])
        .assert()
        .success()
        .stdout("");
    fs::write(&selector, "#!/bin/sh\ncat >/dev/null\nprintf 'not-a-row'\n").unwrap();
    ai_history(tmp.path())
        .args(["search", "needle", "-i", "-s", selector.to_str().unwrap()])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Invalid search selection"));
}

#[cfg(unix)]
#[test]
fn interactive_preview_roundtrips_hostile_paths_without_shell_evaluation() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = test_tempdir();
    let home = tmp.path().join("space ' $(touch HACKED)\t\nfolder");
    fs::create_dir_all(&home).unwrap();
    write_session(
        &home,
        "one",
        &home,
        &[json!({"type":"user", "message":{"content":"needle preview"}})],
    );
    let selector = tmp.path().join("fzf");
    fs::write(
        &selector,
        r#"#!/usr/bin/env python3
import os, shlex, subprocess, sys
rows = sys.stdin.read().splitlines()
row = rows[0]
fields = row.split('\t')
preview = next(arg.split('=', 1)[1] for arg in sys.argv[1:] if arg.startswith('--preview='))
preview = preview.replace('{1}', shlex.quote(fields[0])).replace('{2}', shlex.quote(fields[1]))
result = subprocess.run(['/bin/sh', '-c', preview], capture_output=True, text=True)
assert result.returncode == 0, result.stderr
assert '> [user]' in result.stdout and 'needle preview' in result.stdout, result.stdout
print(row)
"#,
    )
    .unwrap();
    fs::set_permissions(&selector, fs::Permissions::from_mode(0o755)).unwrap();
    ai_history(&home)
        .args([
            "search",
            "needle",
            "-i",
            "-s",
            selector.to_str().unwrap(),
            "--no-color",
            "--no-pager",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("needle preview"));
    assert!(!home.join("HACKED").exists());
}

#[cfg(unix)]
#[test]
fn remote_kind_filter_and_navigation_use_the_same_source_position() {
    use std::os::unix::fs::PermissionsExt;
    let local = test_tempdir();
    let remote = fixture();
    let bin = local.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let binary = assert_cmd::cargo::cargo_bin("ai-history");
    let config = format!(
        "[remotes.test]\nhost = 'example'\nai_history_path = '{}'\n",
        binary.display()
    );
    fs::write(local.path().join(".ai-historyrc"), config).unwrap();
    let script = bin.join("ssh");
    fs::write(
        &script,
        r#"#!/usr/bin/env python3
import os, shlex, sys
args = shlex.split(sys.argv[-1])
os.environ['HOME'] = os.environ['TEST_REMOTE_HOME']
os.chdir(os.environ['HOME'])
os.execv(args[0], args)
"#,
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let make = || {
        let mut c = ai_history(local.path());
        c.env("PATH", &path).env("TEST_REMOTE_HOME", remote.path());
        c
    };
    let output = make()
        .args([
            "search",
            "needle",
            "--remote",
            "test",
            "--kind",
            "tool-output",
            "--json",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let hit: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(hit["kind"], "tool-output");
    assert!(hit["path"].as_str().unwrap().starts_with("test:"));
    let output = make()
        .args([
            "get",
            hit["path"].as_str().unwrap(),
            "--at",
            hit["position"].as_str().unwrap(),
            "-C",
            "0",
            "--json",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let selected: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(selected["kind"], "tool-output");
    assert_eq!(selected["selected"], true);
    assert_eq!(selected["text"], "output needle");
}

#[test]
fn user_parts_share_locations_and_changed_duplicate_prefix_is_rejected() {
    let tmp = test_tempdir();
    let path = write_session(
        tmp.path(),
        "one",
        tmp.path(),
        &[
            json!({"type":"user","message":{"content":[
                {"type":"text","text":"first part"},
                {"type":"text","text":"needle later part"}
            ]}}),
            json!({"type":"user","message":{"content":"needle duplicate"}}),
            json!({"type":"user","message":{"content":"needle duplicate"}}),
            json!({"type":"user","message":{"content":"needle duplicate"}}),
        ],
    );
    let all = search(tmp.path(), &["needle"]);
    let prompts = search(tmp.path(), &["needle", "-p"]);
    assert_eq!(all, prompts);
    assert_eq!(all.len(), 4);
    let hit = &all[2];
    let original = fs::read_to_string(&path).unwrap();
    let mut lines: Vec<_> = original.lines().collect();
    lines.remove(1);
    fs::write(&path, lines.join("\n")).unwrap();
    ai_history(tmp.path())
        .args(["get", &path, "--at", hit["position"].as_str().unwrap()])
        .assert()
        .failure()
        .stdout(predicate::str::is_empty().or(predicate::str::contains("\"ok\":false")))
        .stderr(predicate::str::contains("stale"));
}

#[test]
fn get_at_highlights_only_the_selected_occurrence_and_preserves_plain_show() {
    let tmp = fixture();
    let hits = search(tmp.path(), &["needle", "--kind", "user"]);
    let second = &hits[1];
    let path = second["path"].as_str().unwrap();
    let token = second["position"].as_str().unwrap();
    ai_history(tmp.path())
        .args(["get", path, "--at", token, "-C", "0", "--color"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "認証 needle twice \x1b[1;33mNEEDLE\x1b[0m",
        ));
    ai_history(tmp.path())
        .args(["get", path, "--at", token, "-C", "0", "--color"])
        .env("NO_COLOR", "1")
        .assert()
        .success()
        .stdout(predicate::str::contains("\x1b").not());
    let raw = ai_history(tmp.path())
        .args(["get", path, "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    for line in String::from_utf8(raw).unwrap().lines() {
        let value: Value = serde_json::from_str(line).unwrap();
        assert!(value.get("role").is_some());
        assert!(value.get("kind").is_none());
        assert!(value.get("selected").is_none());
    }
}

/// Every occurrence reports the session it belongs to: the block heading on a
/// TTY, the appended TSV column, and the `context` JSON key. The keys and
/// columns that existed before are untouched.
#[test]
fn search_reports_the_session_context_without_changing_old_keys() {
    let tmp = fixture();
    let hits = search(tmp.path(), &["needle", "--max-matches", "1"]);
    assert_eq!(hits.len(), 1);
    let hit = &hits[0];
    for key in [
        "path",
        "agent",
        "project",
        "id",
        "modified_at",
        "title",
        "text_index",
        "match_start",
        "match_end",
        "snippet",
        "kind",
        "position",
    ] {
        assert!(hit.get(key).is_some(), "{key} must stay: {hit}");
    }
    let context = format!(
        "{agent}  {project}  {modified_at}  {title}",
        agent = hit["agent"].as_str().unwrap(),
        project = hit["project"].as_str().unwrap(),
        modified_at = hit["modified_at"].as_str().unwrap(),
        title = hit["title"].as_str().unwrap(),
    );
    assert_eq!(hit["context"], json!(context));
    // `context` is serialized last, after the keys that existed before.
    let raw = ai_history(tmp.path())
        .args(["search", "needle", "--json", "--max-matches", "1"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let raw = String::from_utf8(raw).unwrap();
    let line = raw.lines().next().unwrap();
    assert!(
        line.ends_with(&format!("\"context\":{}}}", json!(context))),
        "{line}"
    );

    let tsv = ai_history(tmp.path())
        .args(["search", "needle", "--tsv", "--max-matches", "1"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let tsv = String::from_utf8(tsv).unwrap();
    let row = tsv.lines().next().unwrap();
    let cols: Vec<&str> = row.split('\t').collect();
    assert_eq!(cols.len(), 11, "{row:?}");
    assert_eq!(cols[10], context);
    assert_eq!(cols[0], hit["path"].as_str().unwrap());
    assert_eq!(cols[8], "user");
}
