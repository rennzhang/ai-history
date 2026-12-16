use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::agents::common::canonical_home;
use crate::cli::{
    Field, FilterArgs, GetArgs, InteractiveArgs, ListArgs, MemoryArgs, MemoryField,
    MemoryResolvedArgs, ProjectField, ProjectsArgs, ProjectsResolvedArgs, ResumeArgs, SortOrder,
};
use crate::memory;
use crate::output::{self, compute_column_widths, format_columns, sanitize_for_display};
use crate::pipeline;
use crate::projects;
use crate::remote;
use crate::resolver::{self, shell_quote};

const PREVIEW_SELECTORS: &[&str] = &["fzf", "sk"];

/// Print selected session fields as TSV. Delegates to
/// `get::emit_session_meta_tsv` so the post-selection output stays
/// byte-identical to `ai-history get -o ...` (no truncation, query/search-mode
/// threading, running/pid enrichment, TSV escaping). Validates `-q` early
/// when `matched` is requested so a malformed regex surfaces an error
/// instead of silently producing an empty `matched` column — matches the
/// non-interactive `get.rs::run` behaviour.
fn print_session_fields(
    path: &str,
    fields: &[Field],
    query: &str,
    search_mode: crate::cli::SearchMode,
) -> Result<(), String> {
    if !query.is_empty() && fields.contains(&Field::Matched) {
        match search_mode {
            crate::cli::SearchMode::Raw => regex::bytes::Regex::new(&format!("(?iu){}", query))
                .map(drop)
                .map_err(|e| format!("Invalid regex '{}': {}", query, e))?,
            crate::cli::SearchMode::Text | crate::cli::SearchMode::Prompt => {
                regex::Regex::new(&format!("(?i){}", query))
                    .map(drop)
                    .map_err(|e| format!("Invalid regex '{}': {}", query, e))?
            }
        }
    }
    let pb = std::path::PathBuf::from(path);
    let home = canonical_home();
    crate::get::emit_session_meta_tsv(&pb, &home, fields, query, search_mode)
}

/// Reverse shell_quote: strip surrounding single quotes and unescape.
fn strip_shell_quote(s: &str) -> String {
    if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        s[1..s.len() - 1].replace("'\"'\"'", "'")
    } else {
        s.to_string()
    }
}

fn resolve_selector(ia: &InteractiveArgs) -> String {
    ia.selector
        .clone()
        .or_else(|| {
            std::env::var("AI_HISTORY_SELECTOR")
                .ok()
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "fzf".to_string())
}

fn use_preview(ia: &InteractiveArgs, selector: &str) -> bool {
    let selector_bin = selector.rsplit('/').next().unwrap_or(selector);
    !ia.no_preview && PREVIEW_SELECTORS.contains(&selector_bin)
}

/// Wrap `body` in a `sh -c` command that first loads the selected row's key
/// column (field 1) into `$p`; `body` then refers to the path as `"$p"`.
///
/// We deliberately use the quoted `{1}` placeholder rather than fzf's raw
/// `{r1}`: raw placeholders only exist since fzf 0.61, and older fzf (e.g.
/// 0.44 shipped by Debian/Ubuntu) as well as `sk` pass `{r1}` through
/// literally. `{1}` hands us the key as a literal string. When the key column
/// is shell-quoted (`shell_quote`, session paths), `shell_quoted_key` makes
/// `eval` perform exactly the one level of shell unquoting that `p={r1}` used
/// to, so IDs with spaces, quotes or `$` survive. Raw keys (project cwds) are
/// used as-is.
///
/// In LTSV mode the key is `<prefix>:<escape_tsv_lossless value>`: strip the
/// label and let `printf '%b'` decode the escapes (`\\` / `\t` / `\n` / `\r`)
/// so the preview receives the actual path even for Windows-style cwds
/// (`C:\...`) or paths with embedded tabs/newlines. The trailing `x` guards
/// against `$(...)` stripping trailing newlines from the decoded path.
///
/// fzf runs preview/transform commands with `$SHELL`, which may not be POSIX
/// (e.g. fish). The script is therefore passed as a single-quoted argument to
/// `sh -c`, a form every common shell parses the same way, with `{1}` as `$1`.
fn preview_sh(shell_quoted_key: bool, ltsv: bool, path_prefix: &str, body: &str) -> String {
    let mut script = "p=$1; ".to_string();
    if shell_quoted_key {
        script.push_str("eval \"p=$p\"; ");
    }
    if ltsv {
        script.push_str(&format!(
            "p=${{p#{}:}}; p=$(printf '%bx' \"$p\"); p=${{p%x}}; ",
            path_prefix
        ));
    }
    script.push_str(body);
    format!("sh -c {} sh {{1}}", shell_quote(&script))
}

/// Detect the fzf version so the preview-search binds can be gated on the
/// features they need (see `push_preview_search_binds`).
///
/// Stock fzf prints `MAJOR.MINOR.PATCH (build info)` to stdout, but
/// distro/packaged builds may prepend `fzf ` or include other prefixes.
/// Scan the entire output for the first `MAJOR.MINOR` numeric substring
/// rather than relying on the first whitespace token, so we don't silently
/// disable the feature on supported fzf with non-standard version banners.
fn fzf_version(selector: &str) -> Option<(u32, u32)> {
    let output = std::process::Command::new(selector)
        .arg("--version")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    static VERSION_RE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"(\d+)\.(\d+)").unwrap());
    let caps = VERSION_RE.captures(&stdout)?;
    Some((caps[1].parse().unwrap_or(0), caps[2].parse().unwrap_or(0)))
}

