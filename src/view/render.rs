//! Rendering of `get` output: the meta header, turn titles, folded process
//! messages, truncation, budgeting, outline rows and JSON lines.
//!
//! Everything a caller sees is built here; `get.rs` only wires arguments to
//! these functions.

mod structured;
pub(crate) use structured::{render_json, render_outline};

use std::path::Path;
use std::time::SystemTime;

use super::RoleFilter;
use crate::agents::common::canonical_home;
use crate::agents::{self, Message, MessageRole, compressed};
use crate::cli::Field;
use crate::color::{self, BOLD, DIM, RESET};
use crate::output::{sanitize_for_display, strip_ansi};
use crate::resolver;
use crate::view::marks;
use crate::view::turn::{self, Numbered, Turn, Window};

/// Human-readable output flavour. Both share the marks; only the structure
/// differs (`###` headings and quoted bodies vs. `>>>` titles and raw text).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fmt {
    Pretty,
    Md,
}

/// Truncation, folding, budget and role-filter switches of one `get` render.
pub(crate) struct Options {
    pub fmt: Fmt,
    pub color: bool,
    pub highlight: Option<regex::Regex>,
    /// `--max-chars`: bodies longer than this keep both ends.
    pub max_chars: usize,
    /// `--budget`: whole turns are dropped from the old end until the rest
    /// fits. `None` disables the budget.
    pub budget: Option<usize>,
    /// `--full`: no folding, no truncation, no budget.
    pub full: bool,
    /// `--kind`: which conversation sides to print. Turn numbers stay global.
    pub roles: RoleFilter,
}

impl Options {
    pub(crate) fn new(fmt: Fmt, color: bool) -> Self {
        Options {
            fmt,
            color,
            highlight: None,
            max_chars: marks::DEFAULT_MAX_CHARS,
            budget: None,
            full: false,
            roles: RoleFilter::ALL,
        }
    }
}

/// Session header and the target of retrieval commands in budget placeholders.
struct Meta {
    short_id: String,
    /// Shell arguments that reopen this exact session.
    target: String,
    agent: String,
    modified_at: String,
}

/// Shortest unambiguous id prefix printed in headers and search blocks.
const SHORT_ID_CHARS: usize = 8;

fn short_id(id: &str) -> String {
    if id.is_empty() {
        return "-".to_string();
    }
    id.chars().take(SHORT_ID_CHARS).collect()
}

fn resolve_meta(path: &Path) -> Meta {
    let home = canonical_home();
    let plugin = agents::find_plugin_for_path(path);
    let mtime = plugin.session_mtime(path).unwrap_or(SystemTime::UNIX_EPOCH);
    let fields = [Field::Id, Field::Agent, Field::ModifiedAt];
    let opts = resolver::ResolveOpts::new("", 0, 0);
    let resolved = resolver::resolve_fields(path, plugin, mtime, &home, &fields, &opts);
    let get = |field: Field| resolved.get(&field).cloned().unwrap_or_default();
    let modified_at = get(Field::ModifiedAt);
    let id = get(Field::Id);
    let agent = get(Field::Agent);
    let target = if !agents::common::is_safe_cli_id(&id)
        || id.chars().any(char::is_control)
        || plugin.is_subagent(path)
        || agent.is_empty()
    {
        resolver::shell_quote(&path.to_string_lossy())
    } else {
        format!(
            "{} --agent {}",
            resolver::shell_quote(&id),
            resolver::shell_quote(&agent)
        )
    };
    Meta {
        short_id: short_id(&id),
        target,
        agent: if agent.is_empty() {
            plugin.id().to_string()
        } else {
            agent
        },
        modified_at,
    }
}

/// Provider metadata envelopes agents append to a response's tail (Codex's
/// memory citations and the blocks they nest). They are not conversation, so
/// they must not eat the characters `--max-chars` keeps for the end of a
/// message.
const TRAILING_SHELL_TAGS: &[&str] = &["oai-mem-citation", "citation_entries", "rollout_ids"];

