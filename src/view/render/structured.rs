//! JSON Lines transcripts and outline rendering.
use super::*;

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
struct JsonDiagnostic<'a> {
    meta: &'a Meta,
    budget: usize,
    dropped: Option<(usize, usize, usize)>,
    trimmed: Option<(usize, usize)>,
    window: String,
}
impl JsonDiagnostic<'_> {
    fn render(&self, chars: usize, bytes: usize) -> String {
        let target = &self.meta.target;
        let budget = self.budget;
        let exceeded = chars > budget;
        let over_by = chars.saturating_sub(budget);
        let dropped = self.dropped;
        let trimmed = self.trimmed;
        let retrieve = dropped.map(|(from, to, _)| retrieve_command(self.meta, from, to));
        let reason = if exceeded {
            Some("single_message_exceeds_budget")
        } else if trimmed.is_some() {
            Some("turn_trimmed_to_last_message")
        } else {
            None
        };
        let mut object = serde_json::Map::new();
        object.insert("type".into(), "diagnostic".into());
        object.insert("budget".into(), budget.into());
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
        object.insert("window".into(), self.window.as_str().into());
        serde_json::Value::Object(object).to_string()
    }

    fn measured(&self, base_chars: usize, base_bytes: usize) -> (usize, String) {
        let budget = self.budget;
        // The diagnostic reports the totals it is part of, so its own width is
        // resolved together with them.
        let mut chars = base_chars;
        let mut bytes = base_bytes;
        let mut exceeded = chars > budget;
        for _ in 0..6 {
            let note = self.render(chars, bytes);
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
        let diagnostic = if self.dropped.is_some() || self.trimmed.is_some() || exceeded {
            self.render(chars, bytes)
        } else {
            String::new()
        };
        (chars, diagnostic)
    }
}

fn json_window(
    path: &Path,
    window: Window,
    opts: &Options,
) -> Result<(Vec<Numbered>, Option<usize>), String> {
    // Compressed chains require a forward scan. Keep only the requested
    // window with its turn numbers so truncation never forces a second decode.
    let streamed = agents::find_plugin_for_path(path).has_compressed_segment(path);
    let messages = if streamed {
        Vec::new()
    } else {
        turn::collect_window(path, window)
    };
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
    let needs_turns = streamed
        || opts.budget.is_some()
        || range.is_some()
        || (!opts.full
            && messages
                .iter()
                .any(|m| turn::char_count(&m.text) > opts.max_chars));
    let total_turns;
    let lines: Vec<Numbered> = if needs_turns || target_turn.is_some() {
        let transcript = compressed::checked_read(|| turn::collect(path, window))?;
        if let Some(target) = target_turn
            && transcript.lines.is_empty()
        {
            return Err(turn::invalid_turn(target, transcript.total_turns));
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
    Ok((lines, total_turns))
}

type JsonTurn = (usize, Vec<(String, usize)>);

/// Render the transcript as JSON Lines: one message object per line, with the
/// body capped and the omission reported structurally. `--budget` drops whole
/// turns from the old end here too, exactly like the human-readable formats;
/// when it had to (or could not honour the cap) one diagnostic object with
/// `"type":"diagnostic"` leads the stream. Fails only for a turn window
/// outside the session.
pub(crate) fn render_json(path: &Path, window: Window, opts: &Options) -> Result<(), String> {
    let (lines, total_turns) = json_window(path, window, opts)?;
    // Group the window into whole turns (consecutive messages sharing a turn
    // number); records before the first user message form the leading group.
    // Each printed line's newline counts toward the size, because it is part
    // of the stdout the caller receives.
    let mut groups: Vec<JsonTurn> = Vec::new();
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
    let Some(budget) = opts.budget else {
        for (_, members) in &groups {
            for (line, _) in members {
                println!("{line}");
            }
        }
        return Ok(());
    };

    print_budgeted_json(path, &groups, total_turns, budget);
    Ok(())
}
fn print_budgeted_json(
    path: &Path,
    groups: &[JsonTurn],
    total_turns: Option<usize>,
    budget: usize,
) {
    let rendered: Vec<(usize, usize, usize)> = groups
        .iter()
        .map(|(_, members)| {
            let chars: usize = members
                .iter()
                .map(|(line, _)| line.chars().count() + 1)
                .sum();
            let bytes: usize = members.iter().map(|(line, _)| line.len() + 1).sum();
            (chars, bytes, members.iter().map(|(_, body)| *body).sum())
        })
        .collect();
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
            let omitted = rendered[last_index].2 - members.last().map_or(0, |(_, body)| *body);
            (kept, omitted)
        })
        .filter(|(_, omitted)| *omitted > 0);

    // A candidate drop state: the stream it prints and its real size, with the
    // diagnostic line counted in the totals it reports.
    let layout = |start: usize, trim: bool| -> (usize, String) {
        let dropped = (start > 0).then(|| {
            (
                groups[0].0.max(1),
                groups[start - 1].0.max(1),
                rendered[..start]
                    .iter()
                    .map(|(_, _, body)| *body)
                    .sum::<usize>(),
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

        JsonDiagnostic {
            meta: &meta,
            budget,
            dropped,
            trimmed,
            window,
        }
        .measured(base_chars, base_bytes)
    };

    let mut start = 0usize;
    let mut trim = false;
    let diagnostic = loop {
        let (chars, diagnostic) = layout(start, trim);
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
) -> Result<(), String> {
    let rows = compressed::checked_read(|| turn::outline(path))?;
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
        return Ok(());
    }
    if shown.is_empty() {
        return Ok(());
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
    let header = sanitize_for_display(&header);
    match fmt {
        Fmt::Md => println!("{header}"),
        Fmt::Pretty => println!("{}", style(BOLD, &header, color::use_color())),
    }
    println!();
    for row in shown {
        let line = marks::outline_line(row, roles);
        let line = sanitize_for_display(&line);
        match fmt {
            Fmt::Md => println!("- {line}"),
            Fmt::Pretty => println!("{line}"),
        }
    }
    Ok(())
}
