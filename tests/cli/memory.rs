use super::*;

#[cfg(unix)]
#[test]
fn memory_matches_underscore_cwd_dedups_and_lists_shared_agents_md() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let project = home.join("work/my_app");
    fs::create_dir_all(&project).unwrap();
    fs::write(project.join("AGENTS.md"), "shared rules\n").unwrap();
    // Another path to the same project, even with a different basename, must
    // match through its session's cwd and not list the project twice.
    let link = home.join("alias_app");
    std::os::unix::fs::symlink(&project, &link).unwrap();

    let claude = home.join(".claude");
    let encode = |p: &Path| {
        p.to_string_lossy()
            .replace(|c: char| !c.is_ascii_alphanumeric(), "-")
    };
    let encoded_dir = claude.join("projects").join(encode(&project));
    let link_dir = claude.join("projects").join(encode(&link));
    for (dir, cwd) in [(&encoded_dir, &project), (&link_dir, &link)] {
        fs::create_dir_all(dir.join("memory")).unwrap();
        fs::write(
            dir.join("s.jsonl"),
            format!(
                "{{\"type\":\"user\",\"cwd\":\"{}\",\"message\":{{\"role\":\"user\",\"content\":\"hi\"}}}}\n",
                cwd.display()
            ),
        )
        .unwrap();
    }
    fs::write(
        encoded_dir.join("memory/note.md"),
        "---\nname: \"note\"\ndescription: \"quoted desc\"\ntype: feedback\n---\nbody\n",
    )
    .unwrap();
    fs::write(
        link_dir.join("memory/other.md"),
        "---\nname: other\ndescription: 'it''s'\ntype: project\n---\nbody\n",
    )
    .unwrap();

    let run = |args: &[&str]| {
        let assert = ai_history()
            .current_dir(&project)
            .env("HOME", &home)
            .env("CLAUDE_CONFIG_DIR", &claude)
            .env("CODEX_HOME", "/nonexistent")
            .env("GEMINI_CLI_HOME", "/nonexistent")
            .env("COPILOT_HOME", "/nonexistent")
            .env("CURSOR_CONFIG_DIR", "/nonexistent")
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .args(args)
            .write_stdin("")
            .assert()
            .success();
        String::from_utf8(assert.get_output().stdout.clone()).unwrap()
    };

    let mut rows: Vec<String> = run(&["memory", "--tsv", "-o", "agent,project,name,description"])
        .lines()
        .map(String::from)
        .collect();
    rows.sort();
    assert_eq!(
        rows,
        vec![
            "claude\tmy_app\tnote\tquoted desc",
            "claude\tmy_app\tother\tit's",
            "shared\tmy_app\tAGENTS.md\t",
        ]
    );

    let all = run(&["memory", "-a", "--tsv", "-o", "agent,name"]);
    assert_eq!(all.matches("AGENTS.md").count(), 1, "{all}");

    assert_eq!(
        run(&["memory", "--agent", "codex", "--tsv", "-o", "agent,name"]),
        "shared\tAGENTS.md\n"
    );
}

#[cfg(unix)]
#[test]
fn memory_keeps_project_attribution_for_symlinked_files() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let claude = home.join(".claude");
    fs::create_dir_all(&claude).unwrap();
    let a = home.join("work/project_a");
    let b = home.join("work/project_b");
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    // Project CLAUDE.md is a symlink to the global one.
    fs::write(claude.join("CLAUDE.md"), "global rules\n").unwrap();
    std::os::unix::fs::symlink(claude.join("CLAUDE.md"), a.join("CLAUDE.md")).unwrap();
    // Both projects link to a rule already discovered as global memory.
    let shared = claude.join("rules/shared.md");
    fs::create_dir_all(shared.parent().unwrap()).unwrap();
    fs::write(&shared, "shared rules\n").unwrap();
    std::os::unix::fs::symlink(&shared, a.join("AGENTS.md")).unwrap();
    std::os::unix::fs::symlink(&shared, b.join("AGENTS.md")).unwrap();
    // Sessions so that -a discovers both projects.
    for (i, p) in [&a, &b].into_iter().enumerate() {
        let dir = claude.join(format!("projects/p{i}"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("s.jsonl"),
            format!(
                "{{\"type\":\"user\",\"cwd\":\"{}\",\"message\":{{\"role\":\"user\",\"content\":\"hi\"}}}}\n",
                p.display()
            ),
        )
        .unwrap();
    }

    let rows = memory_rows(&home, &a, "agent,project,name", &[]);
    assert_eq!(
        rows,
        vec![
            "claude\t(global)\tshared.md",
            "claude\tproject_a\tCLAUDE.md",
            "shared\tproject_a\tAGENTS.md"
        ]
    );
    // Stable across runs: each project keeps its own AGENTS.md row.
    for _ in 0..5 {
        assert_eq!(
            memory_rows(&home, &a, "name", &["-a", "--project", "project_b"]),
            ["AGENTS.md"]
        );
    }
}

