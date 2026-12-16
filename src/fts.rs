//! Disposable FTS index for `search --index`.
//!
//! This is a cache, not a second source of truth: it stores only user/assistant
//! text plus the `(path, mtime, size)` cursor needed for incremental updates.
//! Deleting `~/.ai-history/fts.db` loses nothing; the next run rebuilds it.
//!
//! The cache is global: one row set for every session file ever indexed, with
//! no scope partitioning. Narrowing the scope (`-cwd`, filters) is done by
//! intersecting the query result with the scope's file list, so switching
//! scope never rebuilds anything.
//!
//! Trigram tokenization handles substring queries for words of 3+ characters.
//! Shorter tokens (common in Chinese, e.g. 限流) fall back to a `LIKE` scan of
//! the indexed text, which still avoids re-parsing the original files.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};

use crate::agents::entries::{RecordVisitor, SearchKind};
use crate::agents::{self};
use crate::resolver::ResolveOpts;

pub fn db_path() -> PathBuf {
    agents::common::canonical_home().join(".ai-history/fts.db")
}

pub fn open() -> Result<Connection, String> {
    let path = db_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let conn = Connection::open(&path).map_err(|e| format!("open {}: {e}", path.display()))?;
    // Columns beyond `text` exist so a hit can be answered without reopening
    // the session file: `record`/`fragment`/`fingerprint` are exactly what a
    // position string needs, and the fingerprint is a rolling hash over every
    // preceding record, so it cannot be recomputed from a byte offset alone.
    let stale: bool = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'msg'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .map_err(|e| format!("inspect {}: {e}", path.display()))?
        > 0;
    if stale {
        let columns: Vec<String> = {
            let mut stmt = conn
                .prepare("SELECT name FROM pragma_table_info('msg')")
                .map_err(|e| format!("inspect msg: {e}"))?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| format!("inspect msg: {e}"))?;
            rows.map(|row| row.map_err(|e| format!("inspect msg: {e}")))
                .collect::<Result<_, _>>()?
        };
        let file_columns: Vec<String> = {
            let mut stmt = conn
                .prepare("SELECT name FROM pragma_table_info('files')")
                .map_err(|e| format!("inspect files: {e}"))?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| format!("inspect files: {e}"))?;
            rows.map(|row| row.map_err(|e| format!("inspect files: {e}")))
                .collect::<Result<_, _>>()?
        };
        let current = ["ordinal", "fingerprint"]
            .iter()
            .all(|name| columns.iter().any(|column| column == name))
            && file_columns.iter().any(|column| column == "modified_at");
        if !current {
            // Older cache: it cannot answer hits or order them, so rebuild.
            conn.execute_batch(
                "DROP TABLE IF EXISTS msg; DROP TABLE IF EXISTS files; DROP TABLE IF EXISTS bi;",
            )
            .map_err(|e| format!("drop old cache: {e}"))?;
        }
    }
    let had_bigrams: bool = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'bi'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .map_err(|e| format!("inspect bi: {e}"))?
        > 0;
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA synchronous=NORMAL;
         PRAGMA busy_timeout=10000;
         CREATE TABLE IF NOT EXISTS meta(
             key TEXT PRIMARY KEY,
             value TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS files(
             path TEXT PRIMARY KEY,
             mtime INTEGER NOT NULL,
             size INTEGER NOT NULL,
             modified_at TEXT NOT NULL DEFAULT ''
         );
         CREATE VIRTUAL TABLE IF NOT EXISTS msg USING fts5(
             path UNINDEXED,
             session_id UNINDEXED,
             record UNINDEXED,
             fragment UNINDEXED,
             ordinal UNINDEXED,
             kind UNINDEXED,
             fingerprint UNINDEXED,
             text,
             tokenize='trigram'
         );
         -- Two-character Chinese words are the most common query shape, and
         -- trigram needs three characters. detail=none keeps only doc-level
         -- postings, which is all a contains-this-record answer needs.
         CREATE VIRTUAL TABLE IF NOT EXISTS bi USING fts5(
             text,
             tokenize='unicode61',
             detail=none
         );",
    )
    .map_err(|e| format!("prepare {}: {e}", path.display()))?;
    if !had_bigrams {
        // The cache predates the bigram table: build it from the text already
        // stored rather than re-reading every session file.
        backfill_bigrams(&conn)?;
    }
    Ok(conn)
}

