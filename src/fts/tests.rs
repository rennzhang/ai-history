use super::*;
use std::time::Duration;

fn temp_db() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fts.db");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TABLE files(path TEXT PRIMARY KEY, mtime INTEGER NOT NULL,
                            size INTEGER NOT NULL, modified_at TEXT NOT NULL DEFAULT '');
         CREATE VIRTUAL TABLE msg USING fts5(
             path UNINDEXED, session_id UNINDEXED, record UNINDEXED,
             fragment UNINDEXED, ordinal UNINDEXED, kind UNINDEXED,
             fingerprint UNINDEXED, text, tokenize='trigram');
         CREATE VIRTUAL TABLE bi USING fts5(text, tokenize='unicode61', detail=none);",
    )
    .unwrap();
    (dir, conn)
}

fn insert(conn: &Connection, path: &str, text: &str) {
    let rowid: i64 = conn
        .query_row("SELECT coalesce(max(rowid), 0) + 1 FROM msg", [], |row| {
            row.get(0)
        })
        .unwrap();
    conn.execute(
        "INSERT INTO msg(rowid, path, session_id, record, fragment, ordinal, kind, fingerprint, text)
         VALUES (?1, ?2, 's', 1, 1, 1, 'user', 'f', ?3)",
        params![rowid, path, text],
    )
    .unwrap();
    let grams = bigrams(text);
    if !grams.is_empty() {
        conn.execute(
            "INSERT INTO bi(rowid, text) VALUES (?1, ?2)",
            params![rowid, grams],
        )
        .unwrap();
    }
}

fn paths(conn: &Connection, tokens: &[String]) -> Vec<String> {
    let mut out: Vec<String> = match_rows(conn, tokens)
        .unwrap()
        .into_iter()
        .map(|row| row.path)
        .collect();
    out.sort();
    out.dedup();
    out
}

#[test]
fn long_tokens_use_the_index() {
    let (_dir, conn) = temp_db();
    insert(&conn, "/a", "Figma 的使用指南里提到限流怎么处理");
    insert(&conn, "/b", "无关内容");
    assert_eq!(
        paths(&conn, &["figma".into(), "限流".into()]),
        vec!["/a".to_string()]
    );
}

#[test]
fn short_tokens_fall_back_to_like() {
    let (_dir, conn) = temp_db();
    insert(&conn, "/a", "遇到限流怎么办");
    insert(&conn, "/b", "没有别的问题");
    assert_eq!(paths(&conn, &["限流".into()]), vec!["/a".to_string()]);
}

#[test]
fn like_escapes_wildcards() {
    let (_dir, conn) = temp_db();
    insert(&conn, "/a", "100% done");
    insert(&conn, "/b", "100 done");
    assert_eq!(paths(&conn, &["0%".into()]), vec!["/a".to_string()]);
}

#[test]
fn sync_skips_unchanged_files() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("session.jsonl");
    fs::write(&file, "{\"type\":\"message\"}\n").unwrap();
    let mtime = SystemTime::now() - Duration::from_secs(10);
    let files = vec![(file, mtime)];
    let (_db_dir, mut conn) = temp_db();
    let mut noop = |_: usize, _: usize| {};
    let first = sync(&mut conn, &files, dir.path(), false, &mut noop).unwrap();
    let second = sync(&mut conn, &files, dir.path(), false, &mut noop).unwrap();
    assert_eq!(first.indexed, 1);
    assert_eq!(second.skipped, 1);
}

#[test]
fn sync_prunes_rows_for_deleted_files() {
    let dir = tempfile::tempdir().unwrap();
    let kept = dir.path().join("kept.jsonl");
    let gone = dir.path().join("gone.jsonl");
    fs::write(&kept, "{\"type\":\"message\"}\n").unwrap();
    fs::write(&gone, "{\"type\":\"message\"}\n").unwrap();
    let mtime = SystemTime::now() - Duration::from_secs(10);
    let (_db_dir, mut conn) = temp_db();
    let mut noop = |_: usize, _: usize| {};
    let both = vec![(kept.clone(), mtime), (gone.clone(), mtime)];
    sync(&mut conn, &both, dir.path(), false, &mut noop).unwrap();

    fs::remove_file(&gone).unwrap();
    let stats = sync(&mut conn, &[(kept, mtime)], dir.path(), false, &mut noop).unwrap();
    assert_eq!(stats.pruned, 1);
    let indexed: i64 = conn
        .query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0))
        .unwrap();
    assert_eq!(indexed, 1);
}

#[test]
fn match_rows_carry_position_metadata() {
    let (_dir, conn) = temp_db();
    insert(&conn, "/a", "遇到限流怎么办");
    insert(&conn, "/b", "遇到限流怎么办");
    let rows = match_rows(&conn, &["限流".into()]).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].kind, SearchKind::User);
    assert_eq!(rows[0].fingerprint, "f");
    assert_eq!(rows[0].record, 1);
    assert_eq!(rows[0].ordinal, 1);
    let texts = texts_for(&conn, &[rows[0].rowid]).unwrap();
    assert_eq!(texts, vec!["遇到限流怎么办".to_string()]);
}

#[test]
fn match_rows_require_every_token() {
    let (_dir, conn) = temp_db();
    insert(&conn, "/a", "figma 限流处理");
    insert(&conn, "/b", "figma 无关");
    let rows = match_rows(&conn, &["figma".into(), "限流".into()]).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].path, "/a");
}

#[test]
fn two_character_chinese_uses_the_bigram_table() {
    let (_dir, conn) = temp_db();
    insert(&conn, "/a", "遇到限流怎么办");
    insert(&conn, "/b", "没有别的问题");
    // Overwrite the text so only the bigram table can still answer.
    conn.execute("UPDATE msg SET text = 'x' WHERE path = '/a'", [])
        .unwrap();
    let rows = match_rows(&conn, &["限流".into()]).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].path, "/a");
}

#[test]
fn two_letter_latin_tokens_do_not_use_bigrams() {
    let (_dir, conn) = temp_db();
    insert(&conn, "/a", "the main domain");
    // `ai` is a bigram of `main`; indexing it would turn every Latin
    // substring into a false positive, so the table stays CJK-only.
    let indexed: i64 = conn
        .query_row(
            "SELECT count(*) FROM bi WHERE bi MATCH '\"ai\"'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(indexed, 0);
    // The LIKE path still finds it, which is the intended behaviour.
    assert_eq!(match_rows(&conn, &["ai".into()]).unwrap().len(), 1);
}

#[test]
fn text_fetch_preserves_requested_record_order() {
    let (_dir, conn) = temp_db();
    insert(&conn, "/a", "first");
    insert(&conn, "/a", "second");
    assert_eq!(texts_for(&conn, &[2, 1]).unwrap(), ["second", "first"]);
}

#[test]
fn failed_rebuild_preserves_the_previous_cache() {
    let (dir, mut conn) = temp_db();
    insert(&conn, "/a", "still here");
    conn.execute_batch(
        "CREATE TRIGGER stop_rebuild BEFORE INSERT ON files
         BEGIN SELECT RAISE(ABORT, 'write failed'); END;",
    )
    .unwrap();
    let file = dir.path().join("test.jsonl");
    fs::write(&file, "{}\n").unwrap();
    let files = [(file, SystemTime::now())];
    let error = sync(&mut conn, &files, dir.path(), true, &mut |_, _| {}).unwrap_err();
    assert!(error.contains("write failed"));
    assert_eq!(paths(&conn, &["still".into()]), ["/a"]);
}