#[test]
fn memory_project_cwd_skips_sessions_without_cwd() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    // Long enough for Claude Code to truncate the encoded name and add a hash.
    let project = home.join(format!("work/{}/my_app", "d".repeat(220)));
    fs::create_dir_all(&project).unwrap();
    let claude = home.join(".claude");
    let encoded: String = project
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let dir = claude
        .join("projects")
        .join(format!("{}-1a2b3c", &encoded[..200]));
    fs::create_dir_all(dir.join("memory")).unwrap();
    fs::write(
        dir.join("old.jsonl"),
        format!(
            "{{\"type\":\"user\",\"cwd\":\"{}\",\"message\":{{\"role\":\"user\",\"content\":\"hi\"}}}}\n",
            project.display()
        ),
    )
    .unwrap();
    // A newer session without a cwd (e.g. still being written).
    fs::write(dir.join("new.jsonl"), "{\"type\":\"summary\"}\n").unwrap();
    let old = fs::File::open(dir.join("old.jsonl")).unwrap();
    old.set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000))
        .unwrap();
    fs::write(
        dir.join("memory/note.md"),
        "---\nname: note\ntype: feedback\n---\nbody\n",
    )
    .unwrap();

    ai_history()
        .current_dir(&project)
        .env("HOME", &home)
        .env("CLAUDE_CONFIG_DIR", &claude)
        .env("CODEX_HOME", "/nonexistent")
        .env("GEMINI_CLI_HOME", "/nonexistent")
        .env("COPILOT_HOME", "/nonexistent")
        .env("CURSOR_CONFIG_DIR", "/nonexistent")
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["memory", "--tsv", "-o", "project,name"])
        .write_stdin("")
        .assert()
        .success()
        .stdout("my_app\tnote\n");
}

