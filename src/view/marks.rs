//! Output marks (the frozen "输出标记合同", documented in `README.md`).
//!
//! Every bracket marker, separator and character budget the contract pins
//! down lives here, so no other module ever builds these strings. Callers
//! pass values; this module owns the wording.

/// Longest message body printed in full (`get --max-chars`, default).
pub const DEFAULT_MAX_CHARS: usize = 2000;
/// Characters kept at each end when a body exceeds `--max-chars`. A smaller
/// `--max-chars` halves this so the omitted range is never empty
/// (`keep = min(KEEP_CHARS, max_chars / 2)`).
pub const KEEP_CHARS: usize = 700;
/// Turns `get --outline` prints when no `--turns` window is given.
pub const DEFAULT_OUTLINE_TURNS: usize = 40;
/// Turns a `get` without any window prints when stdout is not a terminal: the
/// implicit alternative to dumping a whole transcript into a pipe.
pub const DEFAULT_IMPLICIT_TURNS: usize = 20;
/// Characters of a user prompt the outline previews.
pub const OUTLINE_PREVIEW_CHARS: usize = 60;
/// Characters of an assistant message shown on its folded "过程" line.
pub const PROCESS_PREVIEW_CHARS: usize = 80;
/// Source records around an occurrence the search block suggests opening.
pub const SEARCH_CONTEXT_RECORDS: usize = 3;
/// Separator between the fields of the meta header and of an outline line.
pub const SEP: &str = " · ";

/// `[ai-history] <short-id> · <agent> · <modified_at> · 轮 a–b/total · 显示 s/t 字符`
#[allow(clippy::too_many_arguments)]
pub fn meta_header(
    short_id: &str,
    agent: &str,
    modified_at: &str,
    first_turn: usize,
    last_turn: usize,
    total_turns: usize,
    shown_chars: usize,
    total_chars: usize,
) -> String {
    format!(
        "[ai-history] {short_id}{SEP}{agent}{SEP}{modified_at}{SEP}轮 {first_turn}–{last_turn}/{total_turns}{SEP}显示 {shown_chars}/{total_chars} 字符"
    )
}

/// `轮 <N> · <YYYY-MM-DD HH:MM>`, or `轮 <N>` when the session records no
/// per-message timestamp (a made-up time is never printed).
pub fn turn_title(number: usize, ts: Option<&str>) -> String {
    match ts {
        Some(ts) if !ts.is_empty() => format!("轮 {number}{SEP}{ts}"),
        _ => format!("轮 {number}"),
    }
}

/// The one-line fold for an assistant message that is not its turn's
/// conclusion: `**Assistant** i/n · c 字符 · 过程 — <preview>…`
pub fn process_line(index: usize, count: usize, chars: usize, preview: &str) -> String {
    format!(
        "**Assistant** {index}/{count}{SEP}{chars} 字符{SEP}过程 — {preview}…"
    )
}

/// The mark inserted between the kept head and tail of a truncated body.
/// Names the window that prints the message in full (`--turn N --full`).
pub fn omitted_marker(omitted_chars: usize, turn: usize) -> String {
    format!("[省略 {omitted_chars} 字符 · 展开：--turn {turn} --full]")
}

/// The same mark for a `--at` search record: a record has no turn number, so
/// it names the record's own size instead of a retrieval window.
pub fn omitted_marker_record(
    omitted_chars: usize,
    record: usize,
    fragment: usize,
    total_chars: usize,
) -> String {
    format!("[省略 {omitted_chars} 字符 · 记录 {record}.{fragment} 共 {total_chars} 字符]")
}

/// `[ai-history] <short-id> · <agent> · <modified_at> · 轮 a–b/total`, the
/// first line of `--outline` output (the transcript header additionally
/// reports the character budget of the bodies).
pub fn outline_header(
    short_id: &str,
    agent: &str,
    modified_at: &str,
    first_turn: usize,
    last_turn: usize,
    total_turns: usize,
) -> String {
    format!(
        "[ai-history] {short_id}{SEP}{agent}{SEP}{modified_at}{SEP}轮 {first_turn}–{last_turn}/{total_turns}"
    )
}

/// Placeholder for whole turns a `--budget` dropped, oldest first.
/// `retrieve` is the runnable `ai-history get …` command that prints exactly
/// those turns back (`--from-turn`/`--to-turn`), so the dropped range is
/// always recoverable — never a `--turns` count, which counts from the end.
pub fn budget_placeholder(first_turn: usize, last_turn: usize, chars: usize, retrieve: &str) -> String {
    format!("[轮 {first_turn}–{last_turn} 未显示 · 共 {chars} 字符 · 取回：{retrieve}]")
}

/// Diagnostic printed when `--budget` could not keep the whole window inside
/// the cap: the characters and bytes actually printed, the budget, how much
/// it went over — and why (a single message larger than the budget is the
/// only remaining case). The diagnostic line itself is not counted.
pub fn budget_exceeded_line(
    chars: usize,
    budget: usize,
    bytes: usize,
    reason: &str,
    over_by: usize,
) -> String {
    format!(
        "[budget_exceeded · 正文 {chars} 字符 / {bytes} 字节 > 预算 {budget} · 超出 {over_by} · 原因：{reason}]"
    )
}

/// Diagnostic for the fallback a too-large newest turn forces: only its last
/// message is printed (the rest is omitted) and the command that prints the
/// whole turn again is named.
pub fn budget_trim_line(turn: usize, omitted_chars: usize, retrieve: &str) -> String {
    format!("[轮 {turn} 仅显示最后一条消息（省略 {omitted_chars} 字符）· 取回：{retrieve}]")
}

/// One `--outline` line. `ts` is omitted when the session has none, the tools
/// segment when the turn called none. `user_preview` / `assistant_preview`
/// are `None` when `--kind` hides that side; an empty string becomes `-`.
pub fn outline_line(
    number: usize,
    ts: Option<&str>,
    user_chars: usize,
    assistant_messages: usize,
    assistant_chars: usize,
    tools: &[(String, usize)],
    user_preview: Option<&str>,
    assistant_preview: Option<&str>,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(ts) = ts.filter(|ts| !ts.is_empty()) {
        parts.push(ts.to_string());
    }
    parts.push(format!("user {user_chars}"));
    parts.push(format!("ai {assistant_messages}条/{assistant_chars}"));
    if !tools.is_empty() {
        parts.push(
            tools
                .iter()
                .map(|(name, count)| format!("{name}×{count}"))
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    match (user_preview, assistant_preview) {
        (Some(user), Some(ai)) => {
            parts.push(format!("U: {}", if user.is_empty() { "-" } else { user }));
            parts.push(format!("A: {}", if ai.is_empty() { "-" } else { ai }));
        }
        (Some(user), None) => {
            parts.push(format!("U: {}", if user.is_empty() { "-" } else { user }))
        }
        (None, Some(ai)) => {
            parts.push(format!("A: {}", if ai.is_empty() { "-" } else { ai }))
        }
        (None, None) => parts.push("-".into()),
    }
    format!("[{number}] {}", parts.join(SEP))
}

/// How to open an occurrence returned by `search`.
pub fn expand_hint(target: &str, position: &str) -> String {
    format!(
        "└ 展开：ai-history get {target} --at {position} -C {SEARCH_CONTEXT_RECORDS}"
    )
}

/// Header line of one `search` result block, and the value of its `context`
/// field: the session a passage belongs to.
pub fn context_header(agent: &str, project: &str, modified_at: &str, title: &str) -> String {
    let line = format!("{agent}  {project}  {modified_at}  {title}");
    line.trim_end().to_string()
}
