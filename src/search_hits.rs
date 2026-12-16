//! Occurrence-oriented search. The session pipeline remains an early-exit
//! filter for list/get/resume; only this command enumerates all occurrences.
use std::io::IsTerminal;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::agents::entries::{RecordVisitor, SearchKind};
use crate::agents::{self, AgentPlugin};
use crate::cli::{Field, FilterArgs, MatchSearchArgs, SortOrder};
use crate::color::{self, BOLD, BOLD_YELLOW, CYAN, DIM};
use crate::location::Location;
use crate::output::escape_tsv_lossless;
use crate::pipeline::{self, PipelineParams};
use crate::resolver::ResolveOpts;

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct SearchHit {
    pub path: String,
    pub agent: String,
    pub project: String,
    pub id: String,
    pub modified_at: String,
    pub title: String,
    pub text_index: usize,
    pub match_start: usize,
    pub match_end: usize,
    pub snippet: String,
    pub kind: SearchKind,
    pub position: String,
    /// The session a passage belongs to, as one line:
    /// `<agent>  <project>  <modified_at>  <title>`. It is the heading of the
    /// block TTY output prints and the extra TSV column / JSON key, so a
    /// piped consumer can group by session without re-reading the fields.
    /// `serde(default)` keeps hits from an older remote host readable.
    #[serde(default)]
    pub context: String,
    // Private SSH transport metadata, omitted from ordinary JSON/TSV output.
    // Keep the original occurrence, rather than re-matching a truncated snippet
    // (which would break anchors, long matches and repeated words).
    #[serde(default, skip_serializing, rename = "_snippet_match")]
    pub snippet_match: Option<[usize; 2]>,
}

