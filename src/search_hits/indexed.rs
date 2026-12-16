//! Merge cached hits with direct scans of sessions that must stay out of SQLite.
use super::*;
use std::path::PathBuf;
use std::time::SystemTime;

const HIT_FIELDS: &[Field] = &[
    Field::Path,
    Field::Agent,
    Field::Project,
    Field::Cwd,
    Field::Id,
    Field::ParentId,
    Field::ModifiedAt,
    Field::Title,
];

fn selected_files(filter: &FilterArgs) -> Result<Vec<(PathBuf, SystemTime)>, String> {
    let params = PipelineParams {
        resolve_fields: vec![Field::Path],
        resolve_opts: ResolveOpts::new("", 0, 0),
        filters: filter.to_filters(),
        title_re: filter.title_regex()?,
        all_words: false,
        since: filter.since_time()?,
        until: filter.until_time()?,
        query: String::new(),
        search_mode: crate::cli::SearchMode::Text,
        sort_field: Field::ModifiedAt,
        sort_order: SortOrder::Desc,
        collect_limit: filter.scan,
        canonical_first: true,
        running: filter.running,
        require_resume_cmd: false,
    };
    Ok(pipeline::run_pipeline(&params)?
        .sessions
        .into_iter()
        .filter_map(|session| {
            let path = session.path;
            let mtime = agents::find_plugin_for_path(&path).session_mtime(&path)?;
            Some((path, mtime))
        })
        .collect())
}

pub(super) fn run_indexed(
    args: &MatchSearchArgs,
    filter: &FilterArgs,
    query: &str,
    tokens: &[String],
    pattern: &Regex,
    kinds: &[SearchKind],
) -> Result<Vec<SearchHit>, String> {
    let home = agents::common::canonical_home();
    let filters = filter.to_filters();
    let files = selected_files(filter)?;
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

    // Keep rowids and their texts in one snapshot even if a concurrent
    // rebuild reuses the same rowids.
    let conn = conn
        .transaction()
        .map_err(|e| format!("read search index: {e}"))?;
    // The cache is global, so the query answer may reach past this run's scope.
    // One scan collects every matching record's metadata; texts are fetched
    // later, and only for records that end up printed.
    let mut by_path: std::collections::HashMap<String, Vec<crate::fts::IndexedRow>> =
        std::collections::HashMap::new();
    for row in crate::fts::match_rows(&conn, tokens)? {
        if kinds.is_empty() || kinds.contains(&row.kind) {
            by_path.entry(row.path.clone()).or_default().push(row);
        }
    }
    let opts = ResolveOpts::new(query, 500, 50).with_search_mode(filter.search_mode());
    // The cache holds record/fragment/fingerprint for user and assistant text
    // only. Any other kind still needs the file, so fall back to the scanner.
    let indexed = kinds
        .iter()
        .all(|k| matches!(k, SearchKind::User | SearchKind::Assistant));
    let times = crate::fts::file_modified_at(&conn)?;
    let mut candidates = Vec::with_capacity(files.len());
    for (path, mtime) in files {
        let streamed = stats.streamed.contains(&path);
        let date = if streamed {
            agents::find_plugin_for_path(&path).resolve_date(&path, mtime)
        } else {
            times.get(path.to_string_lossy().as_ref()).cloned()
        };
        candidates.push((path, mtime, date.unwrap_or_default(), indexed && !streamed));
    }
    // Newest session first, by the same key the scanner sorts on.
    candidates.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));

    let mut hits = Vec::new();
    for (path, mtime, _, indexed) in candidates {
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
        let rows = if indexed {
            let Some(rows) = by_path.remove(&path_str) else {
                continue;
            };
            Some(rows)
        } else {
            None
        };
        let plugin = agents::find_plugin_for_path(&path);
        let fields = crate::resolver::resolve_fields_with_mmap(
            &path, plugin, mtime, &home, HIT_FIELDS, &opts, None,
        );
        if !crate::cli::FieldFilter::matches_all(&filters, &fields) {
            continue;
        }
        let session = crate::session::Session { path, fields };
        if let Some(rows) = rows {
            collect_indexed_hits(
                &conn,
                &session,
                rows,
                pattern,
                remaining,
                args.snippet_length as usize,
                &mut hits,
            )?;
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

// FTS matches may be confined to injected instructions. Fetch one batch of
// text at a time and count only occurrences that survive the normal filters.
fn collect_indexed_hits(
    conn: &rusqlite::Connection,
    session: &crate::session::Session,
    mut rows: Vec<crate::fts::IndexedRow>,
    pattern: &Regex,
    limit: usize,
    snippet_length: usize,
    hits: &mut Vec<SearchHit>,
) -> Result<(), String> {
    rows.sort_by_key(|row| (row.record, row.fragment));
    let mut pending = rows.into_iter();
    let target = hits.len().saturating_add(limit);
    while hits.len() < target && !pending.as_slice().is_empty() {
        let mut batch: Vec<_> = pending.by_ref().take(64).collect();
        let rowids: Vec<_> = batch.iter().map(|row| row.rowid).collect();
        let texts = crate::fts::texts_for(conn, &rowids)?;
        if texts.len() != batch.len() {
            return Err("Search index changed while reading results. Retry the search.".into());
        }
        for (row, text) in batch.iter_mut().zip(texts) {
            row.text = text;
        }
        emit_indexed_hits(session, batch, pattern, target, snippet_length, hits);
    }
    Ok(())
}

/// Answer hits from the cache alone. Positions and snippets are identical to a
/// file scan because the stored record text, record number and rolling
/// fingerprint are the same values the scanner would recompute.
fn emit_indexed_hits(
    session: &crate::session::Session,
    rows: Vec<crate::fts::IndexedRow>,
    pattern: &Regex,
    target: usize,
    snippet_length: usize,
    hits: &mut Vec<SearchHit>,
) {
    let field = |f| session.fields.get(&f).cloned().unwrap_or_default();
    for row in rows {
        let (match_text, offset) = crate::title::strip_leading_injected(&row.text);
        for m in pattern.find_iter(match_text) {
            let (start, end) = (m.start() + offset, m.end() + offset);
            let loc = Location::new(row.record, row.fragment, start, end, &row.fingerprint);
            let (snippet, snippet_match) = snippet(&row.text, start, end, snippet_length);
            hits.push(SearchHit {
                path: field(Field::Path),
                agent: field(Field::Agent),
                project: field(Field::Project),
                id: field(Field::Id),
                child: session
                    .fields
                    .get(&Field::ParentId)
                    .is_some_and(|id| !id.is_empty()),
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
            if hits.len() >= target {
                return;
            }
        }
    }
}