/// One pattern per known shell: a complete block that ends the text.
static TRAILING_SHELLS: std::sync::LazyLock<Vec<regex::Regex>> = std::sync::LazyLock::new(|| {
    TRAILING_SHELL_TAGS
        .iter()
        .map(|tag| {
            regex::Regex::new(&format!(r"(?is)\s*<{tag}>.*?</{tag}>\s*\z"))
                .expect("a literal shell tag always compiles")
        })
        .collect()
});

/// Drop the provider metadata shells a message ends with, returning the kept
/// text plus how many characters went away (so the omission is reported, never
/// hidden). Only *complete* `<tag>…</tag>` blocks at the very end are removed,
/// repeated until no more match, so a message that is nothing but shells is
/// left exactly as it was written.
fn strip_trailing_shells(text: &str) -> (&str, usize) {
    let mut end = text.len();
    loop {
        let head = &text[..end];
        let Some(start) = TRAILING_SHELLS
            .iter()
            .filter_map(|re| re.find(head))
            .map(|found| found.start())
            .min()
        else {
            break;
        };
        let kept = head[..start].trim_end();
        if kept.is_empty() {
            return (text, 0);
        }
        end = kept.len();
    }
    if end == text.len() {
        (text, 0)
    } else {
        (&text[..end], text[end..].chars().count())
    }
}

/// A rendered message body: the text that is printed plus what was omitted.
#[derive(Clone)]
struct Body {
    text: String,
    chars: usize,
    truncated: bool,
    omitted: usize,
}

/// Print `text` in full, or keep both ends around an omit marker that names
/// the window which prints it whole. Provider metadata shells are stripped
/// first and counted as omitted, so the kept tail is the message's own
/// ending.
fn body(text: &str, max_chars: usize, full: bool, turn: usize) -> Body {
    if full {
        let chars = turn::char_count(text);
        return Body {
            text: text.to_string(),
            chars,
            truncated: false,
            omitted: 0,
        };
    }
    let (text, shells) = strip_trailing_shells(text);
    let chars = turn::char_count(text);
    if chars <= max_chars {
        if shells == 0 {
            return Body {
                text: text.to_string(),
                chars,
                truncated: false,
                omitted: 0,
            };
        }
        // Only provider shells were dropped: the message itself is complete,
        // so the marker closes it and says what the shells cost.
        let text = format!("{text}\n{}", marks::omitted_marker(shells, turn));
        return Body {
            chars: turn::char_count(&text),
            text,
            truncated: true,
            omitted: shells,
        };
    }
    let keep = marks::KEEP_CHARS.min(max_chars / 2);
    let head: String = text.chars().take(keep).collect();
    let tail: String = text.chars().skip(chars - keep).collect();
    // Everything the message lost, shells included: `shown + omitted` is the
    // length the record really has.
    let omitted = chars + shells - turn::char_count(&head) - turn::char_count(&tail);
    let text = format!(
        "{}\n{}\n{}",
        head,
        marks::omitted_marker(omitted, turn),
        tail
    );
    Body {
        chars: turn::char_count(&text),
        text,
        truncated: true,
        omitted,
    }
}

/// A turn with its bodies already capped and folded.
#[derive(Clone)]
struct RenderedTurn {
    number: usize,
    ts: Option<String>,
    user: Option<Body>,
    assistants: Vec<Body>,
}

impl RenderedTurn {
    fn chars(&self) -> usize {
        self.user.iter().map(|b| b.chars).sum::<usize>()
            + self.assistants.iter().map(|b| b.chars).sum::<usize>()
    }
}

fn render_turns(turns: Vec<Turn>, opts: &Options, strip: bool) -> Vec<RenderedTurn> {
    turns
        .into_iter()
        .map(|turn| {
            let cap = |message: &Message| {
                let text = if strip {
                    strip_ansi(&message.text)
                } else {
                    message.text.clone()
                };
                body(&text, opts.max_chars, opts.full, turn.number)
            };
            RenderedTurn {
                number: turn.number,
                ts: turn.ts().map(str::to_string),
                user: if opts.roles.user {
                    turn.user.as_ref().map(cap)
                } else {
                    None
                },
                assistants: if opts.roles.assistant {
                    turn.assistants.iter().map(cap).collect()
                } else {
                    Vec::new()
                },
            }
        })
        .collect()
}