fn populate_memory_sources(home: &Path) {
    let write = |rel: &str, content: &str| {
        let path = home.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    };
    // Global files
    write(".claude/CLAUDE.md", "claude global\n");
    write(
        ".claude/rules/style.md",
        "---\ndescription: house style\n---\nuse tabs\n",
    );
    write(
        ".claude/agent-memory/reviewer/notes.md",
        "---\nname: review-notes\n---\nnotes\n",
    );
    write(
        ".claude/skills/s1/SKILL.md",
        "---\nname: s1\ndescription: skill one\n---\nbody\n",
    );
    write(".codex/AGENTS.md", "codex global\n");
    write(".codex/memories/m1.md", "remember this\n");
    write(
        ".gemini/settings.json",
        r#"{"context":{"fileName":["AGENTS.md","CONTEXT.md"]}}"#,
    );
    write(".gemini/CONTEXT.md", "gemini context\n");
    write(".gemini/GEMINI.md", "not loaded with a custom fileName\n");
    write(".gemini/config/rules/r.md", "agy rule\n");
    write(".grok/AGENTS.md", "grok global\n");
    write(".grok/memory-v2/global/topics/g.md", "# G\nglobal topic\n");
    write(".grok/memory-v2/global/MEMORY.md", "# index\n");
    write(
        ".grok/memory-v2/workspaces/repo-0123abcd/topics/t.md",
        "# T\nworkspace topic\n",
    );
    write(
        ".grok/memory-v2/workspaces/other-89abcdef/topics/o.md",
        "# O\nother workspace\n",
    );
    write(".copilot/copilot-instructions.md", "copilot global\n");
    write(
        ".cursor/rules/u.mdc",
        "---\ndescription: user rule\n---\nx\n",
    );
    write(
        ".config/opencode/opencode.jsonc",
        "{\n  // comment\n  \"instructions\": [\"~/extra.md\",],\n}\n",
    );
    write("extra.md", "opencode extra\n");
    write(
        ".agents/skills/sk/SKILL.md",
        "---\nname: sk\n---\nshared skill\n",
    );
    // Project files at the repository root; the command runs in a subdirectory.
    write("repo/.git/HEAD", "ref: refs/heads/main\n");
    write("repo/CLAUDE.local.md", "local\n");
    write("repo/.claude/rules/x.md", "project rule\n");
    write("repo/.cursorrules", "cursor legacy\n");
    write("repo/.cursor/rules/p.mdc", "project cursor rule\n");
    write("repo/.github/copilot-instructions.md", "copilot project\n");
    write("repo/.agents/rules/a.md", "agy project rule\n");
    write("repo/AGENTS.override.md", "codex override\n");
    write("repo/AGENTS.md", "shared\n");
    write("repo/CONTEXT.md", "gemini project\n");
    write("repo/opencode.json", r#"{"instructions":["docs/*.md"]}"#);
    write("repo/docs/d.md", "opencode project doc\n");
    write("repo/.grok/rules/gr.md", "grok project rule\n");
    write(".grok/rules/gg.md", "grok global rule\n");
    write(".grok/memory/MEMORY.md", "- legacy note\n");
    write(".cursor/rules/team/nested.mdc", "nested user rule\n");
    // An intermediate directory between the repository root and the cwd.
    write("repo/pkg/AGENTS.md", "package rules\n");
}

#[test]
fn memory_lists_each_agents_instruction_rule_and_memory_files() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    populate_memory_sources(&home);
    let cwd = home.join("repo/pkg/sub");
    fs::create_dir_all(&cwd).unwrap();

    assert_eq!(
        memory_rows(&home, &cwd, "agent,project,type,name,description", &[]),
        vec![
            "agy\t(global)\trule\tr.md\t",
            "agy\trepo\trule\ta.md\t",
            "claude\t(global)\tinstruction\tCLAUDE.md\t",
            "claude\t(global)\tmemory\treview-notes\t",
            "claude\t(global)\trule\tstyle.md\thouse style",
            "claude\trepo\tinstruction\tCLAUDE.local.md\t",
            "claude\trepo\trule\tx.md\t",
            "codex\t(global)\tinstruction\tAGENTS.md\t",
            "codex\t(global)\tmemory\tm1\t",
            "codex\trepo\tinstruction\tAGENTS.override.md\t",
            "copilot\t(global)\tinstruction\tcopilot-instructions.md\t",
            "copilot\trepo\tinstruction\tcopilot-instructions.md\t",
            "cursor\t(global)\trule\tnested.mdc\t",
            "cursor\t(global)\trule\tu.mdc\tuser rule",
            "cursor\trepo\tinstruction\t.cursorrules\t",
            "cursor\trepo\trule\tp.mdc\t",
            "gemini\t(global)\tinstruction\tCONTEXT.md\t",
            "gemini\trepo\tinstruction\tCONTEXT.md\t",
            "grok\t(global)\tinstruction\tAGENTS.md\t",
            "grok\t(global)\tmemory\tMEMORY\t",
            "grok\t(global)\tmemory\tg\t",
            "grok\t(global)\trule\tgg.md\t",
            "grok\trepo\tmemory\tt\t",
            "grok\trepo\trule\tgr.md\t",
            "opencode\t(global)\tinstruction\textra.md\t",
            "opencode\trepo\tinstruction\td.md\t",
            "shared\tpkg\tinstruction\tAGENTS.md\t",
            "shared\trepo\tinstruction\tAGENTS.md\t",
        ]
    );

    assert_eq!(
        memory_rows(&home, &cwd, "agent,name,description", &["-t", "skill"]),
        vec!["claude\ts1\tskill one", "shared\tsk\t"]
    );
}