pub fn run(
    args: MatchSearchArgs,
    mut filter: FilterArgs,
    ia: &crate::cli::InteractiveArgs,
) -> Result<(), String> {
    if ia.interactive && (args.json || args.tsv || args.search_wire) {
        return Err("search -i cannot be combined with --json or --tsv".into());
    }
    if filter.prompt_only && args.kind.iter().any(|kind| *kind != SearchKind::User) {
        return Err("-p selects user text; do not combine it with other --kind values".into());
    }
    // The default kinds are the conversation itself (user and assistant
    // text): tool input/output are the noisiest, least often wanted records
    // and now need an explicit `--kind`. `-p` keeps meaning "user text only".
    let kinds = if filter.prompt_only {
        vec![SearchKind::User]
    } else if args.kind.is_empty() {
        vec![SearchKind::User, SearchKind::Assistant]
    } else {
        args.kind.clone()
    };
    // Prompt search now uses the same source fragments/positions as all-kind
    // search. Prefilter with the superset, not the legacy first-prompt reader.
    filter.prompt_only = false;
    if filter.raw_search {
        return Err(
            "search does not support --raw-search; use `ai-history list -q ... --raw-search` instead."
                .into(),
        );
    }
    if args.pattern.is_some() && filter.query.is_some() {
        return Err("Use either PATTERN or -q REGEX, not both".into());
    }
    let query = args
        .pattern
        .as_ref()
        .or(filter.query.as_ref())
        .filter(|q| !q.is_empty())
        .ok_or("search requires a non-empty PATTERN or -q REGEX")?
        .clone();
    let pattern = if filter.all_words {
        pipeline::compile_all_words_regex(&query)?
    } else {
        pipeline::compile_text_regex(&query)?
    };
    filter.query = Some(query.clone());
    // Validate remotes before doing local work. A failed/old remote is an error,
    // never a silently incomplete successful search.
    crate::remote::resolve_remotes(&filter.remote)?;
    let tokens: Vec<String> = query.split_whitespace().map(str::to_string).collect();
    let looks_like_regex = query.chars().any(|c| {
        matches!(
            c,
            '\\' | '.' | '^' | '$' | '*' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '|'
        )
    });
    let indexed =
        args.index && !looks_like_regex && (filter.all_words || tokens.len() == 1);
    if args.index && !indexed {
        eprintln!("[index] regex or multi-word query; scanning files instead");
    }
    if indexed {
        let hits = run_indexed(&args, &filter, &query, &tokens, &pattern, &kinds)?;
        return finish(hits, args, kinds, ia, &filter);
    }
    let params = PipelineParams {
        resolve_fields: vec![
            Field::Path,
            Field::Agent,
            Field::Project,
            Field::Id,
            Field::ModifiedAt,
            Field::Title,
        ],
        resolve_opts: ResolveOpts::new(&query, 500, 50).with_search_mode(filter.search_mode()),
        filters: filter.to_filters(),
        title_re: filter.title_regex()?,
        all_words: filter.all_words,
        since: filter.since_time()?,
        until: filter.until_time()?,
        query,
        search_mode: filter.search_mode(),
        sort_field: Field::ModifiedAt,
        sort_order: SortOrder::Desc,
        collect_limit: filter.scan,
        // A hit must point at the copy `get <id>` opens, or its date and its
        // position belong to a file the user cannot reach.
        canonical_first: true,
        running: filter.running,
        require_resume_cmd: false,
    };
    let mut sessions = pipeline::run_pipeline(&params)?.sessions;
    sessions.sort_by(|a, b| {
        b.fields
            .get(&Field::ModifiedAt)
            .cmp(&a.fields.get(&Field::ModifiedAt))
            .then_with(|| a.fields.get(&Field::Path).cmp(&b.fields.get(&Field::Path)))
    });
    let mut hits = Vec::new();
    for session in sessions {
        let remaining = if args.max_matches == 0 {
            usize::MAX
        } else {
            args.max_matches.saturating_sub(hits.len())
        };
        if remaining == 0 {
            break;
        }
        collect_session_hits(
            &session,
            &pattern,
            &kinds,
            remaining,
            args.snippet_length as usize,
            &mut hits,
        );
    }
    finish(hits, args, kinds, ia, &filter)
}
fn collect_session_hits(
    session: &crate::session::Session,
    pattern: &Regex,
    kinds: &[SearchKind],
    limit: usize,
    snippet_length: usize,
    hits: &mut Vec<SearchHit>,
) {
    let plugin = agents::find_plugin_for_path(&session.path);
    visit_typed_occurrences(
        &session.path,
        plugin,
        pattern,
        kinds,
        limit,
        &mut |index, kind, loc, text| {
            let (start, end) = (loc.start, loc.end);
            let field = |f| session.fields.get(&f).cloned().unwrap_or_default();
            let (snippet, snippet_match) = snippet(text, start, end, snippet_length);
            hits.push(SearchHit {
                path: field(Field::Path),
                agent: field(Field::Agent),
                project: field(Field::Project),
                id: field(Field::Id),
                modified_at: field(Field::ModifiedAt),
                title: field(Field::Title),
                text_index: index,
                match_start: start,
                match_end: end,
                snippet,
                kind,
                position: loc.to_string(),
                context: context_header(
                    &field(Field::Agent),
                    &field(Field::Project),
                    &field(Field::ModifiedAt),
                    &field(Field::Title),
                ),
                snippet_match,
            });
        },
    );
}

