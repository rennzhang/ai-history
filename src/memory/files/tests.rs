use super::*;

#[test]
fn only_a_real_git_directory_makes_a_repository() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir_all(dir.join("empty/.git")).unwrap();
    assert!(!is_repository(&dir.join("empty")));
    fs::create_dir_all(dir.join("repo/.git")).unwrap();
    fs::write(dir.join("repo/.git/HEAD"), "ref: refs/heads/main\n").unwrap();
    assert!(is_repository(&dir.join("repo")));
    fs::create_dir_all(dir.join("worktree")).unwrap();
    fs::write(dir.join("worktree/.git"), "gitdir: /x\n").unwrap();
    assert!(is_repository(&dir.join("worktree")));
    // A directory under an empty `.git` is not part of that "repository".
    fs::create_dir_all(dir.join("empty/sub")).unwrap();
    let sub = dir.join("empty/sub");
    assert_eq!(current_project_dirs(&sub.to_string_lossy()), [sub]);
}

#[cfg(unix)]
#[test]
fn walk_limits_every_pattern_to_the_boundary() {
    let tmp = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let repo = base.join("repo");
    let outside = base.join("outside");
    fs::create_dir_all(outside.join("d")).unwrap();
    fs::write(outside.join("d/x.md"), "x").unwrap();
    fs::create_dir_all(repo.join("in")).unwrap();
    fs::write(repo.join("in/y.md"), "y").unwrap();
    std::os::unix::fs::symlink(&outside, repo.join("link")).unwrap();
    let pattern = |rest: &str| format!("{}/{rest}", glob::Pattern::escape(&repo.to_string_lossy()));
    // A global file right under `base` (like `~/CLAUDE.md`) lets the
    // walk reach `base`, not the rest of it.
    fs::write(base.join("CLAUDE.md"), "g").unwrap();
    let walk = Walk {
        under: vec![repo.clone()],
        toward: &HashSet::from([base.clone()]),
    };
    assert!(walk.allows(&base));
    assert!(!walk.allows(&outside));
    assert!(!walk.allows(&outside.join("d")));
    for p in ["link/*/*.md", "link/**/*.md", "*/*/*.md"] {
        let found = glob_files(&pattern(p), Some(&walk));
        assert!(
            found.iter().all(|f| !f.starts_with(repo.join("link"))),
            "{p}: {found:?}"
        );
    }
    assert_eq!(
        glob_files(&pattern("*/*.md"), Some(&walk)),
        [repo.join("in/y.md")]
    );
    // Without a boundary the link is followed as before.
    assert_eq!(glob_files(&pattern("link/*/*.md"), None).len(), 1);
}

#[test]
fn escaped_prefix_is_literal() {
    let pattern = format!("{}/rules/**/*.md", glob::Pattern::escape("/tmp/a[b]*c?/d"));
    let wildcard = first_wildcard(&pattern);
    assert_eq!(&pattern[wildcard..], "**/*.md");
    let dir = &pattern[..pattern[..wildcard].rfind('/').unwrap()];
    assert_eq!(unescape_glob(dir), "/tmp/a[b]*c?/d/rules");
}

#[cfg(unix)]
#[test]
fn recursive_glob_walks_a_directory_reached_through_another_path() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    fs::create_dir_all(base.join("actual/rules")).unwrap();
    fs::write(base.join("actual/rules/r.md"), "x").unwrap();
    // `alias` sorts first and resolves to the same directory, but only
    // the `actual/rules` path matches the pattern.
    std::os::unix::fs::symlink(base.join("actual/rules"), base.join("alias")).unwrap();
    let pattern = format!(
        "{}/**/rules/*.md",
        glob::Pattern::escape(&base.to_string_lossy())
    );
    let found = glob_files(&pattern, None);
    assert!(found.contains(&base.join("actual/rules/r.md")), "{found:?}");
}

#[test]
fn recursive_glob_matches_nested_files_only_under_the_pattern() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().join("we[ird]*");
    fs::create_dir_all(base.join("rules/a/b")).unwrap();
    fs::write(base.join("rules/top.md"), "x").unwrap();
    fs::write(base.join("rules/a/b/deep.md"), "x").unwrap();
    fs::write(base.join("rules/a/skip.txt"), "x").unwrap();
    fs::write(base.join("other.md"), "x").unwrap();
    let pattern = format!(
        "{}/rules/**/*.md",
        glob::Pattern::escape(&base.to_string_lossy())
    );
    let mut found: Vec<String> = glob_files(&pattern, None)
        .iter()
        .map(|p| p.strip_prefix(&base).unwrap().to_string_lossy().to_string())
        .collect();
    found.sort();
    assert_eq!(found, vec!["rules/a/b/deep.md", "rules/top.md"]);
}