/// `ai-history memory` with only memory-related env vars cleared, run in `cwd`.
fn memory_cmd(home: &Path, cwd: &Path) -> Command {
    let mut cmd = ai_history();
    cmd.current_dir(cwd).env("HOME", home);
    for var in [
        "CLAUDE_CONFIG_DIR",
        "CODEX_HOME",
        "GEMINI_CLI_HOME",
        "COPILOT_HOME",
        "CURSOR_DATA_DIR",
        "GROK_HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
    ] {
        cmd.env_remove(var);
    }
    cmd
}

#[test]
fn memory_all_scans_repository_root_of_known_cwds() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let sub = home.join("repo/sub");
    fs::create_dir_all(&sub).unwrap();
    fs::create_dir_all(home.join("repo/.git")).unwrap();
    fs::write(home.join("repo/.git/HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(home.join("repo/AGENTS.md"), "root rules\n").unwrap();
    // The only known session was started in the subdirectory.
    let project_dir = home.join(".claude/projects/-sub");
    fs::create_dir_all(&project_dir).unwrap();
    fs::write(
        project_dir.join("s.jsonl"),
        format!(
            "{{\"type\":\"user\",\"cwd\":\"{}\",\"message\":{{\"role\":\"user\",\"content\":\"hi\"}}}}\n",
            sub.display()
        ),
    )
    .unwrap();

    memory_cmd(&home, &home)
        .args(["memory", "-a", "--tsv", "-o", "agent,project,name"])
        .write_stdin("")
        .assert()
        .success()
        .stdout("shared\trepo\tAGENTS.md\n");
}

#[cfg(unix)]
#[test]
fn memory_keeps_global_files_global_through_a_home_alias() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    fs::create_dir_all(home.join(".claude")).unwrap();
    fs::write(home.join(".claude/CLAUDE.md"), "global\n").unwrap();
    let alias = home.join("alias");
    std::os::unix::fs::symlink(&home, &alias).unwrap();

    memory_cmd(&home, &home)
        .env("CLAUDE_CONFIG_DIR", alias.join(".claude"))
        .args(["memory", "--tsv", "-o", "agent,project,name"])
        .write_stdin("")
        .assert()
        .success()
        .stdout("claude\t(global)\tCLAUDE.md\n");
}

#[cfg(unix)]
#[test]
fn memory_recursive_patterns_survive_symlink_cycles() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let rules = home.join(".claude/rules");
    fs::create_dir_all(rules.join("nested")).unwrap();
    fs::write(rules.join("nested/r.md"), "rule\n").unwrap();
    std::os::unix::fs::symlink(".", rules.join("l1")).unwrap();
    std::os::unix::fs::symlink(".", rules.join("l2")).unwrap();
    std::os::unix::fs::symlink("..", rules.join("nested/up")).unwrap();

    memory_cmd(&home, &home)
        .timeout(std::time::Duration::from_secs(20))
        .args(["memory", "--tsv", "-o", "agent,type,name"])
        .write_stdin("")
        .assert()
        .success()
        .stdout("claude\trule\tr.md\n");
}

#[cfg(unix)]
#[test]
fn memory_symlinked_project_directory_keeps_project_attribution() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    fs::create_dir_all(home.join(".claude/rules")).unwrap();
    fs::write(home.join(".claude/rules/shared.md"), "shared rule\n").unwrap();
    let repo = home.join("repo");
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::create_dir_all(repo.join(".claude")).unwrap();
    std::os::unix::fs::symlink(home.join(".claude/rules"), repo.join(".claude/rules")).unwrap();

    let rows = memory_rows(&home, &repo, "agent,project,name", &[]);
    // The same file is listed once, attributed to the project (#35).
    assert_eq!(rows, vec!["claude\trepo\tshared.md"]);
}

#[cfg(unix)]
#[test]
fn memory_dot_components_do_not_bypass_cycle_protection() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let rules = home.join(".claude/rules");
    fs::create_dir_all(&rules).unwrap();
    fs::write(rules.join("r.md"), "rule\n").unwrap();
    std::os::unix::fs::symlink(".", rules.join("l1")).unwrap();
    std::os::unix::fs::symlink(".", rules.join("l2")).unwrap();

    memory_cmd(&home, &home)
        .env("CLAUDE_CONFIG_DIR", home.join(".").join(".claude"))
        .timeout(std::time::Duration::from_secs(20))
        .args(["memory", "--tsv", "-o", "agent,type,name"])
        .write_stdin("")
        .assert()
        .success()
        .stdout("claude\trule\tr.md\n");
}

