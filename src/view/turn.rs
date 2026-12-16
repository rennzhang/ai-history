//! Turn model for `get`: how a session is numbered, windowed and grouped.
//!
//! Turn numbers are **global and 1-based**: turn `N` is the Nth user message
//! of the session plus the assistant messages that follow it, before the next
//! user message. `--turns N` (transcript), `--outline` and `--turn N` all use
//! this one numbering, so an outline row can be expanded by its own number.

use std::collections::VecDeque;
use std::path::Path;

use crate::agents::{self, Message, MessageRole};
use crate::cli::GetArgs;
use crate::view::marks;

/// Which messages a transcript format prints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Window {
    All,
    Head(usize),
    Tail(usize),
    /// The last N turns: from the Nth-from-last user message to the end.
    Turns(usize),
    /// Only turn N (1-based, the numbering `--outline` lists).
    Turn(usize),
    /// Turns `from..=to`, 1-based and inclusive, in the same numbering as
    /// [`Window::Turn`]. `to` is `usize::MAX` for "to the last turn"; with
    /// `from == 1` the records that precede the first user message are part
    /// of the first turn's block, exactly as in every other window.
    TurnsRange(usize, usize),
}

impl Window {
    /// `--head N` / `--tail N` / `--turns N` / `--turn N` /
    /// `--from-turn N --to-turn M`; `0` means every message for the count
    /// windows, like the flags documented before `--tail` existed. The flags
    /// are mutually exclusive at the clap level, so the first match wins.
    pub(crate) fn from_args(args: &GetArgs) -> Self {
        if let Some(from) = args.from_turn {
            return Window::TurnsRange(
                from as usize,
                args.to_turn.map_or(usize::MAX, |to| to as usize),
            );
        }
        if let Some(to) = args.to_turn {
            return Window::TurnsRange(1, to as usize);
        }
        match (args.turn, args.turns, args.head, args.tail) {
            (Some(turn), _, _, _) => Window::Turn(turn as usize),
            (_, Some(turns), _, _) if turns > 0 => Window::Turns(turns),
            (_, _, Some(head), _) if head > 0 => Window::Head(head),
            (_, _, _, Some(tail)) if tail > 0 => Window::Tail(tail),
            _ => Window::All,
        }
    }

    /// Whether a selection is in this window, given the message's global turn
    /// number (`0` = before the first user message).
    fn holds(&self, turn: usize) -> bool {
        match *self {
            Window::TurnsRange(from, to) => {
                (turn > 0 && turn >= from && turn <= to) || (turn == 0 && from == 1)
            }
            _ => true,
        }
    }
}

/// A message together with its global 1-based turn number (0 for a record
/// that precedes the first user message).
#[derive(Debug)]
pub(crate) struct Numbered {
    pub turn: usize,
    pub message: Message,
}

/// The messages of a window, in source order, plus the session's turn total.
#[derive(Debug)]
pub(crate) struct Transcript {
    pub lines: Vec<Numbered>,
    /// Number of user messages in the whole session, not just the window.
    pub total_turns: usize,
}

/// One conversation turn: the user message that starts it, and the assistant
/// messages up to the next user message.
#[derive(Debug)]
pub(crate) struct Turn {
    pub number: usize,
    pub user: Option<Message>,
    pub assistants: Vec<Message>,
}

impl Turn {
    /// The timestamp a turn's title is dated by: the user message's record.
    pub(crate) fn ts(&self) -> Option<&str> {
        self.user.as_ref().and_then(|m| m.ts.as_deref())
    }
}