/// Search the disposable FTS cache: pick candidate files there, then run the
/// normal occurrence scan on those files only. Positions and snippets stay
/// identical to a full scan because the final match is still done on the file.
fn run_indexed(
    args: &MatchSearchArgs,
    filter: &FilterArgs,
    query: &str,
    tokens: &[String],
    pattern: &Regex,
    kinds: &[SearchKind],
) -> Result<Vec<SearchHit>, String> {
    let home = agents::common::canonical_home();
    let filters = filter.to_filters();
    let since = filter.since_time()?;
    let until = filter.until_time()?;

    // Files the current filters select. The cache is global, so this list is
    // also what scopes the query answer below.
    let files = {
        let params = PipelineParams {
            resolve_fields: vec![Field::Path],
            resolve_opts: ResolveOpts::new("", 0, 0),
            filters: filters.clone(),
            title_re: None,
            all_words: false,
            since,
            until,
            query: String::new(),
            search_mode: crate::cli::SearchMode::Text,
            sort_field: Field::ModifiedAt,
            sort_order: SortOrder::Desc,
            collect_limit: filter.scan,
            canonical_first: true,
            running: filter.running,
            require_resume_cmd: false,
        };
        pipeline::run_pipeline(&params)?
            .sessions
            .into_iter()
            .filter_map(|session| {
                let path = std::path::PathBuf::from(session.fields.get(&Field::Path)?);
                let mtime = std::fs::metadata(&path).ok()?.modified().ok()?;
                Some((path, mtime))
            })
            .collect::<Vec<_>>()
    };

    let mut conn = crate::fts::open()?;
    if args.reindex {
        eprintln!("[index] rebuilding {} files…", files.len());
    }
    let stats = crate::fts::sync(&mut conn, &files, &home, args.reindex, &mut |done, all| {
        if done % 1000 == 0 {
            eprintln!("[index] {done}/{all}");
        }
    })?;
    eprintln!(
        "[index] {} indexed, {} unchanged, {} pruned",
        stats.indexed, stats.skipped, stats.pruned
    );

    // The cache is global, so the query answer may reach past this run's scope.
    // One scan collects every matching record's metadata; texts are fetched
    // later, and only for records that end up printed.
    let mut by_path: std::collections::HashMap<String, Vec<crate::fts::IndexedRow>> =
        std::collections::HashMap::new();
    for row in crate::fts::match_rows(&conn, tokens)? {
        by_path.entry(row.path.clone()).or_default().push(row);
    }
    let opts = ResolveOpts::new(query, 500, 50).with_search_mode(filter.search_mode());
    let wanted = vec![
        Field::Path,
        Field::Agent,
        Field::Project,
        Field::Cwd,
        Field::Id,
        Field::ModifiedAt,
        Field::Title,
    ];
    // The cache holds record/fragment/fingerprint for user and assistant text
    // only. Any other kind still needs the file, so fall back to the scanner.
    let indexed = kinds
        .iter()
        .all(|k| matches!(k, SearchKind::User | SearchKind::Assistant));
    let times = crate::fts::file_modified_at(&conn)?;
    let mut candidates: Vec<(std::path::PathBuf, std::time::SystemTime, String)> = files
        .iter()
        .filter(|(_, mtime)| !since.is_some_and(|s| *mtime < s) && !until.is_some_and(|u| *mtime > u))
        .map(|(path, mtime)| {
            let key = path.to_string_lossy().to_string();
            let modified_at = times.get(&key).cloned().unwrap_or_default();
            (path.clone(), *mtime, modified_at)
        })
        .collect();
    // Newest session first, by the same key the scanner sorts on.
    candidates.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));

    let mut hits = Vec::new();
    for (path, mtime, _) in candidates {
        let remaining = if args.max_matches == 0 {
            usize::MAX
        } else {
            args.max_matches.saturating_sub(hits.len())
        };
        if remaining == 0 {
            break;
        }
        // Ask the cache first: resolving a session's fields means reading its
        // header, and most candidates never contribute a hit.
        let path_str = path.to_string_lossy().to_string();
        let mut rows = if indexed {
            by_path.remove(&path_str).unwrap_or_default()
        } else {
            Vec::new()
        };
        if indexed {
            if rows.is_empty() {
                continue;
            }
            rows.sort_by_key(|row| (row.record, row.fragment));
            rows.truncate(remaining.saturating_mul(8).max(64));
            let rowids: Vec<i64> = rows.iter().map(|row| row.rowid).collect();
            let texts = crate::fts::texts_for(&conn, &rowids)?;
            for (row, text) in rows.iter_mut().zip(texts) {
                row.text = text;
            }
        }
        let plugin = agents::find_plugin_for_path(&path);
        let fields = crate::resolver::resolve_fields_with_mmap(
            &path, plugin, mtime, &home, &wanted, &opts, None,
        );
        if !crate::cli::FieldFilter::matches_all(&filters, &fields) {
            continue;
        }
        let session = crate::session::Session { path, fields };
        if indexed {
            emit_indexed_hits(
                &session,
                rows,
                pattern,
                kinds,
                remaining,
                args.snippet_length as usize,
                &mut hits,
            );
        } else {
            collect_session_hits(
                &session,
                pattern,
                kinds,
                remaining,
                args.snippet_length as usize,
                &mut hits,
            );
        }
    }
    Ok(hits)
}