fn backfill_bigrams(conn: &Connection) -> Result<(), String> {
    let rows: Vec<(i64, String)> = {
        let mut stmt = conn
            .prepare("SELECT rowid, text FROM msg")
            .map_err(|e| format!("prepare backfill: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| format!("query backfill: {e}"))?;
        rows.map(|row| row.map_err(|e| format!("read backfill: {e}")))
            .collect::<Result<_, _>>()?
    };
    let mut stmt = conn
        .prepare("INSERT INTO bi(rowid, text) VALUES (?1, ?2)")
        .map_err(|e| format!("prepare backfill insert: {e}"))?;
    for (rowid, text) in rows {
        let grams = bigrams(&text);
        if grams.is_empty() {
            continue;
        }
        stmt.execute(params![rowid, grams])
            .map_err(|e| format!("write bigrams: {e}"))?;
    }
    Ok(())
}

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F
    )
}

/// Overlapping two-character pairs of every CJK run, space separated. Latin
/// text is skipped on purpose: a two-letter Latin token would match inside
/// longer words (`ai` inside `main`) and only add false positives.
fn bigrams(text: &str) -> String {
    let mut out = String::new();
    let mut previous: Option<char> = None;
    for c in text.chars() {
        if !is_cjk(c) {
            previous = None;
            continue;
        }
        if let Some(previous) = previous {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push(previous);
            out.push(c);
        }
        previous = Some(c);
    }
    out
}

#[derive(Debug, Default)]
pub struct SyncStats {
    pub indexed: usize,
    pub skipped: usize,
    pub pruned: usize,
    pub streamed: std::collections::HashSet<PathBuf>,
}

fn index_messages(
    tx: &Connection,
    plugin: &dyn agents::AgentPlugin,
    path: &Path,
    path_str: &str,
    session_id: &str,
    next_rowid: &mut i64,
) -> Result<(), String> {
    let mut insert_error = None;
    // `text_index` in the output counts every non-empty fragment the
    // scanner visits, tool fragments included, so the counter has to run
    // before the kind filter.
    let mut ordinal = 0usize;
    // `iter_search_records` rather than `iter_messages`: the rolling
    // fingerprint and the record/fragment numbering only exist here, and a
    // hit needs all three to print a position without reopening the file.
    plugin.iter_search_records(
            path,
            &mut RecordVisitor::new(&mut |record, fragment, kind, text, fingerprint| {
                ordinal += 1;
                // The cache only ever covered user/assistant text; keeping it
                // that way is what holds the index at a third of the corpus.
                if !matches!(kind, SearchKind::User | SearchKind::Assistant)
                    || text.trim().is_empty()
                {
                    return true;
                }
                *next_rowid += 1;
                let rowid = *next_rowid;
                let written = tx
                    .execute(
                        "INSERT INTO msg(rowid, path, session_id, record, fragment, ordinal, kind, fingerprint, text)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                        params![
                            rowid,
                            path_str,
                            session_id,
                            record as i64,
                            fragment as i64,
                            ordinal as i64,
                            kind.as_str(),
                            fingerprint,
                            text
                        ],
                    )
                    .and_then(|_| {
                        let grams = bigrams(text);
                        if grams.is_empty() {
                            return Ok(0);
                        }
                        tx.execute(
                            "INSERT INTO bi(rowid, text) VALUES (?1, ?2)",
                            params![rowid, grams],
                        )
                    });
                if let Err(e) = written {
                    insert_error = Some(e.to_string());
                    return false;
                }
                true
            }),
        );
    if let Some(error) = insert_error {
        return Err(format!("insert search text: {error}"));
    }
    Ok(())
}