/// Group windowed messages into turns, keeping their global numbers. A turn
/// number never repeats: messages that share it (a user message followed by
/// its replies) land in one `Turn`, and the number 0 holds the records before
/// the first user message.
pub(crate) fn group(lines: Vec<Numbered>) -> Vec<Turn> {
    let mut turns: Vec<Turn> = Vec::new();
    for line in lines {
        if turns.last().is_none_or(|turn| turn.number != line.turn) {
            turns.push(Turn {
                number: line.turn,
                user: None,
                assistants: Vec::new(),
            });
        }
        let turn = turns.last_mut().expect("just pushed");
        match line.message.role {
            MessageRole::User => turn.user = Some(line.message),
            MessageRole::Assistant => turn.assistants.push(line.message),
        }
    }
    turns
}

/// Collect the messages a window selects, with global turn numbers, by
/// scanning the session once from the oldest record. Also returns the
/// session's turn total, which the meta header and turn numbers need.
pub(crate) fn collect(path: &Path, window: Window) -> Transcript {
    let plugin = agents::find_plugin_for_path(path);
    let mut buffer: VecDeque<Numbered> = VecDeque::new();
    let mut turn = 0usize;
    let mut total_turns = 0usize;
    let mut users_in_buffer = 0usize;
    let mut head_taken = 0usize;
    let mut trim_to_turn_start = false;

    plugin.iter_messages(path, &mut |message| {
        if message.role == MessageRole::User {
            turn += 1;
            total_turns += 1;
        }
        let is_user = message.role == MessageRole::User;
        let numbered = Numbered { turn, message };
        match window {
            Window::All => buffer.push_back(numbered),
            Window::Head(limit) => {
                if head_taken < limit {
                    head_taken += 1;
                    buffer.push_back(numbered);
                }
            }
            Window::Tail(limit) => {
                buffer.push_back(numbered);
                while buffer.len() > limit {
                    buffer.pop_front();
                }
            }
            Window::Turn(target) => {
                // Only the requested turn is buffered; the scan still runs to
                // the end because the meta header prints the session's total.
                if turn == target {
                    buffer.push_back(numbered);
                }
            }
            Window::TurnsRange(..) => {
                // Like `Window::Turn`, the scan runs to the end (the header
                // needs the session's turn total), but only the range is kept.
                if window.holds(turn) {
                    buffer.push_back(numbered);
                }
            }
            Window::Turns(limit) => {
                buffer.push_back(numbered);
                if is_user {
                    users_in_buffer += 1;
                }
                while users_in_buffer > limit {
                    if let Some(dropped) = buffer.pop_front() {
                        if dropped.message.role == MessageRole::User {
                            users_in_buffer -= 1;
                            trim_to_turn_start = true;
                        }
                    }
                }
                if trim_to_turn_start {
                    while buffer
                        .front()
                        .is_some_and(|n| n.message.role != MessageRole::User)
                    {
                        buffer.pop_front();
                    }
                }
            }
        }
        true
    });

    Transcript {
        lines: buffer.into_iter().collect(),
        total_turns,
    }
}

