//! Read expensive rollouts in date order, stopping only after the requested
//! number of actual occurrences has been found.
use super::*;
use crate::session::Session;
use rayon::prelude::*;
use std::sync::LazyLock;

/// Both Codex and OMP store message bodies in an object with a role.
/// A Unicode escape can hide any part of a JSON key or value.
fn may_hold_message(line: &[u8]) -> bool {
    static ROLE: LazyLock<memchr::memmem::Finder<'static>> =
        LazyLock::new(|| memchr::memmem::Finder::new(br#""role""#));
    ROLE.find(line).is_some() || memchr::memmem::find(line, br"\u").is_some()
}

/// Check only the requested kinds. Tool output alone can match a query in
/// hundreds of files. The location pass must still see those tools to
/// preserve record numbers and prefix fingerprints.
fn matches(
    session: &Session,
    pattern: &Regex,
    kinds: &[SearchKind],
    candidate: &agents::CandidateLine<'_>,
) -> bool {
    let plugin = agents::find_plugin_for_path(&session.path);
    let Some(read) = plugin.candidate_reader() else {
        return true; // Already checked by the pipeline.
    };
    read(&session.path, candidate, &|kind, text| {
        !text.is_empty()
            && kinds.contains(&kind)
            && pattern.is_match(crate::title::strip_leading_injected(text).0)
    })
}

pub(super) fn search(
    params: &PipelineParams,
    pattern: &Regex,
    kinds: &[SearchKind],
    args: &MatchSearchArgs,
) -> Result<Vec<SearchHit>, String> {
    let pipeline::PipelineResult {
        mut sessions,
        query_prefilter,
    } = pipeline::run_pipeline_deferring(params, true)?;
    sessions.sort_by(|a, b| {
        b.fields
            .get(&Field::ModifiedAt)
            .cmp(&a.fields.get(&Field::ModifiedAt))
            .then_with(|| a.fields.get(&Field::Path).cmp(&b.fields.get(&Field::Path)))
    });
    let messages_only = kinds
        .iter()
        .all(|k| matches!(k, SearchKind::User | SearchKind::Assistant));
    let candidate = |line: &[u8]| {
        (!messages_only || may_hold_message(line))
            && query_prefilter
                .as_ref()
                .is_none_or(|filter| filter.may_match(line))
    };
    let limit = if args.max_matches == 0 {
        usize::MAX
    } else {
        args.max_matches
    };
    let mut hits = Vec::new();
    // A small first batch covers frequent queries. For a rare term, keep
    // the rest together so Rayon can distribute unevenly sized archives.
    let recent_count = if args.max_matches == 0 { 0 } else { 64 };
    let (recent, older) = sessions.split_at(sessions.len().min(recent_count));
    for batch in [recent, older] {
        // Start the largest archives first. Restore the exact session order
        // before applying any limit, regardless of worker completion order.
        let mut work: Vec<_> = batch.iter().enumerate().collect();
        work.sort_by_cached_key(|(_, session)| {
            let path = &session.path;
            let chained = agents::find_plugin_for_path(path).search_spans_files(path);
            let size = path.metadata().map_or(0, |meta| meta.len());
            std::cmp::Reverse((chained, size))
        });
        let mut candidates: Vec<_> = work
            .into_iter()
            .par_bridge()
            .filter(|(_, session)| matches(session, pattern, kinds, &candidate))
            .collect();
        candidates.sort_unstable_by_key(|(index, _)| *index);
        for (_, session) in candidates {
            collect_session_hits(
                session,
                pattern,
                kinds,
                limit - hits.len(),
                args.snippet_length as usize,
                &mut hits,
            );
            if hits.len() == limit {
                return Ok(hits);
            }
        }
    }
    Ok(hits)
}
