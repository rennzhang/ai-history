use super::*;

/// One candidate rendering of a `--budget` transcript: the pieces to print
/// and how big the whole stdout is — every line's newline counted, and the
/// diagnostic line included in the totals it reports.
pub(super) struct Layout {
    pub(super) head: String,
    pub(super) note: String,
    pub(super) placeholder: String,
    pub(super) blocks: String,
    chars: usize,
}

pub(super) fn transcript_layout(
    meta: &Meta,
    turns: &[RenderedTurn],
    total_turns: usize,
    opts: &Options,
) -> Layout {
    let content_chars: Vec<usize> = turns.iter().map(RenderedTurn::chars).collect();
    let total_chars: usize = content_chars.iter().sum();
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

    let trimmed_last = last_message(&turns[last_index], opts);

    let header_text = |first_turn: usize, shown: usize| -> String {
        let header = marks::meta_header(
            &meta.short_id,
            &meta.agent,
            &meta.modified_at,
            first_turn..=last_number,
            total_turns,
            shown,
            total_chars,
        );
        let header = sanitize_for_display(&header);
        match opts.fmt {
            Fmt::Pretty => style(BOLD, &header, opts.color),
            Fmt::Md => header,
        }
    };
    let retrieve_range = |from: usize, to: usize| -> String { retrieve_command(meta, from, to) };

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

        let (chars, note) = budget_note(
            meta,
            opts.budget,
            base_chars,
            base_bytes,
            last_number,
            trim.then_some(trim_omitted),
        );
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
    loop {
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
    }
}

fn budget_note(
    meta: &Meta,
    budget: Option<usize>,
    base_chars: usize,
    base_bytes: usize,
    last_number: usize,
    omitted: Option<usize>,
) -> (usize, String) {
    let retrieve_turn = |turn: usize| -> String {
        let target = &meta.target;
        format!("ai-history get {target} --turn {turn} --full")
    };
    // Both omissions are named when both happened: the dropped turns (the
    // placeholder) and the newest turn cut down to its last message.
    let note_text = |exceeded: bool, chars: usize, bytes: usize| -> String {
        let mut lines: Vec<String> = Vec::new();
        if let Some(trim_omitted) = omitted {
            lines.push(marks::budget_trim_line(
                last_number,
                trim_omitted,
                &retrieve_turn(last_number),
            ));
        }
        if exceeded && let Some(budget) = budget {
            lines.push(marks::budget_exceeded_line(
                chars,
                budget,
                bytes,
                "single_message_exceeds_budget",
                chars.saturating_sub(budget),
            ));
        }
        if lines.is_empty() {
            String::new()
        } else {
            format!("{}\n\n", lines.join("\n"))
        }
    };
    let mut chars = base_chars;
    let mut bytes = base_bytes;
    let mut exceeded = budget.is_some_and(|budget| chars > budget);
    for _ in 0..6 {
        let note = note_text(exceeded, chars, bytes);
        let next_chars = base_chars + note.chars().count();
        let next_bytes = base_bytes + note.len();
        let next_exceeded = budget.is_some_and(|budget| next_chars > budget);
        if next_chars == chars && next_bytes == bytes && next_exceeded == exceeded {
            break;
        }
        chars = next_chars;
        bytes = next_bytes;
        exceeded = next_exceeded;
    }
    let note = note_text(exceeded, chars, bytes);
    (chars, note)
}

fn last_message(turn: &RenderedTurn, opts: &Options) -> Option<(String, usize)> {
    // The fallback a newest turn that alone exceeds the budget forces: print
    // only its last message (already capped by `--max-chars`).
    turn.assistants
        .last()
        .map(|last| {
            let kept = RenderedTurn {
                number: turn.number,
                ts: turn.ts.clone(),
                user: None,
                assistants: vec![last.clone()],
            };
            let mut block = String::new();
            emit_turn(&mut block, &kept, opts);
            (block, turn.chars() - last.chars)
        })
        .filter(|(_, omitted)| *omitted > 0)
}
