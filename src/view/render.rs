//! Rendering of `get` output: the meta header, turn titles, folded process
//! messages, truncation, budgeting, outline rows and JSON lines.
//!
//! Everything a caller sees is built here; `get.rs` only wires arguments to
//! these functions.

use std::path::Path;
use std::time::SystemTime;

use crate::agents::common::canonical_home;
use crate::agents::{self, Message, MessageRole};
use crate::cli::Field;
use crate::color::{self, BOLD, DIM, RESET};
use crate::output::strip_ansi;
use crate::resolver;
use crate::view::marks;
use crate::view::turn::{self, Numbered, Turn, Window};
use super::RoleFilter;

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

/// Session identification shown in the meta header, plus the full id the
/// budget placeholder's retrieval command needs.
struct Meta {
    short_id: String,
    /// The complete session id (empty when the agent exposes none).
    id: String,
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
    Meta {
        short_id: short_id(&id),
        id,
        agent: if get(Field::Agent).is_empty() {
            plugin.id().to_string()
        } else {
            get(Field::Agent)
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
fn retrieve_command(meta: &Meta, path: &Path, from: usize, to: usize) -> String {
    let target = if meta.id.is_empty() {
        resolver::shell_quote(&path.to_string_lossy())
    } else {
        resolver::shell_quote(&meta.id)
    };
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

/// One candidate rendering of a `--budget` transcript: the pieces to print
/// and how big the whole stdout is — every line's newline counted, and the
/// diagnostic line included in the totals it reports.
struct Layout {
    head: String,
    note: String,
    placeholder: String,
    blocks: String,
    chars: usize,
}

/// Render the transcript of a session window as pretty text or Markdown.
/// Fails only for a turn window outside the session (`--turn`,
/// `--from-turn`/`--to-turn`), which is a parameter error rather than an
/// empty transcript.
pub(crate) fn render_transcript(path: &Path, window: Window, opts: &Options) -> Result<(), String> {
    let transcript = turn::collect(path, window);
    if let Window::Turn(target) = window {
        if transcript.lines.is_empty() {
            return Err(turn::invalid_turn(target, transcript.total_turns));
        }
    }
    if let Window::TurnsRange(from, to) = window {
        turn::validate_range(from, to, transcript.total_turns)?;
    }
    if transcript.lines.is_empty() {
        // A session whose records hold no conversation: keep the notice and
        // the raw content, as before, instead of a header over nothing.
        if opts.fmt == Fmt::Pretty {
            eprintln!("(only metadata — no conversation messages)");
            eprintln!();
            if let Some(content) = agents::find_plugin_for_path(path).raw_content(path) {
                print!("{}", content);
            }
        }
        return Ok(());
    }
    let total_turns = transcript.total_turns;
    let turns = render_turns(turn::group(transcript.lines), opts, true);
    let content_chars: Vec<usize> = turns.iter().map(RenderedTurn::chars).collect();
    let total_chars: usize = content_chars.iter().sum();
    let meta = resolve_meta(path);
    let last_index = turns.len() - 1;
    let last_number = turns[last_index].number;

    let blocks: Vec<String> = turns
        .iter()
        .map(|turn| {
            let mut block = String::new();
            emit_turn(&mut block, turn, opts);
            block
        })
        .collect();

    // The fallback a newest turn that alone exceeds the budget forces: print
    // only its last message (already capped by `--max-chars`).
    let trimmed_last = turns[last_index]
        .assistants
        .last()
        .map(|last| {
            let kept = RenderedTurn {
                number: turns[last_index].number,
                ts: turns[last_index].ts.clone(),
                user: None,
                assistants: vec![last.clone()],
            };
            let mut block = String::new();
            emit_turn(&mut block, &kept, opts);
            (block, turns[last_index].chars() - last.chars)
        })
        .filter(|(_, omitted)| *omitted > 0);

    let header_text = |first_turn: usize, shown: usize| -> String {
        let header = marks::meta_header(
            &meta.short_id,
            &meta.agent,
            &meta.modified_at,
            first_turn,
            last_number,
            total_turns,
            shown,
            total_chars,
        );
        match opts.fmt {
            Fmt::Pretty => style(BOLD, &header, opts.color),
            Fmt::Md => header,
        }
    };
    let retrieve_range = |from: usize, to: usize| -> String {
        retrieve_command(&meta, path, from, to)
    };
    let retrieve_turn = |turn: usize| -> String {
        let target = if meta.id.is_empty() {
            resolver::shell_quote(&path.to_string_lossy())
        } else {
            resolver::shell_quote(&meta.id)
        };
        format!("ai-history get {target} --turn {turn} --full")
    };

    // Everything one drop state prints, plus its real stdout size.
    let layout = |start: usize, trim: bool| -> Layout {
        let dropped_content: usize = content_chars[..start].iter().sum();
        let trim_omitted = if trim {
            trimmed_last.as_ref().map_or(0, |(_, omitted)| *omitted)
        } else {
            0
        };
        let mut head = header_text(
            turns[start].number,
            total_chars - dropped_content - trim_omitted,
        );
        head.push_str("\n\n");
        let mut placeholder = String::new();
        if start > 0 {
            let from = turns[0].number.max(1);
            let to = turns[start - 1].number.max(1);
            placeholder.push_str(&marks::budget_placeholder(
                from,
                to,
                dropped_content,
                &retrieve_range(from, to),
            ));
            placeholder.push_str("\n\n");
        }
        let mut blocks_text = String::new();
        match (trim, trimmed_last.as_ref()) {
            (true, Some((block, _))) => blocks_text.push_str(block),
            _ => {
                for block in &blocks[start..] {
                    blocks_text.push_str(block);
                }
            }
        }
        let base_chars =
            head.chars().count() + placeholder.chars().count() + blocks_text.chars().count();
        let base_bytes = head.len() + placeholder.len() + blocks_text.len();
        // Both omissions are named when both happened: the dropped turns (the
        // placeholder) and the newest turn cut down to its last message.
        let note_text = |trim: bool, exceeded: bool, chars: usize, bytes: usize| -> String {
            let mut lines: Vec<String> = Vec::new();
            if trim {
                lines.push(marks::budget_trim_line(
                    last_number,
                    trim_omitted,
                    &retrieve_turn(last_number),
                ));
            }
            if exceeded {
                if let Some(budget) = opts.budget {
                    lines.push(marks::budget_exceeded_line(
                        chars,
                        budget,
                        bytes,
                        "single_message_exceeds_budget",
                        chars.saturating_sub(budget),
                    ));
                }
            }
            if lines.is_empty() {
                String::new()
            } else {
                format!("{}\n\n", lines.join("\n"))
            }
        };
        let mut chars = base_chars;
        let mut bytes = base_bytes;
        let mut exceeded = opts.budget.is_some_and(|budget| chars > budget);
        for _ in 0..6 {
            let note = note_text(trim, exceeded, chars, bytes);
            let next_chars = base_chars + note.chars().count();
            let next_bytes = base_bytes + note.len();
            let next_exceeded = opts.budget.is_some_and(|budget| next_chars > budget);
            if next_chars == chars && next_bytes == bytes && next_exceeded == exceeded {
                break;
            }
            chars = next_chars;
            bytes = next_bytes;
            exceeded = next_exceeded;
        }
        let note = note_text(trim, exceeded, chars, bytes);
        Layout {
            head,
            note,
            placeholder,
            blocks: blocks_text,
            chars,
        }
    };

    // Drop whole turns from the old end until the output fits; the newest turn
    // is never dropped whole — it falls back to its last message — and the
    // records that precede the first user message are the session's preamble.
    let mut start = 0usize;
    let mut trim = false;
    let final_layout = loop {
        let candidate = layout(start, trim);
        let Some(budget) = opts.budget else {
            break candidate;
        };
        if candidate.chars <= budget {
            break candidate;
        }
        if start + 1 < turns.len() && turns[start].number != 0 {
            start += 1;
            continue;
        }
        if !trim && trimmed_last.is_some() {
            trim = true;
            continue;
        }
        break candidate;
    };
    print!(
        "{}{}{}{}",
        final_layout.head, final_layout.note, final_layout.placeholder, final_layout.blocks
    );
    Ok(())
}

fn emit_turn(out: &mut String, turn: &RenderedTurn, opts: &Options) {
    let title = marks::turn_title(turn.number, turn.ts.as_deref());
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

/// One JSON Lines message object: the (capped) body, the role, the record
/// timestamp when the log carries one, and the omission the body reports.
/// Returns the line plus the body's own character count, which is the size
/// the dropped-turn diagnostic reports.
fn json_message(line: &Numbered, opts: &Options) -> (String, usize) {
    let body = body(&line.message.text, opts.max_chars, opts.full, line.turn);
    let role = match line.message.role {
        MessageRole::User => "user",
        MessageRole::Assistant => "assistant",
    };
    let mut object = serde_json::Map::new();
    object.insert("role".into(), role.into());
    object.insert("text".into(), body.text.into());
    if let Some(ts) = line.message.ts.as_deref().filter(|ts| !ts.is_empty()) {
        object.insert("ts".into(), ts.into());
    }
    object.insert("truncated".into(), body.truncated.into());
    object.insert("omitted_chars".into(), body.omitted.into());
    (serde_json::Value::Object(object).to_string(), body.chars)
}

/// The one diagnostic object a transcript stream leads with when `--budget`
/// had to drop turns (or could not honour the cap). It carries
/// `"type":"diagnostic"` so a consumer recognises it without relying on the
/// missing `role` key, and reports the totals of the stream it is part of —
/// every newline included.
#[allow(clippy::too_many_arguments)]
fn json_diagnostic(
    target: &str,
    budget: Option<usize>,
    chars: usize,
    bytes: usize,
    exceeded: bool,
    over_by: usize,
    reason: Option<&str>,
    dropped: Option<(usize, usize, usize)>,
    trimmed: Option<(usize, usize)>,
    retrieve: Option<String>,
    window: &str,
) -> String {
    let mut object = serde_json::Map::new();
    object.insert("type".into(), "diagnostic".into());
    object.insert(
        "budget".into(),
        budget.map_or(serde_json::Value::Null, |budget| budget.into()),
    );
    object.insert("chars".into(), chars.into());
    object.insert("bytes".into(), bytes.into());
    object.insert("budget_exceeded".into(), exceeded.into());
    object.insert("over_by".into(), over_by.into());
    object.insert(
        "reason".into(),
        reason.map_or(serde_json::Value::Null, |reason| reason.into()),
    );
    // Whole turns dropped from the old end…
    match dropped {
        Some((from, to, omitted)) => {
            object.insert("omitted_turns".into(), serde_json::json!([from, to]));
            object.insert("omitted_chars".into(), omitted.into());
        }
        None => {
            object.insert("omitted_turns".into(), serde_json::Value::Null);
            object.insert("omitted_chars".into(), 0.into());
        }
    }
    // …and the newest turn cut down to its last message: one object covers
    // both, so following the two commands recovers the whole window.
    match trimmed {
        Some((turn, omitted)) => {
            object.insert(
                "trimmed".into(),
                serde_json::json!({
                    "turn": turn,
                    "chars": omitted,
                    "retrieve": format!("ai-history get {target} --turn {turn} --full"),
                }),
            );
        }
        None => {
            object.insert("trimmed".into(), serde_json::Value::Null);
        }
    }
    object.insert(
        "retrieve".into(),
        retrieve.map_or(serde_json::Value::Null, |command| command.into()),
    );
    object.insert("window".into(), window.into());
    serde_json::Value::Object(object).to_string()
}

/// Render the transcript as JSON Lines: one message object per line, with the
/// body capped and the omission reported structurally. `--budget` drops whole
/// turns from the old end here too, exactly like the human-readable formats;
/// when it had to (or could not honour the cap) one diagnostic object with
/// `"type":"diagnostic"` leads the stream. Fails only for a turn window
/// outside the session.
pub(crate) fn render_json(path: &Path, window: Window, opts: &Options) -> Result<(), String> {
    let messages = turn::collect_window(path, window);
    let target_turn = match window {
        Window::Turn(target) => Some(target),
        _ => None,
    };
    let range = match window {
        Window::TurnsRange(from, to) => Some((from, to)),
        _ => None,
    };
    // Turn numbers are needed for the omit marker, for the `--turn`/range
    // bounds and for the `--budget` turn grouping, so the (expensive) numbered
    // pass runs only when one of those applies.
    let needs_turns = opts.budget.is_some()
        || range.is_some()
        || (!opts.full
            && messages
                .iter()
                .any(|m| turn::char_count(&m.text) > opts.max_chars));
    let total_turns;
    let lines: Vec<Numbered> = if needs_turns || target_turn.is_some() {
        let transcript = turn::collect(path, window);
        if let Some(target) = target_turn {
            if transcript.lines.is_empty() {
                return Err(turn::invalid_turn(target, transcript.total_turns));
            }
        }
        if let Some((from, to)) = range {
            turn::validate_range(from, to, transcript.total_turns)?;
        }
        total_turns = Some(transcript.total_turns);
        transcript.lines
    } else {
        total_turns = None;
        messages
            .into_iter()
            .map(|message| Numbered { turn: 0, message })
            .collect()
    };

    // Group the window into whole turns (consecutive messages sharing a turn
    // number); records before the first user message form the leading group.
    // Each printed line's newline counts toward the size, because it is part
    // of the stdout the caller receives.
    let mut groups: Vec<(usize, Vec<(String, usize)>)> = Vec::new();
    for line in lines {
        if !opts.roles.allows(line.message.role) {
            continue;
        }
        let (text, body_chars) = json_message(&line, opts);
        match groups.last_mut() {
            Some((number, members)) if *number == line.turn && *number != 0 => {
                members.push((text, body_chars))
            }
            _ => groups.push((line.turn, vec![(text, body_chars)])),
        }
    }
    if groups.is_empty() {
        return Ok(());
    }
    let rendered: Vec<(usize, usize, usize)> = groups
        .iter()
        .map(|(_, members)| {
            let chars: usize = members.iter().map(|(line, _)| line.chars().count() + 1).sum();
            let bytes: usize = members.iter().map(|(line, _)| line.len() + 1).sum();
            (chars, bytes, members.iter().map(|(_, body)| *body).sum())
        })
        .collect();
    let Some(budget) = opts.budget else {
        for (_, members) in &groups {
            for (line, _) in members {
                println!("{line}");
            }
        }
        return Ok(());
    };

    let meta = resolve_meta(path);
    let last_index = groups.len() - 1;

    // The fallback a newest turn that alone exceeds the budget forces: only
    // its last message is printed.
    let trimmed_last = groups[last_index]
        .1
        .last()
        .map(|_| {
            let members = &groups[last_index].1;
            let kept = members.last().expect("checked").clone();
            let omitted = rendered[last_index].2
                - members.last().map_or(0, |(_, body)| *body);
            (kept, omitted)
        })
        .filter(|(_, omitted)| *omitted > 0);

    // A candidate drop state: the stream it prints and its real size, with the
    // diagnostic line counted in the totals it reports.
    let layout = |start: usize, trim: bool| -> (usize, usize, bool, String) {
        let dropped = (start > 0).then(|| {
            (
                groups[0].0.max(1),
                groups[start - 1].0.max(1),
                rendered[..start].iter().map(|(_, _, body)| *body).sum::<usize>(),
            )
        });
        let trimmed = trim.then(|| {
            (
                groups[last_index].0.max(1),
                trimmed_last.as_ref().map_or(0, |(_, omitted)| *omitted),
            )
        });
        let (base_chars, base_bytes) = if trim {
            let (line, _) = trimmed_last.as_ref().expect("trim implies a variant");
            (line.0.chars().count() + 1, line.0.len() + 1)
        } else {
            (
                rendered[start..].iter().map(|(chars, _, _)| chars).sum(),
                rendered[start..].iter().map(|(_, bytes, _)| bytes).sum(),
            )
        };
        let window = {
            let first = groups[start].0;
            let last = groups[last_index].0;
            if start == 0 && first <= 1 && total_turns.is_some_and(|total| last >= total) {
                "all".to_string()
            } else {
                format!("{first}-{last}")
            }
        };
        let target = if meta.id.is_empty() {
            resolver::shell_quote(&path.to_string_lossy())
        } else {
            resolver::shell_quote(&meta.id)
        };
        let retrieve = dropped.map(|(from, to, _)| retrieve_command(&meta, path, from, to));
        // The diagnostic reports the totals it is part of, so its own width is
        // resolved together with them.
        let mut chars = base_chars;
        let mut bytes = base_bytes;
        let mut exceeded = chars > budget;
        for _ in 0..6 {
            let note = json_diagnostic(
                &target,
                Some(budget),
                chars,
                bytes,
                exceeded,
                chars.saturating_sub(budget),
                if exceeded {
                    Some("single_message_exceeds_budget")
                } else if trim {
                    Some("turn_trimmed_to_last_message")
                } else {
                    None
                },
                dropped,
                trimmed,
                retrieve.clone(),
                &window,
            );
            let next_chars = base_chars + note.chars().count() + 1;
            let next_bytes = base_bytes + note.len() + 1;
            let next_exceeded = next_chars > budget;
            if next_chars == chars && next_bytes == bytes && next_exceeded == exceeded {
                break;
            }
            chars = next_chars;
            bytes = next_bytes;
            exceeded = next_exceeded;
        }
        let diagnostic = if dropped.is_some() || trim || exceeded {
            json_diagnostic(
                &target,
                Some(budget),
                chars,
                bytes,
                exceeded,
                chars.saturating_sub(budget),
                if exceeded {
                    Some("single_message_exceeds_budget")
                } else if trim {
                    Some("turn_trimmed_to_last_message")
                } else {
                    None
                },
                dropped,
                trimmed,
                retrieve,
                &window,
            )
        } else {
            String::new()
        };
        (chars, bytes, exceeded, diagnostic)
    };

    let mut start = 0usize;
    let mut trim = false;
    let diagnostic = loop {
        let (chars, _, _, diagnostic) = layout(start, trim);
        if chars <= budget {
            break diagnostic;
        }
        if start + 1 < groups.len() && groups[start].0 != 0 {
            start += 1;
            continue;
        }
        if !trim && trimmed_last.is_some() {
            trim = true;
            continue;
        }
        break diagnostic;
    };

    if !diagnostic.is_empty() {
        println!("{diagnostic}");
    }
    if trim {
        if let Some((line, _)) = &trimmed_last {
            println!("{}", line.0);
        }
    } else {
        for (_, members) in &groups[start..] {
            for (line, _) in members {
                println!("{line}");
            }
        }
    }
    Ok(())
}

/// Render `--outline`: one row per turn, whole-session numbering. Like the
/// transcript windows, the newest turns are the ones shown: `--turns N` (or
/// the default) takes the last N, `--turns 0` every turn. The first line
/// names the printed range and the session's turn total.
pub(crate) fn render_outline(
    path: &Path,
    turns: Option<usize>,
    fmt: Fmt,
    json: bool,
    roles: RoleFilter,
) {
    let rows = turn::outline(path);
    let total = rows.len();
    let limit = match turns {
        // No `--turns`: the default page.
        None => marks::DEFAULT_OUTLINE_TURNS,
        Some(0) => usize::MAX,
        Some(limit) => limit,
    };
    let shown = &rows[total.saturating_sub(limit)..];
    if json {
        for row in shown {
            let mut object = serde_json::Map::new();
            object.insert("turn".into(), row.number.into());
            object.insert("total_turns".into(), total.into());
            if let Some(ts) = row.ts.as_deref().filter(|ts| !ts.is_empty()) {
                object.insert("ts".into(), ts.into());
            }
            if roles.user {
                object.insert(
                    "user".into(),
                    serde_json::json!({"chars": row.user_chars, "text": row.user_preview}),
                );
            }
            if roles.assistant {
                object.insert(
                    "assistant".into(),
                    serde_json::json!({
                        "messages": row.assistant_messages,
                        "process": row.assistant_messages.saturating_sub(1),
                        "chars": row.assistant_chars,
                        "text": row.assistant_preview,
                    }),
                );
            }
            object.insert(
                "tools".into(),
                serde_json::Value::Array(
                    row.tools
                        .iter()
                        .map(|(name, count)| serde_json::json!({"name": name, "count": count}))
                        .collect(),
                ),
            );
            println!("{}", serde_json::Value::Object(object));
        }
        return;
    }
    if shown.is_empty() {
        return;
    }
    // The first line names the printed range and the session's turn total, so
    // a page of the newest turns is never mistaken for the whole session.
    let meta = resolve_meta(path);
    let header = marks::outline_header(
        &meta.short_id,
        &meta.agent,
        &meta.modified_at,
        shown[0].number,
        shown[shown.len() - 1].number,
        total,
    );
    match fmt {
        Fmt::Md => println!("{header}"),
        Fmt::Pretty => println!("{}", style(BOLD, &header, color::use_color())),
    }
    println!();
    for row in shown {
        let line = marks::outline_line(
            row.number,
            row.ts.as_deref(),
            row.user_chars,
            row.assistant_messages,
            row.assistant_chars,
            &row.tools,
            roles.user.then_some(row.user_preview.as_str()),
            roles.assistant.then_some(row.assistant_preview.as_str()),
        );
        match fmt {
            Fmt::Md => println!("- {line}"),
            Fmt::Pretty => println!("{line}"),
        }
    }
}