/// The runnable command that prints a dropped turn range back. Transcripts
/// share one global 1-based turn numbering, so the range a `--budget`
/// placeholder names is exactly what `--from-turn`/`--to-turn` print again —
/// never a `--turns N`, which always counts from the end.
fn retrieve_command(meta: &Meta, from: usize, to: usize) -> String {
    let target = &meta.target;
    format!("ai-history get {target} --from-turn {from} --to-turn {to}")
}

/// One `--at` record after the body cap: the text to print, where the match
/// sits inside it, and what the cap cut from each end.
pub(crate) struct RecordWindow {
    pub text: String,
    /// Byte offsets of the match **inside `text`**, so a caller can highlight
    /// the returned string directly. `None` when this record is not the one
    /// the position selected.
    pub match_start: Option<usize>,
    pub match_end: Option<usize>,
    pub omitted_before: usize,
    pub omitted_after: usize,
    pub truncated: bool,
}

impl RecordWindow {
    fn whole(text: &str, matched: Option<(usize, usize)>) -> Self {
        RecordWindow {
            text: text.to_string(),
            match_start: matched.map(|(start, _)| start),
            match_end: matched.map(|(_, end)| end),
            omitted_before: 0,
            omitted_after: 0,
            truncated: false,
        }
    }
}

/// Cap one search record: a record that holds the selected match keeps the
/// match whole and takes 60% of the remaining budget before it and 40% after,
/// with the reported offsets relative to the text that is printed (the
/// surrounding `…` included). A record without a match is cut like a
/// transcript body — head, marker, tail — and the two ends are reported
/// separately. Search records have no turn number and `--at` takes no
/// `--budget`, so a body cap is the only limit here.
pub(crate) fn cap_record(
    text: &str,
    matched: Option<(usize, usize)>,
    record: usize,
    fragment: usize,
    max_chars: usize,
    full: bool,
) -> RecordWindow {
    let chars = turn::char_count(text);
    if full || chars <= max_chars {
        return RecordWindow::whole(text, matched);
    }
    let Some((start, end)) = matched else {
        let keep = marks::KEEP_CHARS.min(max_chars / 2);
        let head: String = text.chars().take(keep).collect();
        let tail: String = text.chars().skip(chars - keep).collect();
        let before = turn::char_count(&head);
        let after = chars - before - turn::char_count(&tail);
        let text = format!(
            "{}\n{}\n{}",
            head,
            marks::omitted_marker_record(before + after, record, fragment, chars),
            tail
        );
        return RecordWindow {
            text,
            match_start: None,
            match_end: None,
            omitted_before: before,
            omitted_after: after,
            truncated: true,
        };
    };
    let match_chars = turn::char_count(&text[start..end]);
    // Two characters are reserved for the `…` that mark each cut end, so the
    // window never exceeds the cap it was asked for.
    let budget = max_chars.saturating_sub(match_chars + 2);
    let before_budget = budget * 3 / 5;
    let after_budget = budget - before_budget;
    let from = if before_budget == 0 {
        start
    } else {
        text[..start]
            .char_indices()
            .rev()
            .nth(before_budget - 1)
            .map_or(0, |(index, _)| index)
    };
    let to = if after_budget == 0 {
        end
    } else {
        text[end..]
            .char_indices()
            .nth(after_budget)
            .map_or(text.len(), |(index, _)| end + index)
    };
    let prefix = if from > 0 { "…" } else { "" };
    let suffix = if to < text.len() { "…" } else { "" };
    let omitted_before = turn::char_count(&text[..from]);
    let omitted_after = turn::char_count(&text[to..]);
    RecordWindow {
        text: format!("{prefix}{}{suffix}", &text[from..to]),
        match_start: Some(prefix.len() + (start - from)),
        match_end: Some(prefix.len() + (end - from)),
        omitted_before,
        omitted_after,
        truncated: omitted_before > 0 || omitted_after > 0,
    }
}