/// Collect the messages a window selects, in source order, without numbering
/// them. Uses a plugin's backward read for suffix windows so the records
/// ahead of the window are never decoded; use [`collect`] when turn numbers
/// or the session's turn total are needed.
pub(crate) fn collect_window(path: &Path, window: Window) -> Vec<Message> {
    let plugin = agents::find_plugin_for_path(path);
    let mut messages: Vec<Message> = Vec::new();
    match window {
        Window::All => {
            plugin.iter_messages(path, &mut |message| {
                messages.push(message);
                true
            });
        }
        Window::Head(limit) => {
            let mut count = 0usize;
            plugin.iter_messages(path, &mut |message| {
                count += 1;
                if count > limit {
                    return false;
                }
                messages.push(message);
                true
            });
        }
        Window::Tail(limit) => {
            let mut last: VecDeque<Message> = VecDeque::new();
            if plugin.for_each_message_backwards(path, &mut |message| {
                last.push_front(message);
                last.len() < limit
            }) {
                messages.extend(last);
            } else {
                plugin.iter_messages(path, &mut |message| {
                    if last.len() == limit {
                        last.pop_front();
                    }
                    last.push_back(message);
                    true
                });
                messages.extend(last);
            }
        }
        Window::Turn(target) => {
            let mut turn = 0usize;
            plugin.iter_messages(path, &mut |message| {
                if message.role == MessageRole::User {
                    turn += 1;
                }
                if turn > target {
                    return false;
                }
                if turn == target {
                    messages.push(message);
                }
                true
            });
        }
        Window::TurnsRange(_, to) => {
            let mut turn = 0usize;
            plugin.iter_messages(path, &mut |message| {
                if message.role == MessageRole::User {
                    turn += 1;
                }
                if turn > to {
                    return false;
                }
                if window.holds(turn) {
                    messages.push(message);
                }
                true
            });
        }
        Window::Turns(limit) => {
            let mut tail: VecDeque<Message> = VecDeque::new();
            let mut counted = 0usize;
            if plugin.for_each_message_backwards(path, &mut |message| {
                if message.role == MessageRole::User {
                    counted += 1;
                }
                tail.push_front(message);
                counted < limit
            }) {
                messages.extend(tail);
            } else {
                let mut buffered: VecDeque<Message> = VecDeque::new();
                let mut turns = 0usize;
                let mut dropped_a_turn = false;
                plugin.iter_messages(path, &mut |message| {
                    if message.role == MessageRole::User {
                        turns += 1;
                    }
                    buffered.push_back(message);
                    while turns > limit {
                        let Some(dropped) = buffered.pop_front() else {
                            break;
                        };
                        if dropped.role == MessageRole::User {
                            turns -= 1;
                            dropped_a_turn = true;
                        }
                    }
                    if dropped_a_turn {
                        while buffered
                            .front()
                            .is_some_and(|m| m.role != MessageRole::User)
                        {
                            buffered.pop_front();
                        }
                    }
                    true
                });
                messages.extend(buffered);
            }
        }
    }
    messages
}

/// `--turn N` beyond the session's last turn: a parameter error naming the
/// valid range, not an empty transcript. `--from-turn`/`--to-turn` use the
/// same global numbering and therefore the same bounds.
pub(crate) fn invalid_turn(target: usize, total: usize) -> String {
    format!("Invalid turn {target}: the session has {total} turn(s) (valid: 1..={total})")
}

/// A `--from-turn`/`--to-turn` range outside the session's turns, or one
/// whose start is after its end, is a parameter error (exit 2) — never an
/// empty transcript. `to == usize::MAX` means "to the last turn".
pub(crate) fn validate_range(from: usize, to: usize, total: usize) -> Result<(), String> {
    if from > to {
        return Err(format!(
            "Invalid turn range: --from-turn {from} is after --to-turn {to}"
        ));
    }
    if from > total {
        return Err(invalid_turn(from, total));
    }
    if to != usize::MAX && to > total {
        return Err(invalid_turn(to, total));
    }
    Ok(())
}

/// One `--outline` row: a turn's shape without its bodies.
#[derive(Debug, Default)]
pub(crate) struct OutlineRow {
    pub number: usize,
    pub ts: Option<String>,
    pub user_chars: usize,
    pub user_preview: String,
    pub assistant_messages: usize,
    pub assistant_chars: usize,
    /// First characters of the turn's concluding assistant message.
    pub assistant_preview: String,
    /// Tool names with the number of calls, in first-use order.
    pub tools: Vec<(String, usize)>,
}

