#![cfg(unix)]

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use assert_cmd::Command;
use predicates::prelude::*;
use tempfile::TempDir;

fn fixture() -> TempDir {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let remote = home.join("remote home");
    let bin = home.join("bin");
    fs::create_dir(&bin).unwrap();
    symlink(
        assert_cmd::cargo::cargo_bin("ai-history"),
        bin.join("ai-history"),
    )
    .unwrap();
    symlink("/bin/sh", bin.join("sh")).unwrap();
    // Run the remote command in a second isolated HOME. Only these local
    // stand-ins and the binary under test are on PATH on either side.
    let scripts = [
        (
            "ssh",
            r#"while [ "$#" -gt 0 ] && [ "$1" != "--" ]; do shift; done
[ "$2" = "example.test" ] || exit 1
shift 2
export HOME="$HOME/remote home"
cd "$HOME" || exit 1
exec /bin/sh -c "$*""#,
        ),
        ("copilot", r#"printf '%s\n' "$@""#),
    ];
    for (name, script) in scripts {
        let path = bin.join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::write(
        home.join(".ai-historyrc"),
        "[remotes.test]\nhost = 'example.test'\nai_history_path = 'ai-history'\n",
    )
    .unwrap();
    let codex = remote.join(".codex/sessions");
    fs::create_dir_all(&codex).unwrap();
    fs::write(
        codex.join("one.jsonl"),
        include_str!("fixtures/codex_session.jsonl"),
    )
    .unwrap();
    let copilot = remote.join(".copilot/session-state/codex-sess-001");
    fs::create_dir_all(&copilot).unwrap();
    fs::write(
        copilot.join("workspace.yaml"),
        format!("id: codex-sess-001\ncwd: {}\n", remote.display()),
    )
    .unwrap();
    fs::write(
        copilot.join("events.jsonl"),
        r#"{"type":"user.message","data":{"content":"remote needle"}}"#,
    )
    .unwrap();
    tmp
}

fn isolated(home: &Path, program: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .env("HOME", home)
        .env("PATH", home.join("bin"))
        .current_dir(home);
    cmd
}

#[test]
fn remote_search_hint_opens_the_matching_file() {
    let tmp = fixture();
    let home = tmp.path();
    let result = isolated(home, "ai-history")
        .args(["search", "needle", "--remote", "test", "--format", "pretty"])
        .assert()
        .success();
    let output = std::str::from_utf8(&result.get_output().stdout).unwrap();
    let command = output
        .split_once("展开：")
        .unwrap()
        .1
        .lines()
        .next()
        .unwrap();
    isolated(home, "/bin/sh")
        .args(["-c", command])
        .assert()
        .success()
        .stdout(predicate::str::contains("remote needle"));
}

#[test]
fn remote_get_scopes_transcript_and_metadata_to_the_agent() {
    let tmp = fixture();
    let home = tmp.path();
    let args = ["get", "test:codex-sess-001", "--agent", "copilot"];
    isolated(home, "ai-history")
        .args(args)
        .arg("--json")
        .assert()
        .success()
        .stdout(predicate::str::contains("remote needle"));
    isolated(home, "ai-history")
        .args(args)
        .args(["-o", "agent"])
        .assert()
        .success()
        .stdout("copilot\n");
}

#[test]
fn remote_resume_and_printed_command_select_the_same_agent() {
    let tmp = fixture();
    let home = tmp.path();
    let args = [
        "resume",
        "test:codex-sess-001",
        "--agent",
        "copilot",
        "--",
        "two words",
        "it's",
    ];
    let expected = "--resume=codex-sess-001\ntwo words\nit's\n";
    isolated(home, "ai-history")
        .args(args)
        .assert()
        .success()
        .stdout(expected);
    let result = isolated(home, "ai-history")
        .args(["resume", "--print"])
        .args(&args[1..])
        .assert()
        .success();
    let command = std::str::from_utf8(&result.get_output().stdout).unwrap();
    isolated(home, "/bin/sh")
        .args(["-c", command])
        .assert()
        .success()
        .stdout(expected);
}
