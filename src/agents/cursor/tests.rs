use super::*;

fn mkdirs(root: &Path, rels: &[&str]) {
    for rel in rels {
        std::fs::create_dir_all(root.join(rel)).unwrap();
    }
}

fn decode(root: &Path, encoded: &str) -> String {
    decode_cursor_path_inner(root, encoded).unwrap()
}

fn temp_root() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    (tmp, root)
}

#[test]
fn encode_component_collapses_non_alphanumerics() {
    assert_eq!(encode_cursor_component(".claude"), "claude");
    assert_eq!(encode_cursor_component("pce_flutter"), "pce-flutter");
    assert_eq!(encode_cursor_component("github.com"), "github-com");
    assert_eq!(encode_cursor_component("a--b__"), "a-b");
}

#[test]
fn decode_keeps_leading_data_component() {
    let (_tmp, root) = temp_root();
    mkdirs(
        &root,
        &["data/home/u/src/github.com/nihen/ai-history", "home"],
    );
    assert_eq!(
        decode(&root, "data-home-u-src-github-com-nihen-ai-history"),
        root.join("data/home/u/src/github.com/nihen/ai-history")
            .to_string_lossy()
    );
}

#[test]
fn decode_restores_dots_underscores_dashes_and_hidden_dirs() {
    let (_tmp, root) = temp_root();
    let rel = "src/a-d-systems/pce_flutter/.claude/worktrees/wt-pce-flutter-pr284";
    mkdirs(&root, &[rel, "src/a"]);
    assert_eq!(
        decode(
            &root,
            "src-a-d-systems-pce-flutter-claude-worktrees-wt-pce-flutter-pr284"
        ),
        root.join(rel).to_string_lossy()
    );
}

#[test]
fn decode_backtracks_from_dead_ends() {
    let (_tmp, root) = temp_root();
    // `foo-bar` is the longer match but leads nowhere; `foo/bar/baz` is right.
    mkdirs(&root, &["foo-bar", "foo/bar/baz"]);
    assert_eq!(
        decode(&root, "foo-bar-baz"),
        root.join("foo/bar/baz").to_string_lossy()
    );
}

#[test]
fn decode_removed_dir_keeps_deepest_existing_ancestor() {
    let (_tmp, root) = temp_root();
    mkdirs(&root, &["src/chatCX-AXA"]);
    assert_eq!(
        decode(&root, "src-chatCX-AXA-worktrees-4297-chat-scroll"),
        root.join("src/chatCX-AXA/worktrees-4297-chat-scroll")
            .to_string_lossy()
    );
}

#[cfg(unix)]
#[test]
fn decode_resolves_symlinked_prefix() {
    let (_tmp, root) = temp_root();
    mkdirs(&root, &["data/home/u/proj"]);
    std::os::unix::fs::symlink(root.join("data/home"), root.join("home")).unwrap();
    assert_eq!(
        decode(&root, "home-u-proj"),
        root.join("data/home/u/proj").to_string_lossy()
    );
}

#[test]
fn resume_args_are_interactive() {
    let args = PLUGIN
        .resume_args(
            Path::new("/h/.cursor/projects/p/agent-transcripts/abc/abc.jsonl"),
            Path::new("/h"),
        )
        .unwrap();
    assert_eq!(args, ["cursor-agent", "--resume", "abc"]);
}

#[test]
fn resume_id_rejects_option_like_stems() {
    let path = Path::new("/h/.cursor/projects/p/agent-transcripts/--yolo.jsonl");
    assert_eq!(PLUGIN.resolve_resume_id(path, Path::new("/h")), None);
}

#[test]
fn decode_empty_is_none() {
    let (_tmp, root) = temp_root();
    assert_eq!(decode_cursor_path_inner(&root, ""), None);
    assert_eq!(decode_cursor_path_inner(&root, "---"), None);
}

#[test]
fn decode_unknown_tree_reads_dashes_as_slashes() {
    let (_tmp, root) = temp_root();
    assert_eq!(
        decode(&root, "Users-u-src-app"),
        root.join("Users/u/src/app").to_string_lossy()
    );
}