/// Answer hits from the cache alone. Positions and snippets are identical to a
/// file scan because the stored record text, record number and rolling
/// fingerprint are the same values the scanner would recompute.
#[allow(clippy::too_many_arguments)]
fn emit_indexed_hits(
    session: &crate::session::Session,
    rows: Vec<crate::fts::IndexedRow>,
    pattern: &Regex,
    kinds: &[SearchKind],
    limit: usize,
    snippet_length: usize,
    hits: &mut Vec<SearchHit>,
) {
    let field = |f| session.fields.get(&f).cloned().unwrap_or_default();
    let mut count = 0;
    for row in rows {
        if count >= limit {
            break;
        }
        if !kinds.is_empty() && !kinds.contains(&row.kind) {
            continue;
        }
        let (match_text, offset) = crate::title::strip_leading_injected(&row.text);
        for m in pattern.find_iter(match_text) {
            if count >= limit {
                break;
            }
            let (start, end) = (m.start() + offset, m.end() + offset);
            let loc = Location::new(row.record, row.fragment, start, end, &row.fingerprint);
            let (snippet, snippet_match) = snippet(&row.text, start, end, snippet_length);
            hits.push(SearchHit {
                path: field(Field::Path),
                agent: field(Field::Agent),
                project: field(Field::Project),
                id: field(Field::Id),
                modified_at: field(Field::ModifiedAt),
                title: field(Field::Title),
                text_index: row.ordinal,
                match_start: start,
                match_end: end,
                snippet,
                kind: row.kind,
                position: loc.to_string(),
                context: context_header(
                    &field(Field::Agent),
                    &field(Field::Project),
                    &field(Field::ModifiedAt),
                    &field(Field::Title),
                ),
                snippet_match,
            });
            count += 1;
        }
    }
}

fn finish(
    mut hits: Vec<SearchHit>,
    mut args: MatchSearchArgs,
    kinds: Vec<SearchKind>,
    ia: &crate::cli::InteractiveArgs,
    filter: &FilterArgs,
) -> Result<(), String> {
    args.kind = kinds;
    hits.extend(crate::remote::fetch_search_hits(&args, filter)?);
    // Stable sorting preserves source order inside each session. Paths also
    // distinguish sessions with equal ids on different hosts.
    hits.sort_by(|a, b| {
        b.modified_at
            .cmp(&a.modified_at)
            .then_with(|| a.path.cmp(&b.path))
            // Within one session, the user's own words rank above replies.
            .then_with(|| kind_rank(&a.kind).cmp(&kind_rank(&b.kind)))
            .then_with(|| a.text_index.cmp(&b.text_index))
            .then_with(|| a.match_start.cmp(&b.match_start))
    });
    if args.max_matches != 0 {
        hits.truncate(args.max_matches);
    }
    if ia.interactive {
        return crate::fuzzy::run_search_hits(&hits, ia, filter);
    }
    print_hits(&hits, &args);
    Ok(())
}


fn kind_rank(kind: &SearchKind) -> u8 {
    match kind {
        SearchKind::User => 0,
        SearchKind::Assistant => 1,
        _ => 2,
    }
}