mod budget;
/// Render the transcript of a session window as pretty text or Markdown.
/// Fails only for a turn window outside the session (`--turn`,
/// `--from-turn`/`--to-turn`), which is a parameter error rather than an
/// empty transcript.
pub(crate) fn render_transcript(path: &Path, window: Window, opts: &Options) -> Result<(), String> {
    let transcript = compressed::checked_read(|| turn::collect(path, window))?;
    if let Window::Turn(target) = window
        && transcript.lines.is_empty()
    {
        return Err(turn::invalid_turn(target, transcript.total_turns));
    }
    if let Window::TurnsRange(from, to) = window {
        turn::validate_range(from, to, transcript.total_turns)?;
    }
    if transcript.lines.is_empty() {
        if opts.fmt == Fmt::Pretty {
            let plugin = agents::find_plugin_for_path(path);
            // An empty Codex transcript can still contain host instructions
            // and tool data. Keep those behind the explicit raw view.
            if plugin.id() == "codex" {
                eprintln!("No conversation messages. Use --raw to inspect the source records.");
                return Ok(());
            }
            eprintln!("(only metadata — no conversation messages)");
            eprintln!();
            plugin
                .write_raw_content(path, &mut std::io::stdout().lock())
                .map_err(|e| format!("Failed to read session: {e}"))?;
        }
        return Ok(());
    }
    let total_turns = transcript.total_turns;
    let turns = render_turns(turn::group(transcript.lines), opts, true);
    let mut meta = resolve_meta(path);
    meta.target = crate::search_hits::display_text(&meta.target);
    let final_layout = budget::transcript_layout(&meta, &turns, total_turns, opts);
    print!(
        "{}{}{}{}",
        final_layout.head, final_layout.note, final_layout.placeholder, final_layout.blocks
    );
    Ok(())
}

fn emit_turn(out: &mut String, turn: &RenderedTurn, opts: &Options) {
    let title = sanitize_for_display(&marks::turn_title(turn.number, turn.ts.as_deref()));
    match opts.fmt {
        Fmt::Pretty => {
            out.push_str(&style(BOLD, &format!(">>> {title}"), opts.color));
            out.push('\n');
        }
        Fmt::Md => {
            out.push_str(&format!("### {title}\n"));
        }
    }
    out.push('\n');

    if let Some(user) = &turn.user {
        out.push_str(&style(BOLD, "**User**", opts.color));
        out.push_str("\n\n");
        emit_body(out, &user.text, false, opts);
        out.push('\n');
    }

    let count = turn.assistants.len();
    for (index, assistant) in turn.assistants.iter().enumerate() {
        let is_conclusion = index + 1 == count;
        if !is_conclusion && !opts.full {
            // Folded process message: one line, retrievable with --turn N --full.
            let preview = turn::flatten(&assistant.text, marks::PROCESS_PREVIEW_CHARS);
            let line = marks::process_line(index + 1, count, assistant.chars, &preview);
            out.push_str(&style(DIM, &line, opts.color));
            out.push('\n');
            continue;
        }
        out.push_str(&style(BOLD, "**Assistant**", opts.color));
        out.push_str("\n\n");
        emit_body(out, &assistant.text, true, opts);
        out.push('\n');
    }
}

/// One message body. Markdown quotes session text so the transcript's own
/// Markdown can never be read as this document's structure.
fn emit_body(out: &mut String, text: &str, dim: bool, opts: &Options) {
    let text = match (opts.fmt, opts.color, &opts.highlight) {
        (Fmt::Pretty, true, Some(re)) => super::highlight_text(text, re),
        _ => text.to_string(),
    };
    match opts.fmt {
        Fmt::Pretty => {
            // Assistant conclusions print dimmed — but only when the caller
            // actually asked for color: `--no-color`, `NO_COLOR=1` and a
            // piped stdout must stay byte-clean.
            if dim && opts.color {
                out.push_str(DIM);
                out.push_str(&text);
                out.push_str(RESET);
            } else {
                out.push_str(&text);
            }
            out.push('\n');
        }
        Fmt::Md => {
            for line in text.split('\n') {
                if line.is_empty() {
                    out.push_str(">\n");
                } else {
                    out.push_str("> ");
                    out.push_str(line);
                    out.push('\n');
                }
            }
        }
    }
}

fn style(code: &str, text: &str, colored: bool) -> String {
    if colored {
        format!("{code}{text}{RESET}")
    } else {
        text.to_string()
    }
}