/// Build LTSV-format input for selector (legacy mode). The hidden key
/// (column 1) is round-tripped through `unescape_tsv` after fzf selection,
/// so it gets the **lossless** encoder; visible display values are never
/// decoded again, so they get the **simple** encoder so backslashes appear
/// verbatim in the picker (a project field like `C:\Users\foo` shows
/// without doubled backslashes).
fn build_ltsv_input<KeyEsc, ValEsc>(
    key_label: &str,
    keys: &[String],
    rows: &[Vec<String>],
    field_names: &[String],
    key_escape: KeyEsc,
    val_escape: ValEsc,
) -> String
where
    KeyEsc: Fn(&str) -> String,
    ValEsc: Fn(&str) -> String,
{
    let mut input = String::new();
    for (i, key) in keys.iter().enumerate() {
        input.push_str(&format!("{}:{}", key_label, key_escape(key)));
        for (j, val) in rows[i].iter().enumerate() {
            input.push('\t');
            input.push_str(&format!("{}:{}", field_names[j], val_escape(val)));
        }
        input.push('\n');
    }
    input
}

mod sessions;
pub use sessions::{run_get, run_list, run_resume};

fn project_input(
    records: &[std::collections::BTreeMap<ProjectField, String>],
    resolved: &ProjectsResolvedArgs,
    ltsv: bool,
) -> (String, String) {
    let display_tail: Vec<ProjectField> = resolved
        .fields
        .iter()
        .copied()
        .filter(|f| *f != ProjectField::Cwd)
        .collect();

    let keys: Vec<String> = records
        .iter()
        .map(|r| {
            r.get(&ProjectField::Cwd)
                .map(|s| s.as_str())
                .unwrap_or("")
                .to_string()
        })
        .collect();
    let rows: Vec<Vec<String>> = records
        .iter()
        .map(|r| {
            display_tail
                .iter()
                .map(|pf| sanitize_for_display(r.get(pf).map(|s| s.as_str()).unwrap_or("")))
                .collect()
        })
        .collect();

    let (input, with_nth) = if ltsv {
        let field_names: Vec<String> = display_tail.iter().map(|f| f.name().to_string()).collect();
        // The hidden `cwd:` key is round-tripped through `unescape_tsv`
        // after selection, so use the lossless encoder. Display values are
        // never decoded; encode them with the simple `escape_tsv` so
        // backslashes appear verbatim in the picker.
        let inp = build_ltsv_input(
            "cwd",
            &keys,
            &rows,
            &field_names,
            output::escape_tsv_lossless,
            output::escape_tsv,
        );
        let count = display_tail.len();
        let wn = if count == 0 {
            "--with-nth=1".to_string()
        } else {
            format!("--with-nth=2..{}", count + 1)
        };
        (inp, wn)
    } else {
        let widths = compute_column_widths(&rows);
        let colors: Vec<&str> = display_tail
            .iter()
            .map(|f| output::project_field_color(f))
            .collect();
        let mut inp = String::new();
        for (i, key) in keys.iter().enumerate() {
            inp.push_str(key);
            inp.push('\t');
            inp.push_str(&format_columns(&rows[i], &widths, &colors));
            inp.push('\n');
        }
        (inp, "--with-nth=2..".to_string())
    };

    (input, with_nth)
}
pub fn run_projects(
    args: &ProjectsArgs,
    ia: &InteractiveArgs,
    filter: &FilterArgs,
) -> Result<(), String> {
    let ltsv = args.ltsv();
    let selector = resolve_selector(ia);
    let preview = use_preview(ia, &selector);

    let resolved = ProjectsResolvedArgs::from_interactive(args)?;

    // Remote projects not supported in interactive mode (cwd is not a local path)
    if !filter.remote.is_empty() {
        eprintln!(
            "Warning: --remote is ignored in interactive project mode (use non-interactive listing)"
        );
    }

    let records = projects::build_project_records(&resolved, filter)?;

    let (input, with_nth) = project_input(&records, &resolved, ltsv);
    let mut selector_args: Vec<String> = vec![
        "--ansi".to_string(),
        "--no-sort".to_string(),
        "--delimiter=\t".to_string(),
        with_nth,
    ];

    if preview {
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("ai-history"));
        let exe_quoted = shell_quote(&exe.to_string_lossy());
        if ltsv {
            // In LTSV mode, {1} is "cwd:<escaped path>" — strip and decode via sh
            selector_args.push(format!(
                "--preview={}",
                preview_sh(
                    false,
                    true,
                    "cwd",
                    &format!(
                        "{} list -d \"$p\" -o agent,modified_at,title --color",
                        exe_quoted
                    )
                )
            ));
        } else {
            selector_args.push(format!(
                "--preview={} list -d {{1}} -o agent,modified_at,title --color",
                exe_quoted
            ));
        }
        selector_args.push("--preview-window=right:60%:wrap".to_string());
    }

    let selected = match run_selector(&selector, &selector_args, &input)? {
        Some(s) => s,
        None => return Ok(()),
    };

    let first = selected.split('\t').next().unwrap_or("");
    let cwd_raw = first.strip_prefix("cwd:").unwrap_or(first);
    // Symmetric to escape_tsv applied when building the LTSV input.
    let cwd = if ltsv {
        output::unescape_tsv(cwd_raw)
    } else {
        cwd_raw.to_string()
    };
    if cwd.is_empty() {
        return Ok(());
    }

    println!("{}", cwd);
    Ok(())
}