type OccurrenceVisitor<'a> = dyn FnMut(usize, SearchKind, &Location, &str) + 'a;

pub(crate) fn visit_typed_occurrences(
    path: &std::path::Path,
    plugin: &dyn AgentPlugin,
    pattern: &Regex,
    kinds: &[SearchKind],
    limit: usize,
    visit: &mut OccurrenceVisitor<'_>,
) {
    let mut index = 0;
    let mut count = 0;
    plugin.iter_search_records(
        path,
        &mut RecordVisitor::new(&mut |record, fragment, kind, text, fingerprint| {
            index += 1;
            if !kinds.is_empty() && !kinds.contains(&kind) {
                return true;
            }
            // Harness instruction blocks are not user content: match against
            // the text after them, then add the offset back so positions and
            // snippets still refer to the original record.
            let (match_text, offset) = crate::title::strip_leading_injected(text);
            let mut location: Option<Location> = None;
            for m in pattern.find_iter(match_text) {
                if count >= limit {
                    return false;
                }
                let (start, end) = (m.start() + offset, m.end() + offset);
                let loc = location.get_or_insert_with(|| {
                    Location::new(record, fragment, start, end, fingerprint)
                });
                loc.start = start;
                loc.end = end;
                visit(index, kind, loc, text);
                count += 1;
                if count >= limit {
                    return false;
                }
            }
            true
        }),
    );
}

/// Bounded even when the regex itself matches megabytes. UTF-8 boundaries are
/// preserved. The Unicode ellipses are included in the character budget.
fn snippet(text: &str, start: usize, end: usize, limit: usize) -> (String, Option<[usize; 2]>) {
    let match_chars = text[start..end].chars().take(limit).count();
    let before = limit.saturating_sub(match_chars) / 2;
    let from = text[..start]
        .char_indices()
        .rev()
        .take(before)
        .last()
        .map_or(start, |(i, _)| i);
    let prefix = usize::from(from > 0);
    let available = limit.saturating_sub(prefix);
    let mut to = text[from..]
        .char_indices()
        .nth(available)
        .map_or(text.len(), |(i, _)| from + i);
    if to < text.len() && available > 0 {
        to = text[from..to]
            .char_indices()
            .next_back()
            .map_or(from, |(i, _)| from + i);
    }
    let mut result = String::new();
    if prefix > 0 {
        result.push('…');
    }
    result.push_str(&text[from..to]);
    if to < text.len() && result.chars().count() < limit {
        result.push('…');
    }
    let visible_end = end.min(to);
    let prefix_bytes = if from > 0 { '…'.len_utf8() } else { 0 };
    let matched = (start < visible_end).then(|| {
        [
            prefix_bytes + start - from,
            prefix_bytes + visible_end - from,
        ]
    });
    // Context and ellipses must never consume the entire occurrence budget.
    if matched.is_none() && start < end {
        let result: String = text[start..end].chars().take(limit).collect();
        let span = (!result.is_empty()).then_some([0, result.len()]);
        return (result, span);
    }
    (result, matched)
}

/// Session heading of one result block, shared by TTY output and the
/// `context` field. Session text is untrusted, so the parts are sanitized to
/// a single line first.
pub(crate) fn context_header(
    agent: &str,
    project: &str,
    modified_at: &str,
    title: &str,
) -> String {
    let part = crate::output::sanitize_for_display;
    crate::view::marks::context_header(&part(agent), &part(project), &part(modified_at), &part(title))
}

/// Shortest unambiguous id prefix printed in a result block.
const SHORT_ID_CHARS: usize = 8;

fn short_id(id: &str) -> String {
    if id.is_empty() {
        "-".to_string()
    } else {
        id.chars().take(SHORT_ID_CHARS).collect()
    }
}

/// The block's heading: the hit's own `context`, or the one built from its
/// fields when a caller constructed the hit without one.
fn heading(hit: &SearchHit) -> String {
    if hit.context.is_empty() {
        context_header(&hit.agent, &hit.project, &hit.modified_at, &hit.title)
    } else {
        hit.context.clone()
    }
}