#[test]
fn decode_prefers_longest_component_on_ambiguous_leaf() {
    let (_tmp, root) = temp_root();
    mkdirs(&root, &["p/foo/bar", "p/foo-bar"]);
    assert_eq!(
        decode(&root, "p-foo-bar"),
        root.join("p/foo-bar").to_string_lossy()
    );
}

#[test]
fn decode_descends_through_dirs_without_ascii_alphanumerics() {
    let (_tmp, root) = temp_root();
    mkdirs(&root, &["Users/u/日本語/深い/leaf", "a/_/b"]);
    assert_eq!(
        decode(&root, "Users-u-leaf"),
        root.join("Users/u/日本語/深い/leaf").to_string_lossy()
    );
    assert_eq!(decode(&root, "a-b"), root.join("a/_/b").to_string_lossy());
}

#[test]
fn decode_prefers_paths_without_zero_width_names() {
    let (_tmp, root) = temp_root();
    mkdirs(&root, &["p-foo/日本/bar", "p/foo/bar"]);
    assert_eq!(
        decode(&root, "p-foo-bar"),
        root.join("p/foo/bar").to_string_lossy()
    );
}

#[cfg(unix)]
#[test]
fn decode_probes_through_unlistable_parent() {
    use std::os::unix::fs::PermissionsExt;
    let (_tmp, root) = temp_root();
    let names = ["my_proj.v2", ".a-b", "_c", "-d", "e_"];
    for name in names {
        mkdirs(&root, &[format!("locked/{name}/.hidden").as_str()]);
    }
    let locked = root.join("locked");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o111)).unwrap();
    let got: Vec<String> = names
        .iter()
        .map(|name| {
            decode(
                &root,
                &format!("locked-{}-hidden", encode_cursor_component(name)),
            )
        })
        .collect();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    let want: Vec<String> = names
        .iter()
        .map(|name| {
            root.join(format!("locked/{name}/.hidden"))
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(got, want);
}

#[test]
fn decode_handles_deep_paths() {
    let (_tmp, root) = temp_root();
    let rel = vec!["a"; 300].join("/");
    mkdirs(&root, &[rel.as_str()]);
    assert_eq!(
        decode(&root, &vec!["a"; 300].join("-")),
        root.join(&rel).to_string_lossy()
    );
}

#[cfg(unix)]
#[test]
fn decode_does_not_re_explore_symlink_cycles() {
    let (_tmp, root) = temp_root();
    mkdirs(&root, &["P"]);
    // `a` and `a_` both encode to `a` and lead back to `P`.
    std::os::unix::fs::symlink(root.join("P"), root.join("P/a")).unwrap();
    std::os::unix::fs::symlink(root.join("P"), root.join("P/a_")).unwrap();
    let started = std::time::Instant::now();
    let got = decode(&root, &format!("P-{}missing", "a-".repeat(24)));
    assert!(got.ends_with("missing"), "{got}");
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
}

#[cfg(unix)]
#[test]
fn decode_reenters_states_cut_short_by_the_depth_limit() {
    let (_tmp, root) = temp_root();
    mkdirs(&root, &["p/x/日本/leaf"]);
    let mut chain = root.join("p-x");
    std::fs::create_dir(&chain).unwrap();
    for _ in 0..MAX_ZERO_WIDTH_DEPTH - 2 {
        chain.push("_");
        std::fs::create_dir(&chain).unwrap();
    }
    std::os::unix::fs::symlink(root.join("p/x"), chain.join("_")).unwrap();
    assert_eq!(
        decode(&root, "p-x-leaf"),
        root.join("p/x/日本/leaf").to_string_lossy()
    );
}

#[cfg(unix)]
#[test]
fn decode_follows_long_symlink_chains() {
    let (_tmp, root) = temp_root();
    mkdirs(&root, &["P/leaf"]);
    // `a_` points back to `P`; `a` points to `a_`. Following either many
    // times would exceed the kernel's symlink limit on an unresolved path.
    std::os::unix::fs::symlink(".", root.join("P/a_")).unwrap();
    std::os::unix::fs::symlink("a_", root.join("P/a")).unwrap();
    assert_eq!(
        decode(&root, &format!("P-{}leaf", "a-".repeat(45))),
        root.join("P/leaf").to_string_lossy()
    );
}