/// Push fzf --bind args for live preview highlight + ctrl-s toggle.
///
/// The preview command always passes `--highlight=$FZF_QUERY` to `ai-history get`,
/// so whatever the user has typed is highlighted in the preview pane.
/// `ai-history get` ignores --highlight when the pattern is empty.
///
/// On every query change we `refresh-preview` (so the highlight tracks the
/// current query even when the candidate doesn't change) and scroll the
/// preview to the first match.
///
/// ctrl-s toggles fzf's candidate-list filtering on/off via
/// `disable-search`/`enable-search`. Off lets the user keep typing to refine
/// highlight/scroll without the candidate list collapsing under them. The
/// state is read back via the `$FZF_INPUT_STATE` env var fzf exports.
fn push_preview_search_binds(
    selector_args: &mut Vec<String>,
    exe_quoted: &str,
    ltsv: bool,
    path_prefix: &str,
    selector: &str,
) {
    let selector_bin = selector.rsplit('/').next().unwrap_or(selector);
    if selector_bin != "fzf" {
        return;
    }
    // ctrl-s toggle reads $FZF_INPUT_STATE which was added in fzf 0.62.
    // On older fzf the variable is always unset, so the toggle would get
    // stuck always taking the "enabled" branch and could not flip state
    // back. Silently skip these binds so interactive mode still opens
    // cleanly without a half-broken toggle.
    let Some(version) = fzf_version(selector) else {
        return;
    };
    if version < (0, 62) {
        return;
    }
    // Always highlight $FZF_QUERY in the preview. Empty query → ai-history get
    // ignores --highlight, so this is safe at startup too.
    if let Some(pos) = selector_args
        .iter()
        .position(|a| a.starts_with("--preview="))
    {
        selector_args[pos] = format!(
            "--preview={}",
            preview_sh(
                true,
                ltsv,
                path_prefix,
                &format!(
                    "{} get --color --highlight=\"$FZF_QUERY\" \"$p\"",
                    exe_quoted
                )
            )
        );
    }

    // Empty $FZF_QUERY is short-circuited to N=0: `grep -F ""` matches every
    // line, which would scroll to line 1 instead of resetting to the top
    // when the user clears the query.
    let scroll_transform = preview_sh(
        true,
        ltsv,
        path_prefix,
        &format!(
            "if [ -z \"$FZF_QUERY\" ]; then N=0; else N=`{} get \"$p\" | grep -Fni -m1 -- \"$FZF_QUERY\" | cut -d: -f1`; test -n \"$N\" || N=0; fi; echo \"change-preview-window(+$N)\"",
            exe_quoted
        ),
    );
    // change: re-render preview (so highlight follows the query even when
    // the top candidate doesn't change) and scroll to the first match.
    // bg-transform runs the offset calculation in the background so typing
    // stays responsive even when `ai-history get | grep` is slow on large
    // transcripts, but it only exists since fzf 0.63 — on 0.62 fall back
    // to the synchronous transform (older fzf rejects unknown actions and
    // exits with status 2 instead of opening at all).
    let transform_action = if version >= (0, 63) {
        "bg-transform"
    } else {
        "transform"
    };
    selector_args.push(format!(
        "--bind=change:refresh-preview+{}({})",
        transform_action, scroll_transform
    ));

    // ctrl-s toggles candidate-list filtering. Off = user can keep typing
    // to refine the preview highlight/scroll without the list collapsing.
    // While filtering is off we append a yellow marker line to the
    // existing `$FZF_HEADER`; on re-enable we strip our marker line
    // (matched literally with `grep -Fv`) so any user-configured header
    // (e.g. via `FZF_DEFAULT_OPTS=--header=...`) is preserved instead of
    // being clobbered by `change-header`.
    selector_args.push(
        "--bind=ctrl-s:transform~if [ \"$FZF_INPUT_STATE\" = disabled ]; then echo 'enable-search+change-preview-window(+0)+transform-header(printf %s \"$FZF_HEADER\" | grep -Fv \"search off — ctrl-s to filter\")'; else echo 'disable-search+transform-header(if [ -n \"$FZF_HEADER\" ]; then printf %s\\n \"$FZF_HEADER\"; fi; printf \"\\033[33m[search off — ctrl-s to filter]\\033[0m\")'; fi~".to_string()
    );
}