fn write_file(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn memory_rows(home: &Path, cwd: &Path, fields: &str, extra: &[&str]) -> Vec<String> {
    let result = memory_cmd(home, cwd)
        .args(["memory", "--tsv", "-o", fields])
        .args(extra)
        .write_stdin("")
        .assert()
        .success();
    let mut rows: Vec<String> = String::from_utf8(result.get_output().stdout.clone())
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    rows.sort();
    rows
}

#[cfg(unix)]
#[test]
fn project_links_only_admit_local_documents_and_known_global_files() {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let repo = home.join("workspace/repo");
    let sub = repo.join("sub");
    write_file(&repo.join(".git/HEAD"), "ref: refs/heads/main\n");
    write_file(&repo.join("docs/guide.md"), "parent rules");
    write_file(&repo.join("GEMINI.md"), "local rules");
    write_file(&repo.join(".env"), "private local data");
    write_file(&home.join(".claude/unrelated.json"), "unrelated agent data");
    write_file(&home.join("outside/doc.md"), "outside project");
    write_file(
        &home.join("outside/skills/hidden/SKILL.md"),
        "outside skill",
    );
    write_file(&repo.join(".agents/skills/local/SKILL.md"), "local skill");
    fs::create_dir_all(&sub).unwrap();
    fs::create_dir_all(repo.join(".claude")).unwrap();
    symlink("../docs/guide.md", sub.join("AGENTS.md")).unwrap();
    symlink(".env", repo.join("CLAUDE.local.md")).unwrap();
    symlink(home.join("outside/doc.md"), repo.join("CLAUDE.md")).unwrap();
    symlink(
        home.join(".claude/unrelated.json"),
        repo.join(".claude/CLAUDE.md"),
    )
    .unwrap();
    symlink(home.join("outside/skills"), repo.join(".claude/skills")).unwrap();

    assert_eq!(
        memory_rows(&home, &sub, "body", &[]),
        ["local rules", "parent rules"]
    );
    assert_eq!(
        memory_rows(&home, &repo, "body", &["-t", "skill"]),
        ["local skill"]
    );
}

#[test]
fn opencode_project_instructions_cannot_expand_the_global_search_scope() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let repo = home.join("workspace/repo");
    let outside = home.join("outside/doc.md");
    write_file(&outside, "outside project");
    write_file(&repo.join("docs/rule.md"), "local instruction");
    write_file(&home.join("custom/global.md"), "global instruction");
    write_file(
        &home.join(".config/opencode/opencode.jsonc"),
        r#"{"instructions":["~/custom/*.md"]}"#,
    );
    let cfg = serde_json::json!({"instructions":[
        outside, "~/outside/doc.md", "../../outside/doc.md",
        "~/outside/*.md", "../../outside/**/*.md", "docs/*.md"
    ]});
    write_file(&repo.join("opencode.json"), &cfg.to_string());
    assert_eq!(
        memory_rows(&home, &repo, "body", &["--agent", "opencode"]),
        ["global instruction", "local instruction"]
    );
}

