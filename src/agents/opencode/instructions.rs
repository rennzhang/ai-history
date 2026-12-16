use super::{MemoryKind, MemorySource, Path, PathBuf};

/// opencode's config directory: `$XDG_CONFIG_HOME/opencode` or
/// `~/.config/opencode`.
pub(super) fn opencode_config_dir(home: &Path) -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(".config"))
        .join("opencode")
}

/// Files listed in the `instructions` array of `opencode.json` /
/// `opencode.jsonc` in `dir`. Entries may be globs; relative ones resolve
/// against `dir`, `~/` against the home directory. URLs are skipped. A
/// project's configuration comes with the repository, so for it (`external`
/// false) an absolute, `~/` or `..` entry is taken only as a literal path,
/// not a glob; `ai-history memory` then reads it only if it resolves inside the
/// project (or to a global memory file), and a glob cannot make it walk the
/// rest of the file system.
pub(super) fn configured_instructions(
    dir: &Path,
    home: &Path,
    external: bool,
) -> Vec<MemorySource> {
    let mut sources = Vec::new();
    for name in ["opencode.json", "opencode.jsonc"] {
        let Some(content) = crate::memory::read_instruction_config(&dir.join(name), home, external)
        else {
            continue;
        };
        let Ok(config) = serde_json::from_str::<serde_json::Value>(&strip_jsonc(&content)) else {
            continue;
        };
        let entries = config
            .get("instructions")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str());
        for entry in entries {
            if entry.is_empty() || entry.contains("://") {
                continue;
            }
            if !external
                && (entry.starts_with("~/")
                    || Path::new(entry).is_absolute()
                    || entry.split('/').any(|c| c == ".."))
                && entry.contains(['*', '?', '['])
            {
                continue;
            }
            let source = if let Some(rest) = entry.strip_prefix("~/") {
                MemorySource::new(home, rest, MemoryKind::Instruction)
            } else if Path::new(entry).is_absolute() {
                MemorySource::new(Path::new(""), entry, MemoryKind::Instruction)
            } else {
                MemorySource::new(dir, entry, MemoryKind::Instruction)
            };
            sources.push(source);
        }
    }
    sources
}

/// Remove `//` and `/* */` comments and trailing commas from JSONC so it
/// parses as JSON. String contents are left untouched.
fn strip_jsonc(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut chars = src.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            if c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                out.push(c);
            }
            '/' if chars.peek() == Some(&'/') => {
                for n in chars.by_ref() {
                    if n == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut prev = '\0';
                for n in chars.by_ref() {
                    if prev == '*' && n == '/' {
                        break;
                    }
                    prev = n;
                }
            }
            _ => out.push(c),
        }
    }
    // Trailing commas: a comma followed only by whitespace before `}` / `]`.
    let mut cleaned = String::with_capacity(out.len());
    let bytes: Vec<char> = out.chars().collect();
    let mut in_string = false;
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if in_string {
            cleaned.push(c);
            if c == '\\' && i + 1 < bytes.len() {
                cleaned.push(bytes[i + 1]);
                i += 2;
                continue;
            }
            if c == '"' {
                in_string = false;
            }
        } else if c == '"' {
            in_string = true;
            cleaned.push(c);
        } else if c == ',' {
            let next = bytes[i + 1..].iter().find(|n| !n.is_whitespace());
            if !matches!(next, Some('}') | Some(']')) {
                cleaned.push(c);
            }
        } else {
            cleaned.push(c);
        }
        i += 1;
    }
    cleaned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_jsonc_removes_comments_and_trailing_commas() {
        let src = "{\n  // line\n  \"a\": \"x//y /* z */\", /* block */\n  \"b\": [1, 2,],\n}\n";
        let v: serde_json::Value = serde_json::from_str(&strip_jsonc(src)).unwrap();
        assert_eq!(v["a"], "x//y /* z */");
        assert_eq!(v["b"], serde_json::json!([1, 2]));
    }

    #[test]
    fn configured_instructions_resolve_relative_home_and_absolute() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(
            dir.join("opencode.json"),
            r#"{"instructions":["docs/*.md","~/g.md","/abs/x.md","https://e.com/r.md","../up.md","a/../../b.md","/etc/**/*.md","~/*.md","../*/x.md"]}"#,
        )
        .unwrap();
        let home = Path::new("/home/u");
        let patterns = |external| -> Vec<String> {
            configured_instructions(dir, home, external)
                .iter()
                .map(MemorySource::pattern)
                .collect()
        };
        let literal = vec![
            format!("{}/docs/*.md", dir.display()),
            "/home/u/g.md".to_string(),
            "/abs/x.md".to_string(),
            format!("{}/../up.md", dir.display()),
            format!("{}/a/../../b.md", dir.display()),
        ];
        // The user's own (global) configuration may point anywhere.
        let mut global = literal.clone();
        global.extend([
            "/etc/**/*.md".to_string(),
            "/home/u/*.md".to_string(),
            format!("{}/../*/x.md", dir.display()),
        ]);
        assert_eq!(patterns(true), global);
        // A project's configuration has no globs outside the project; its
        // literal paths are checked against the project when read.
        assert_eq!(patterns(false), literal);
    }
}