/// Build outline rows: the turn's own shape comes from the message stream —
/// the same walk `--turn N` prints — so `[N]` expands to exactly its own
/// messages. Tool calls live in the record stream, which sees the same user
/// records in the same order, so they are attributed to the turn they follow.
pub(crate) fn outline(path: &Path) -> Vec<OutlineRow> {
    let plugin = agents::find_plugin_for_path(path);
    let mut rows: Vec<OutlineRow> = Vec::new();
    plugin.iter_messages(path, &mut |message| {
        match message.role {
            MessageRole::User => rows.push(OutlineRow {
                number: rows.len() + 1,
                ts: message.ts.filter(|ts| !ts.is_empty()),
                user_chars: char_count(&message.text),
                user_preview: flatten(&message.text, marks::OUTLINE_PREVIEW_CHARS),
                ..OutlineRow::default()
            }),
            MessageRole::Assistant => {
                // Anything before the first user message has no turn to
                // belong to, exactly like the transcript's numbering.
                if let Some(row) = rows.last_mut() {
                    row.assistant_messages += 1;
                    row.assistant_chars += char_count(&message.text);
                    row.assistant_preview =
                        flatten(&message.text, marks::OUTLINE_PREVIEW_CHARS);
                }
            }
        }
        true
    });

    let mut turn = 0usize;
    plugin.iter_search_records(
        path,
        &mut crate::agents::entries::RecordVisitor::new(&mut |_record, fragment, kind, text, _fp| {
            if kind == crate::agents::entries::SearchKind::User {
                turn += 1;
                return true;
            }
            // Only the first fragment of a record describes it, and only a
            // tool-input record names a tool: the name a plugin visits first.
            if fragment != 1 || kind != crate::agents::entries::SearchKind::ToolInput {
                return true;
            }
            let Some(row) = turn.checked_sub(1).and_then(|i| rows.get_mut(i)) else {
                return true;
            };
            let name = flatten(text, TOOL_NAME_CHARS);
            match row.tools.iter_mut().find(|(known, _)| *known == name) {
                Some((_, count)) => *count += 1,
                None => row.tools.push((name, 1)),
            }
            true
        }),
    );
    rows
}

/// Longest tool name printed in an outline row, so a stray long text cannot
/// blow up the line.
const TOOL_NAME_CHARS: usize = 32;

/// Rendered characters of a message body.
pub(crate) fn char_count(text: &str) -> usize {
    text.chars().count()
}

/// First `limit` characters of `text` on a single line (newlines and tabs
/// become spaces), as used by the outline preview and the process fold.
pub(crate) fn flatten(text: &str, limit: usize) -> String {
    let mut out = String::new();
    for ch in text.chars().take(limit) {
        match ch {
            '\n' | '\r' | '\t' => out.push(' '),
            _ => out.push(ch),
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(role: MessageRole, text: &str) -> Numbered {
        Numbered {
            turn: 0,
            message: Message {
                role,
                text: text.to_string(),
                ts: None,
            },
        }
    }

    #[test]
    fn grouping_keeps_source_order_and_turn_numbers() {
        let mut lines = vec![
            msg(MessageRole::Assistant, "leading"),
            msg(MessageRole::User, "q1"),
            msg(MessageRole::Assistant, "a1a"),
            msg(MessageRole::Assistant, "a1b"),
            msg(MessageRole::User, "q2"),
            msg(MessageRole::Assistant, "a2"),
        ];
        for (i, line) in lines.iter_mut().enumerate() {
            line.turn = match i {
                0 => 0,
                1..=3 => 1,
                _ => 2,
            };
        }
        let turns = group(lines);
        assert_eq!(turns.len(), 3);
        assert_eq!(turns[0].number, 0);
        assert!(turns[0].user.is_none());
        assert_eq!(turns[0].assistants.len(), 1);
        assert_eq!(turns[1].user.as_ref().unwrap().text, "q1");
        assert_eq!(turns[1].assistants.len(), 2);
        assert_eq!(turns[2].user.as_ref().unwrap().text, "q2");
        assert_eq!(turns[2].assistants.len(), 1);
    }

    #[test]
    fn flatten_bounds_and_scrubs_control_whitespace() {
        assert_eq!(flatten("a\nb\tc", 10), "a b c");
        assert_eq!(flatten(&"x".repeat(100), 5), "xxxxx");
        assert_eq!(flatten("  pad  ", 10), "pad");
    }
}