/// What `ai-history get` needs to open this occurrence: the id when the
/// session has one, else the log path itself.
fn open_target(hit: &SearchHit) -> &str {
    if hit.id.is_empty() {
        &hit.path
    } else {
        &hit.id
    }
}

fn print_hits(hits: &[SearchHit], args: &MatchSearchArgs) {
    // An explicit `--format pretty` forces the blocks even when stdout is a
    // pipe; without it, piped output stays the machine-readable TSV.
    let pretty = !args.json
        && !args.tsv
        && (args.pretty || crate::pager::is_active() || std::io::stdout().is_terminal());
    let mut previous_path = None;
    for hit in hits {
        if args.json {
            if args.search_wire {
                let mut value = serde_json::to_value(hit).expect("SearchHit serialization");
                value["_snippet_match"] = serde_json::json!(hit.snippet_match);
                println!("{value}");
            } else {
                println!(
                    "{}",
                    serde_json::to_string(hit).expect("SearchHit serialization")
                );
            }
        } else if pretty {
            let new_session = previous_path != Some(hit.path.as_str());
            if previous_path.is_some() && (new_session || args.verbose) {
                println!();
            }
            print!(
                "{}",
                pretty_hit(hit, new_session, color::use_color(), args.verbose)
            );
            previous_path = Some(hit.path.as_str());
        } else {
            println!(
                "{}",
                [
                    hit.path.clone(),
                    hit.agent.clone(),
                    hit.project.clone(),
                    hit.id.clone(),
                    hit.text_index.to_string(),
                    hit.match_start.to_string(),
                    hit.match_end.to_string(),
                    hit.snippet.clone(),
                    hit.kind.as_str().to_string(),
                    hit.position.clone(),
                    hit.context.clone()
                ]
                .iter()
                .map(|v| escape_tsv_lossless(v))
                .collect::<Vec<_>>()
                .join("\t")
            );
        }
    }
}

/// Style only sanitized terminal text. Keep escape sequences out of structured
/// output and make layout equally usable when color is disabled.
///
/// One block per session, one three-line block per occurrence:
/// ```
/// agent  project  modified_at  title
///   short-id · kind · snippet
///   └ 展开：ai-history get <id> --at <position> -C 3
/// ```
fn pretty_hit(hit: &SearchHit, new_session: bool, colored: bool, verbose: bool) -> String {
    use std::fmt::Write;
    let style = |code: &str, text: &str| {
        color::colorize(if colored { code } else { "" }, &display_text(text))
    };
    let mut out = String::new();
    if new_session {
        // Keep the source host visible even when the full log path is hidden.
        let origin = crate::remote::parse_remote_path(&hit.path)
            .map(|(remote, _)| format!("  remote:{}", remote.name))
            .unwrap_or_default();
        writeln!(
            out,
            "{}{}",
            style(&format!("{BOLD}{CYAN}"), &heading(hit)),
            style(DIM, &origin)
        )
        .unwrap();
        writeln!(out).unwrap();
    }
    // The snippet carries its own highlight escapes, so it is appended after
    // the styled label instead of being wrapped in it.
    let label = format!("{} · {}", short_id(&hit.id), hit.kind.as_str());
    if hit.snippet.is_empty() {
        writeln!(out, "  {}", style(DIM, &label)).unwrap();
    } else {
        writeln!(
            out,
            "  {}{}{}",
            style(DIM, &label),
            style(DIM, " · "),
            highlighted_snippet(&hit.snippet, hit.snippet_match, colored)
        )
        .unwrap();
    }
    if verbose {
        writeln!(out, "  {}", style(DIM, &hit.path)).unwrap();
        writeln!(
            out,
            "  {}",
            style(
                DIM,
                &format!(
                    "text #{}  bytes {}..{}",
                    hit.text_index, hit.match_start, hit.match_end
                )
            )
        )
        .unwrap();
    }
    writeln!(
        out,
        "  {}",
        style(
            DIM,
            &crate::view::marks::expand_hint(open_target(hit), &hit.position)
        )
    )
    .unwrap();
    out
}