/// Run the selector (fzf/sk/etc) with the given args and input, return selected line.
pub fn run_memory(
    args: &MemoryArgs,
    ia: &InteractiveArgs,
    filter: &FilterArgs,
) -> Result<(), String> {
    let selector = resolve_selector(ia);
    let preview = use_preview(ia, &selector);

    // Build resolved args with Path always included for key
    let resolved = MemoryResolvedArgs::from_args_interactive(args)?;

    // Remote memory not supported in interactive mode (path is not a local file)
    if !filter.remote.is_empty() {
        eprintln!(
            "Warning: --remote is ignored in interactive memory mode (use non-interactive listing)"
        );
    }

    let records = memory::build_memory_records(&resolved, filter)?;

    // Display fields = all except Path
    let display_fields: Vec<MemoryField> = resolved
        .fields
        .iter()
        .copied()
        .filter(|f| *f != MemoryField::Path)
        .collect();

    let rows: Vec<Vec<String>> = records
        .iter()
        .map(|r| {
            display_fields
                .iter()
                .map(|f| sanitize_for_display(r.fields.get(f).map(String::as_str).unwrap_or("")))
                .collect()
        })
        .collect();

    let widths = compute_column_widths(&rows);
    let colors: Vec<&str> = display_fields
        .iter()
        .map(|f| output::memory_field_color(f))
        .collect();
    let mut input = String::new();
    for (i, record) in records.iter().enumerate() {
        // Keep row delimiters and terminal controls out of the preview key.
        // The suffix keeps fzf from trimming any trailing spaces.
        let key = record
            .source
            .to_str()
            .map(output::escape_tsv_lossless)
            .filter(|path| !path.contains(char::is_control))
            .unwrap_or_default();
        input.push_str(&format!("path:{key}x\t{i}\t"));
        input.push_str(&format_columns(&rows[i], &widths, &colors));
        input.push('\n');
    }

    let mut selector_args: Vec<String> = vec![
        "--ansi".to_string(),
        "--no-sort".to_string(),
        "--delimiter=\t".to_string(),
        "--with-nth=3..".to_string(),
    ];

    if preview {
        selector_args.push(format!("--preview={}", memory_preview()));
        selector_args.push("--preview-window=right:60%:wrap".to_string());
    }

    let selected = match run_selector(&selector, &selector_args, &input)? {
        Some(s) => s,
        None => return Ok(()),
    };

    let record = selected
        .split('\t')
        .nth(1)
        .and_then(|index| index.parse::<usize>().ok())
        .and_then(|index| records.get(index))
        .ok_or("Invalid memory selection")?;
    let path = record
        .fields
        .get(&MemoryField::Path)
        .ok_or("Missing memory path")?;
    if let Some(relative) = path.strip_prefix("~/") {
        println!("{}", canonical_home().join(relative).display());
    } else {
        println!("{path}");
    }
    Ok(())
}

