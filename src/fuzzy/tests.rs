use super::*;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;

/// Write a fake `fzf` that only answers `--version` with the given
/// banner, so the version-dependent bind selection can be exercised
/// without a real fzf install.
fn fake_fzf(dir: &std::path::Path, banner: &str, exit_code: i32) -> String {
    let path = dir.join("fzf");
    {
        let mut f = std::fs::File::create(&path).unwrap();
        writeln!(f, "#!/bin/sh\necho '{}'\nexit {}", banner, exit_code).unwrap();
    }
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    // On Linux, a child forked by a concurrent test between create and
    // close above inherits the write fd until its own exec, so exec'ing
    // this script can transiently fail with ETXTBSY (checked per inode,
    // so writing elsewhere and renaming would not help). Retry until one
    // exec succeeds: success proves no write fd remains, and nothing
    // reopens the file for writing afterwards, so the spawns under test
    // cannot hit the race.
    let mut last_err = None;
    for _ in 0..100 {
        match std::process::Command::new(&path).arg("--version").output() {
            Ok(_) => {
                last_err = None;
                break;
            }
            Err(e) => {
                last_err = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    }
    if let Some(e) = last_err {
        panic!("fake fzf never became executable: {e}");
    }
    path.to_string_lossy().into_owned()
}

fn binds_for(banner: &str) -> Vec<String> {
    binds_for_exit(banner, 0)
}

fn binds_for_exit(banner: &str, exit_code: i32) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    let selector = fake_fzf(dir.path(), banner, exit_code);
    let mut args = vec!["--preview='ai-history' get --color \"$p\"".to_string()];
    push_preview_search_binds(&mut args, "'ai-history'", false, "path", &selector);
    args
}

fn change_bind(args: &[String]) -> &String {
    args.iter()
        .find(|a| a.starts_with("--bind=change:"))
        .unwrap_or_else(|| panic!("no change bind in {args:?}"))
}

#[test]
fn preview_search_uses_bg_transform_on_fzf_063_and_later() {
    let args = binds_for("0.63.0 (test)");
    assert!(
        change_bind(&args).contains("refresh-preview+bg-transform("),
        "{args:?}"
    );
}

#[test]
fn preview_search_falls_back_to_transform_on_fzf_062() {
    let args = binds_for("0.62.0 (test)");
    let bind = change_bind(&args);
    assert!(bind.contains("refresh-preview+transform("), "{bind}");
    assert!(!bind.contains("bg-transform"), "{bind}");
}

#[test]
fn preview_search_skipped_on_fzf_before_062() {
    let args = binds_for("0.61.3 (test)");
    assert!(!args.iter().any(|a| a.starts_with("--bind=")), "{args:?}");
}

#[test]
fn preview_search_skipped_when_version_check_fails() {
    let args = binds_for_exit("0.70.0 (test)", 1);
    assert!(!args.iter().any(|a| a.starts_with("--bind=")), "{args:?}");
}

#[test]
fn preview_search_parses_prefixed_version_banner() {
    let args = binds_for("fzf 0.64.0 (debian)");
    assert!(
        change_bind(&args).contains("refresh-preview+bg-transform("),
        "{args:?}"
    );
}

/// Expand `{1}` the way fzf does for `shell` (recent fzf escapes `\` and
/// `'` for fish; POSIX shells get `'` → `'\''`) and run the resulting
/// preview command through `shell`, returning `$p`.
fn eval_preview(shell: &str, ltsv: bool, key: &str) -> String {
    eval_preview_with(shell, true, ltsv, "path", key)
}

fn eval_preview_with(
    shell: &str,
    shell_quoted_key: bool,
    ltsv: bool,
    path_prefix: &str,
    key: &str,
) -> String {
    let quoted = if shell == "fish" {
        format!("'{}'", key.replace('\\', "\\\\").replace('\'', "\\'"))
    } else {
        format!("'{}'", key.replace('\'', "'\\''"))
    };
    let cmd =
        preview_sh(shell_quoted_key, ltsv, path_prefix, "printf %s \"$p\"").replace("{1}", &quoted);
    let out = std::process::Command::new(shell)
        .arg("-c")
        .arg(cmd)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn memory_preview_caps_reads_and_rejects_swapped_links() {
    use std::fs;
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let dir = root.join("rules");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("rule 'with' spaces\nand tabs\t.md");
    let limit = memory::MAX_MEMORY_FILE_BYTES as usize;
    fs::write(&path, vec![b'x'; limit + 1]).unwrap();
    let escaped = output::escape_tsv_lossless(path.to_str().unwrap());
    let key = shell_quote(&format!("path:{escaped}x"));
    let preview = || {
        Command::new("sh")
            .arg("-c")
            .arg(memory_preview().replace("{1}", &key))
            .output()
            .unwrap()
            .stdout
    };
    assert_eq!(preview().len(), limit);

    let other = root.join("other");
    fs::create_dir(&other).unwrap();
    let outside = other.join(path.file_name().unwrap());
    fs::write(&outside, "unrelated").unwrap();
    fs::remove_file(&path).unwrap();
    symlink(&outside, &path).unwrap();
    assert!(preview().is_empty());
    fs::rename(&dir, root.join("old")).unwrap();
    symlink(&other, &dir).unwrap();
    assert!(preview().is_empty());
}

#[test]
fn preview_uses_quoted_field_placeholder_not_raw() {
    // `{r1}` needs fzf 0.61+; older fzf and sk pass it through literally.
    let cmd = preview_sh(true, true, "path", "true");
    assert!(cmd.ends_with(" sh {1}"), "{cmd}");
    assert!(!cmd.contains("{r1}"), "{cmd}");
}

#[test]
fn preview_prefix_round_trips_special_paths() {
    let path = "/tmp/a b'c\"d$x`e`\\f.jsonl";
    let ltsv_key = format!("path:{}", output::escape_tsv_lossless(&shell_quote(path)));
    // LTSV decoding goes through `$(...)`, which would drop trailing newlines.
    let nl_path = "/tmp/dir\n\n";
    let nl_key = format!(
        "path:{}",
        output::escape_tsv_lossless(&shell_quote(nl_path))
    );
    // fish is the common non-POSIX $SHELL; exercise it too when installed.
    for shell in ["sh", "bash", "fish"] {
        if std::process::Command::new(shell)
            .arg("-c")
            .arg("true")
            .stdin(std::process::Stdio::null())
            .output()
            .is_err()
        {
            continue;
        }
        assert_eq!(
            eval_preview(shell, false, &shell_quote(path)),
            path,
            "{shell}"
        );
        assert_eq!(eval_preview(shell, true, &ltsv_key), path, "{shell}");
        assert_eq!(eval_preview(shell, true, &nl_key), nl_path, "{shell}");
        // Project cwd keys are raw (not shell-quoted) `cwd:<escaped>`.
        for cwd in [path, nl_path] {
            let key = format!("cwd:{}", output::escape_tsv_lossless(cwd));
            assert_eq!(
                eval_preview_with(shell, false, true, "cwd", &key),
                cwd,
                "{shell}"
            );
        }
    }
}