/// Index every file whose `(mtime, size)` changed. `rebuild` drops the cache
/// first. `progress(done, total)` is called every 200 files.
pub fn sync(
    conn: &mut Connection,
    files: &[(PathBuf, SystemTime)],
    home: &Path,
    rebuild: bool,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<SyncStats, String> {
    let mut stats = SyncStats::default();
    // Immediate, not deferred: a deferred transaction that reads first and
    // writes later fails with SQLITE_BUSY_SNAPSHOT instead of waiting, which
    // is what concurrent `--index` runs were hitting.
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| format!("begin: {e}"))?;
    if rebuild {
        tx.execute_batch("DELETE FROM files; DELETE FROM msg; DELETE FROM bi;")
            .map_err(|e| format!("clear index: {e}"))?;
    }
    ensure_parser_revision(&tx)?;
    // FTS5 does not report an insert rowid, and the bigram table has to carry
    // the same one, so rowids are assigned here and only ever grow.
    let mut next_rowid: i64 = tx
        .query_row("SELECT coalesce(max(rowid), 0) FROM msg", [], |row| {
            row.get(0)
        })
        .map_err(|e| format!("read rowid: {e}"))?;
    for (done, (path, mtime)) in files.iter().enumerate() {
        // A continuation's mtime does not reflect changes to its ancestors.
        // Read the chain directly, including when a missing parent returns.
        let plugin = agents::find_plugin_for_path(path);
        if plugin.is_compressed(path) || plugin.search_spans_files(path) {
            stats.streamed.insert(path.clone());
            continue;
        }
        let path_str = path.to_string_lossy().to_string();
        let meta = match fs::metadata(path) {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        let mtime_s = mtime
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let size = meta.len() as i64;
        // Codex prompt extraction changed without the source log changing.
        let revision = i64::from(plugin.id() == "codex");
        let existing: Option<(i64, i64, i64)> = tx
            .query_row(
                "SELECT mtime, size, parser_revision FROM files WHERE path = ?1",
                params![path_str],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("read index: {e}"))?;
        if existing == Some((mtime_s, size, revision)) {
            stats.skipped += 1;
            continue;
        }

        drop_path_rows(&tx, &path_str)?;
        let session_id = plugin.session_id(path, home).unwrap_or_default();
        index_messages(&tx, plugin, path, &path_str, &session_id, &mut next_rowid)?;
        // The scan orders sessions by the resolved `modified_at`, not by the
        // file mtime (they differ for codex rollouts). Resolve it once here so
        // the cache can reproduce that order without reopening every file.
        let modified_at = crate::resolver::resolve_fields_with_mmap(
            path,
            plugin,
            *mtime,
            home,
            &[crate::cli::Field::ModifiedAt],
            &ResolveOpts::new("", 0, 0),
            None,
        )
        .get(&crate::cli::Field::ModifiedAt)
        .cloned()
        .unwrap_or_default();
        tx.execute(
            "INSERT INTO files(path, mtime, size, modified_at, parser_revision)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(path) DO UPDATE SET mtime = excluded.mtime, size = excluded.size,
                 modified_at = excluded.modified_at, parser_revision = excluded.parser_revision",
            params![path_str, mtime_s, size, modified_at, revision],
        )
        .map_err(|e| format!("record file: {e}"))?;
        stats.indexed += 1;
        if done % 200 == 0 {
            progress(done + 1, files.len());
        }
    }

    prune_stale(&tx, &mut stats)?;
    tx.commit().map_err(|e| format!("commit: {e}"))?;
    Ok(stats)
}

// Existing entries start at revision zero. Migrate inside the writer
// transaction, and refresh only affected files as they enter the query scope.
fn ensure_parser_revision(tx: &rusqlite::Transaction<'_>) -> Result<(), String> {
    let present: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('files') WHERE name = 'parser_revision')",
            [],
            |row| row.get(0),
        )
        .map_err(|e| format!("inspect parser revision: {e}"))?;
    if !present {
        tx.execute_batch("ALTER TABLE files ADD COLUMN parser_revision INTEGER NOT NULL DEFAULT 0")
            .map_err(|e| format!("add parser revision: {e}"))?;
    }
    Ok(())
}

fn prune_stale(tx: &rusqlite::Transaction<'_>, stats: &mut SyncStats) -> Result<(), String> {
    // Sessions get deleted or rotated out of the agent's directory. Drop their
    // rows so a dead path never comes back as a candidate.
    let mut stale = Vec::new();
    {
        let mut stmt = tx
            .prepare("SELECT path FROM files")
            .map_err(|e| format!("read index: {e}"))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| format!("read index: {e}"))?;
        for row in rows {
            let path = row.map_err(|e| format!("read index: {e}"))?;
            if stats.streamed.contains(Path::new(&path)) || !Path::new(&path).exists() {
                stale.push(path);
            }
        }
    }
    for path in &stale {
        drop_path_rows(tx, path)?;
        tx.execute("DELETE FROM files WHERE path = ?1", params![path])
            .map_err(|e| format!("drop stale file: {e}"))?;
        stats.pruned += 1;
    }

    Ok(())
}

/// Drop a session's rows from both tables. The bigram table shares the msg
/// rowid, so it has to be cleared first.
fn drop_path_rows(tx: &rusqlite::Transaction<'_>, path: &str) -> Result<(), String> {
    let rowids: Vec<i64> = {
        let mut stmt = tx
            .prepare("SELECT rowid FROM msg WHERE path = ?1")
            .map_err(|e| format!("prepare rowids: {e}"))?;
        let rows = stmt
            .query_map(params![path], |row| row.get::<_, i64>(0))
            .map_err(|e| format!("query rowids: {e}"))?;
        rows.map(|row| row.map_err(|e| format!("read rowids: {e}")))
            .collect::<Result<_, _>>()?
    };
    for rowid in rowids {
        tx.execute("DELETE FROM bi WHERE rowid = ?1", params![rowid])
            .map_err(|e| format!("drop bigrams: {e}"))?;
    }
    tx.execute("DELETE FROM msg WHERE path = ?1", params![path])
        .map_err(|e| format!("drop old rows: {e}"))?;
    Ok(())
}