fn highlighted_snippet(text: &str, span: Option<[usize; 2]>, colored: bool) -> String {
    if colored {
        // Remote data may be old or malformed. Never slice unchecked offsets
        // and never guess the match by searching a truncated excerpt again.
        if let Some([start, end]) = span {
            if start < end {
                if let (Some(before), Some(matched), Some(after)) =
                    (text.get(..start), text.get(start..end), text.get(end..))
                {
                    return format!(
                        "{}{}{}",
                        display_text(before),
                        color::colorize(BOLD_YELLOW, &display_text(matched)),
                        display_text(after)
                    );
                }
            }
        }
    }
    display_text(text)
}

// Session content is untrusted terminal input. Do not execute embedded escape
// sequences or allow newlines to masquerade as another result/header.
pub(crate) fn display_text(s: &str) -> String {
    s.chars()
        .flat_map(|c| {
            if c.is_control() {
                c.escape_default().collect::<Vec<_>>()
            } else {
                vec![c]
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_tracks_the_original_occurrence_and_clipped_unicode_match() {
        let (text, span) = snippet("needle NEEDLE", 7, 13, 100);
        assert_eq!(
            highlighted_snippet(&text, span, true),
            format!("needle {BOLD_YELLOW}NEEDLE{}", color::RESET)
        );
        assert_eq!(highlighted_snippet(&text, span, false), text);
        // A regex anchored at the start/end of the original text would not
        // match this ellipsis-truncated excerpt if it were searched again.
        let source = "認証あいうえお";
        let (text, span) = snippet(source, 0, source.len(), 4);
        assert_eq!(text, "認証あ…");
        assert_eq!(
            highlighted_snippet(&text, span, true),
            format!("{BOLD_YELLOW}認証あ{}…", color::RESET)
        );
        let source = "前".repeat(100) + "認証";
        let (text, span) = snippet(&source, 300, 306, 8);
        let [start, end] = span.unwrap();
        assert_eq!(&text[start..end], "認証");
        assert!(text.starts_with('…'));
        assert_eq!(snippet("abc", 0, 0, 3).1, None);
        for limit in 1..10 {
            let (text, span) = snippet(&source, 300, 306, limit);
            if let Some([start, end]) = span {
                assert!(text.get(start..end).is_some());
                assert!("認証".starts_with(&text[start..end]));
            }
        }
    }

    #[test]
    fn remote_highlight_ranges_are_checked_and_control_text_is_escaped() {
        for span in [
            None,
            Some([2, 1]),
            Some([0, 99]),
            Some([1, 3]),
            Some([0, 0]),
        ] {
            assert_eq!(highlighted_snippet("認証", span, true), "認証");
        }
        let source = "a\x1b[31m\nb";
        assert_eq!(
            highlighted_snippet(source, Some([1, 7]), true),
            format!("a{BOLD_YELLOW}\\u{{1b}}[31m\\n{}b", color::RESET)
        );
    }

    #[test]
    fn terminal_layout_and_private_wire_metadata_preserve_public_json() {
        let value = serde_json::json!({"path":"/tmp/a", "agent":"claude", "project":"app",
            "id":"one", "modified_at":"2026-09-28 12:00", "title":"Find auth",
            "text_index":1, "match_start":0, "match_end":6, "snippet":"needle",
            "kind":"user", "position":"test-position", "_snippet_match":[0,6]});
        let hit: SearchHit = serde_json::from_value(value).unwrap();
        // A heading is built from the fields when the hit carries no context.
        assert_eq!(hit.context, "");
        let colored = pretty_hit(&hit, true, true, false);
        assert!(
            colored.starts_with(&format!(
                "{BOLD}{CYAN}claude  app  2026-09-28 12:00  Find auth{}",
                color::RESET
            )),
            "{colored:?}"
        );
        assert!(colored.contains(&format!("\n  {DIM}one · user")));
        assert!(colored.contains(&format!("{BOLD_YELLOW}needle")));
        assert!(!colored.contains("bytes"));
        assert!(!colored.contains("/tmp/a"));
        assert!(colored.contains("└ 展开：ai-history get one --at test-position -C 3"));
        let plain = pretty_hit(&hit, true, false, false);
        assert!(!plain.contains('\x1b'));
        assert!(plain.starts_with("claude  app  2026-09-28 12:00  Find auth\n"));
        assert!(plain.contains("\n  one · user · needle\n"));
        assert!(plain.contains("\n  └ 展开：ai-history get one --at test-position -C 3\n"));
        let verbose = pretty_hit(&hit, true, false, true);
        assert!(verbose.contains("\n  /tmp/a\n"));
        assert!(verbose.contains("\n  text #1  bytes 0..6\n"));
        assert!(verbose.contains("\n  └ 展开：ai-history get one --at test-position -C 3\n"));
        let styled_verbose = pretty_hit(&hit, true, true, true);
        assert!(styled_verbose.contains(&format!("{DIM}text #1  bytes 0..6")));
        assert!(!pretty_hit(&hit, false, true, false).contains("claude  app"));
        // A hit whose session has no id opens by its log path.
        let by_path: SearchHit = serde_json::from_value(
            serde_json::json!({"path":"/tmp/b", "agent":"codex", "project":"app",
            "id":"", "modified_at":"2026-09-28 12:00", "title":"",
            "text_index":1, "match_start":0, "match_end":6, "snippet":"needle",
            "kind":"user", "position":"test-position"}),
        )
        .unwrap();
        let by_path = pretty_hit(&by_path, true, false, false);
        assert!(by_path.contains("└ 展开：ai-history get /tmp/b --at test-position -C 3"));
        assert!(by_path.contains("\n  - · user · needle\n"));
        let public = serde_json::to_value(&hit).unwrap();
        assert!(public.get("_snippet_match").is_none());
        assert_eq!(public.as_object().unwrap().len(), 13);
        assert_eq!(public["context"], serde_json::json!(""));
    }

    #[test]
    fn snippets_are_unicode_safe_and_bounded_even_for_long_matches() {
        let text = "前置き認証あいうえお後ろ";
        let start = text.find("認証").unwrap();
        for limit in 1..30 {
            for end in [start, start + "認証".len(), text.len()] {
                let (s, _) = snippet(text, start, end, limit);
                assert!(s.chars().count() <= limit, "{s:?} at {limit}");
            }
        }
        for (text, start, end) in [("abcNEEDLExyz", 3, 9), ("前認証後", 3, 9)] {
            for limit in 1..=2 {
                let (s, span) = snippet(text, start, end, limit);
                assert_eq!(s, text[start..end].chars().take(limit).collect::<String>());
                assert_eq!(span, Some([0, s.len()]));
                assert!(s.chars().count() <= limit);
            }
        }
        for (text, start, end) in [("abcdXefgh", 4, 5), ("前前前前認後後後後", 12, 15)] {
            for limit in 1..=12 {
                let (s, span) = snippet(text, start, end, limit);
                let [a, b] = span.expect("nonempty match must remain visible");
                assert_eq!(&s[a..b], &text[start..end]);
                assert!(s.chars().count() <= limit);
            }
        }
        assert_eq!(snippet("needle", 0, 6, 20).0, "needle");
        assert_eq!(
            snippet(&"x".repeat(1_000_000), 0, 1_000_000, 10).0,
            "xxxxxxxxx…"
        );
        assert_eq!(display_text("a\x1b[31m\nb"), "a\\u{1b}[31m\\nb");
    }
}