fn memory_preview() -> String {
    // Recheck the canonical directory and leaf before reopening a preview.
    let script = format!(
        r#"p=${{p%x}}; dir=${{p%/*}}; cd -P "$dir/" && [ "$PWD" = "${{dir:-/}}" ] && [ -f "$p" ] && [ ! -L "$p" ] && head -c {} "$p""#,
        memory::MAX_MEMORY_FILE_BYTES
    );
    preview_sh(false, true, "path", &script)
}

/// Run the selector and return the selected line.
/// Returns `None` if the user cancelled (exit 0 behavior).
fn run_selector(selector: &str, args: &[String], input: &str) -> Result<Option<String>, String> {
    let mut child = Command::new(selector)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| format!("{}: {}", selector, e))?;

    if let Some(ref mut stdin) = child.stdin {
        use std::io::Write;
        let _ = stdin.write_all(input.as_bytes());
    }
    drop(child.stdin.take());

    let result = child
        .wait_with_output()
        .map_err(|e| format!("{}: {}", selector, e))?;

    if !result.status.success() {
        // fzf: 1 = no match, 130 = cancelled (Ctrl-C). Treat as user cancellation.
        // Other non-zero codes indicate genuine errors.
        match result.status.code() {
            Some(1) | Some(130) => return Ok(None),
            Some(code) => return Err(format!("{} exited with status {}", selector, code)),
            None => return Err(format!("{} terminated by signal", selector)),
        }
    }

    let line = String::from_utf8_lossy(&result.stdout);
    let line = line.trim().to_string();
    if line.is_empty() {
        return Ok(None);
    }

    Ok(Some(line))
}

/// Occurrence picker. Only a numeric row index is trusted on selection; preview
/// fields are losslessly encoded, shell-quoted by fzf/sk, and never eval'd.
pub fn run_search_hits(
    hits: &[crate::search_hits::SearchHit],
    ia: &InteractiveArgs,
    filter: &FilterArgs,
) -> Result<(), String> {
    if hits.is_empty() {
        return Ok(());
    }
    let selector = resolve_selector(ia);
    let input = hits
        .iter()
        .enumerate()
        .map(|(i, h)| {
            format!(
                "{}\t{}\t{}\t[{}] {}  {}  {}\n",
                output::escape_tsv_lossless(&h.path),
                h.position,
                i,
                crate::search_hits::display_text(&h.agent),
                crate::search_hits::display_text(&h.title),
                h.kind.as_str(),
                crate::search_hits::display_text(&h.snippet)
            )
        })
        .collect::<String>();
    let mut options = vec![
        "--no-sort".into(),
        "--delimiter=\t".into(),
        "--with-nth=4..".into(),
    ];
    if use_preview(ia, &selector) {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let color = if crate::color::use_color() {
            "--color"
        } else {
            "--no-color"
        };
        let script = format!(
            "p=$(printf '%bx' \"$1\"); p=${{p%x}}; {} get --no-pager {} --at=\"$2\" -C 2 -- \"$p\"",
            shell_quote(&exe.to_string_lossy()),
            color
        );
        options.push(format!(
            "--preview=sh -c {} sh {{1}} {{2}}",
            shell_quote(&script)
        ));
        options.push("--preview-window=right:60%:wrap".into());
    }
    let Some(selected) = run_selector(&selector, &options, &input)? else {
        return Ok(());
    };
    let index: usize = selected
        .split('\t')
        .nth(2)
        .and_then(|s| s.parse().ok())
        .ok_or("Invalid search selection")?;
    let hit = hits.get(index).ok_or("Invalid search selection")?;
    let mut args = GetArgs::with_session(None, Some(hit.path.clone()), None);
    args.at = Some(hit.position.clone());
    args.context = Some(2);
    let _pager = if filter.no_pager {
        None
    } else {
        crate::pager::setup(false)
    };
    crate::get::run(args, filter)
}

#[cfg(all(test, unix))]
mod tests;