#[cfg(unix)]
#[test]
fn nested_global_links_keep_rule_and_skill_attribution_without_duplicates() {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let repo = home.join("project");
    let rules = home.join("dotfiles/rules");
    write_file(&rules.join("style.md"), "style rules");
    write_file(&home.join("library/linked.md"), "linked rule");
    write_file(&home.join("dotfiles/other.md"), "other rule");
    fs::create_dir_all(rules.join("nested")).unwrap();
    symlink(home.join("library"), rules.join("dir")).unwrap();
    symlink(
        home.join("dotfiles/other.md"),
        rules.join("nested/alias.md"),
    )
    .unwrap();
    fs::create_dir_all(home.join(".claude")).unwrap();
    symlink(&rules, home.join(".claude/rules")).unwrap();
    fs::create_dir_all(repo.join(".claude")).unwrap();
    symlink(home.join(".claude/rules"), repo.join(".claude/rules")).unwrap();
    write_file(&home.join("shared/skills/helper/SKILL.md"), "global skill");
    fs::create_dir_all(home.join(".agents")).unwrap();
    symlink(home.join("shared/skills"), home.join(".agents/skills")).unwrap();
    fs::create_dir_all(repo.join(".agents")).unwrap();
    symlink(home.join(".agents/skills"), repo.join(".agents/skills")).unwrap();

    assert_eq!(
        memory_rows(&home, &repo, "project,name", &[]),
        [
            "project\talias.md",
            "project\tlinked.md",
            "project\tstyle.md"
        ]
    );
    assert_eq!(
        memory_rows(
            &home,
            &repo,
            "project,body",
            &["-t", "skill", "-q", "global skill"]
        ),
        ["project\tglobal skill"]
    );
}

#[cfg(unix)]
#[test]
fn global_search_still_finds_sessions_in_other_projects() {
    use serde_json::json;

    let tmp = TempDir::new().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let alpha = home.join("alpha");
    let beta = home.join("beta");
    for (id, repo) in [("alpha", &alpha), ("beta", &beta)] {
        let header = json!({"type":"session_meta","payload":{"id":id,"cwd":repo}});
        let msg = json!({"type":"response_item","payload":{
            "role":"user","content":[{"type":"input_text","text":"findsession"}]
        }});
        write_file(
            &home.join(format!(
                ".codex/sessions/rollout-2026-01-01T00-00-00-{id}.jsonl"
            )),
            &format!("{header}\n{msg}\n"),
        );
        write_file(&repo.join("CLAUDE.md"), &format!("{id} rules"));
    }
    write_file(&home.join("extra.md"), "outside instruction");
    std::os::unix::fs::symlink(home.join("extra.md"), beta.join("AGENTS.md")).unwrap();
    let result = memory_cmd(&home, &alpha)
        .args(["search", "-a", "--agent", "codex", "--json", "findsession"])
        .assert()
        .success();
    let mut ids: Vec<String> = result
        .get_output()
        .stdout
        .split(|&b| b == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| {
            let hit = serde_json::from_slice::<serde_json::Value>(line).unwrap();
            hit["id"].as_str().unwrap().to_owned()
        })
        .collect();
    ids.sort();
    assert_eq!(ids, ["alpha", "beta"]);
    assert_eq!(
        memory_rows(&home, &alpha, "body", &["-a"]),
        ["alpha rules", "beta rules"]
    );
}

#[test]
fn oversized_memory_keeps_the_complete_utf8_prefix_only() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let repo = home.join("project");
    // The byte cap falls inside this three-byte character, right after a
    // complete line. Preserve both earlier matches and omit the later one.
    let prefix = "marker-start\n";
    let last_line = "\nmarker-end\n";
    let padding = (8 << 20) - prefix.len() - last_line.len() - 1;
    let body = format!(
        "{prefix}{}{last_line}字\nmarker-after\n",
        "x".repeat(padding)
    );
    write_file(&repo.join("AGENTS.md"), &body);
    assert_eq!(
        memory_rows(&home, &repo, "matched", &["-q", "marker-"]),
        ["marker-start | marker-end"]
    );
}

#[cfg(unix)]
#[test]
fn project_opencode_configuration_must_itself_be_in_the_repository() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let repo = home.join("project");
    write_file(&repo.join("local.md"), "local document");
    write_file(&repo.join("AGENTS.md"), "local rules");
    let external = home.join("other/config.json");
    write_file(&external, r#"{"instructions":["local.md"]}"#);
    std::os::unix::fs::symlink(external, repo.join("opencode.json")).unwrap();
    assert_eq!(memory_rows(&home, &repo, "body", &[]), ["local rules"]);

    write_file(
        &repo.join("config/team.json"),
        r#"{"instructions":["local.md"]}"#,
    );
    std::os::unix::fs::symlink("config/team.json", repo.join("opencode.jsonc")).unwrap();
    assert_eq!(
        memory_rows(&home, &repo, "body", &[]),
        ["local document", "local rules"]
    );
}