/// One indexed record without its text. Metadata is small enough to load for
/// every match at once, which keeps the cache to a single table scan.
#[derive(Debug, Clone)]
pub struct IndexedRow {
    pub rowid: i64,
    pub path: String,
    pub record: usize,
    pub fragment: usize,
    pub ordinal: usize,
    pub kind: SearchKind,
    pub fingerprint: String,
    /// Filled by [`texts_for`]; empty right after [`match_rows`].
    pub text: String,
}

/// SQL condition and its bound values for "text contains every token".
///
/// Three or more characters go through the trigram index. A two-character
/// Chinese word goes through the bigram table, which is what makes the most
/// common Chinese query shape fast. Everything else (one character, or a
/// two-letter Latin token) still needs a `LIKE` scan: a Latin bigram would
/// match inside longer words and only add false positives.
fn token_condition(tokens: &[String]) -> (String, Vec<String>) {
    let mut parts: Vec<String> = Vec::new();
    let mut values: Vec<String> = Vec::new();
    let mut trigram: Vec<String> = Vec::new();
    for token in tokens {
        let chars = token.chars().count();
        if chars >= 3 {
            trigram.push(format!("\"{}\"", token.replace('"', "\"\"")));
        } else if chars == 2 && token.chars().all(is_cjk) {
            values.push(format!("\"{}\"", token.replace('"', "\"\"")));
            parts.push(format!(
                "msg.rowid IN (SELECT rowid FROM bi WHERE bi MATCH ?{})",
                values.len()
            ));
        } else {
            values.push(format!(
                "%{}%",
                token
                    .replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            ));
            parts.push(format!("text LIKE ?{} ESCAPE '\\'", values.len()));
        }
    }
    if !trigram.is_empty() {
        values.push(trigram.join(" AND "));
        parts.insert(0, format!("msg MATCH ?{}", values.len()));
    }
    (parts.join(" AND "), values)
}

/// Every indexed record whose text contains all `tokens`, in insertion order.
pub fn match_rows(conn: &Connection, tokens: &[String]) -> Result<Vec<IndexedRow>, String> {
    if tokens.is_empty() {
        return Ok(Vec::new());
    }
    let (condition, values) = token_condition(tokens);
    let sql = format!(
        "SELECT rowid, path, record, fragment, ordinal, kind, fingerprint FROM msg WHERE {condition}"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("prepare match: {e}"))?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(values.iter()), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
            ))
        })
        .map_err(|e| format!("query match: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        let (rowid, path, record, fragment, ordinal, kind, fingerprint) =
            row.map_err(|e| format!("read match: {e}"))?;
        out.push(IndexedRow {
            rowid,
            path,
            record: record.max(0) as usize,
            fragment: fragment.max(0) as usize,
            ordinal: ordinal.max(0) as usize,
            kind: parse_kind(&kind),
            fingerprint,
            text: String::new(),
        });
    }
    Ok(out)
}

fn parse_kind(value: &str) -> SearchKind {
    match value {
        "user" => SearchKind::User,
        "assistant" => SearchKind::Assistant,
        "tool-input" => SearchKind::ToolInput,
        "tool-output" => SearchKind::ToolOutput,
        _ => SearchKind::Unknown,
    }
}

/// Texts for `rowids`, in the same order. Chunked to stay under SQLite's
/// bound-parameter limit.
pub fn texts_for(conn: &Connection, rowids: &[i64]) -> Result<Vec<String>, String> {
    let mut out = Vec::with_capacity(rowids.len());
    for chunk in rowids.chunks(500) {
        let positions = (1..=chunk.len())
            .map(|i| format!("({i}, ?{i})"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "WITH requested(pos, id) AS (VALUES {positions})
             SELECT msg.text FROM requested JOIN msg ON msg.rowid = requested.id
             ORDER BY requested.pos"
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("prepare text: {e}"))?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk), |row| {
                row.get::<_, String>(0)
            })
            .map_err(|e| format!("query text: {e}"))?;
        for row in rows {
            out.push(row.map_err(|e| format!("read text: {e}"))?);
        }
    }
    Ok(out)
}

/// `path -> modified_at` for every indexed file, so the cache can order
/// sessions exactly like the scanner does.
pub fn file_modified_at(
    conn: &Connection,
) -> Result<std::collections::HashMap<String, String>, String> {
    let mut stmt = conn
        .prepare("SELECT path, modified_at FROM files")
        .map_err(|e| format!("prepare files: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| format!("query files: {e}"))?;
    let mut out = std::collections::HashMap::new();
    for row in rows {
        let (path, modified_at) = row.map_err(|e| format!("read files: {e}"))?;
        out.insert(path, modified_at);
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
