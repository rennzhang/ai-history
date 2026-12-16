use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use rusqlite::{Connection, OpenFlags, limits::Limit};
use serde_json::Value;

use crate::agents::common::{canonicalize_if_exists, percent_decode};
use crate::agents::opencode::uri_path;

type FileStamp = Option<(SystemTime, u64)>;
type Projects = HashMap<String, String>;

#[derive(PartialEq)]
struct Stamp {
    db: PathBuf,
    database: FileStamp,
    wal: FileStamp,
    has_shm: bool,
    metadata: FileStamp,
    last: FileStamp,
}

fn file_stamp(path: &Path) -> FileStamp {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

impl Stamp {
    fn read(base: &Path) -> Self {
        let db = base.join("conversation_summaries.db");
        // SQLite puts the WAL next to the target of a symlink.
        let db = fs::canonicalize(&db).unwrap_or(db);
        let mut wal = db.as_os_str().to_owned();
        wal.push("-wal");
        let mut shm = db.as_os_str().to_owned();
        shm.push("-shm");
        Self {
            database: file_stamp(&db),
            wal: file_stamp(Path::new(&wal)),
            has_shm: Path::new(&shm).is_file(),
            metadata: file_stamp(&base.join("cache/conversation_metadata.json")),
            last: file_stamp(&base.join("cache/last_conversations.json")),
            db,
        }
    }
}

static CACHE: LazyLock<Mutex<HashMap<PathBuf, (Stamp, Projects)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(super) fn lookup(base: &Path, id: &str) -> Option<String> {
    // Serialize cold loads so parallel transcript scans only query once.
    let mut cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
    let stamp = Stamp::read(base);
    if let Some((old, projects)) = cache.get(base)
        && *old == stamp
    {
        return projects.get(id).cloned();
    }
    let projects = load(base, &stamp);
    let cwd = projects.get(id).cloned();
    cache.insert(base.to_owned(), (stamp, projects));
    cwd
}

fn workspace(uris: &Value, host_data: Option<&Path>) -> Option<String> {
    // T3 can put its own data directory before the actual project. Keep
    // the first workspace of equal priority and retain single-directory logs.
    let path = uris
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .filter_map(|uri| uri.strip_prefix("file://"))
        .map(percent_decode)
        .filter(|path| Path::new(path).is_absolute() && !path.contains('\0'))
        .min_by_key(|path| {
            let temporary = path == "/tmp";
            let internal = host_data.is_some_and(|root| Path::new(path).starts_with(root));
            (temporary, internal)
        })?;
    Some(canonicalize_if_exists(&path))
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn load(base: &Path, stamp: &Stamp) -> Projects {
    let mut projects = Projects::new();
    let host_data = base.ancestors().find(|path| path.ends_with(".t3/userdata"));
    let metadata = read_json(&base.join("cache/conversation_metadata.json"));
    if let Some(entries) = metadata
        .as_ref()
        .and_then(|v| v.get("conversations")?.as_object())
    {
        for (id, entry) in entries {
            if let Some(cwd) = entry
                .pointer("/summary/WorkspaceURIs")
                .and_then(|uris| workspace(uris, host_data))
            {
                projects.insert(id.clone(), cwd);
            }
        }
    }

    // Metadata may outlive a migration. A newer last-conversation pointer
    // still wins, and incomplete database rows never erase legacy mappings.
    let latest_db_write = stamp.database.max(stamp.wal).map(|(time, _)| time);
    let newer_last = stamp.last.map(|(time, _)| time) > latest_db_write;
    if !newer_last {
        load_last(base, &mut projects);
    }
    if stamp.database.is_some()
        && let Err(error) = load_summaries(stamp, host_data, &mut projects)
        && crate::color::is_debug()
    {
        eprintln!("[debug] agy: cannot load workspace summaries: {error}");
    }
    if newer_last {
        load_last(base, &mut projects);
    }
    projects
}

fn load_last(base: &Path, projects: &mut Projects) {
    let last = read_json(&base.join("cache/last_conversations.json"));
    if let Some(entries) = last.as_ref().and_then(Value::as_object) {
        for (cwd, value) in entries {
            let Some(id) = value.as_str().filter(|id| !id.trim().is_empty()) else {
                continue;
            };
            if Path::new(cwd).is_absolute() && !cwd.contains('\0') {
                projects.insert(id.to_string(), canonicalize_if_exists(cwd));
            }
        }
    }
}

fn load_summaries(
    stamp: &Stamp,
    host_data: Option<&Path>,
    projects: &mut Projects,
) -> rusqlite::Result<()> {
    // Immutable mode ignores WAL commits. When a WAL exists, prevent SQLite
    // from creating or updating the shared-memory file even on writable disks.
    let mode = if stamp.wal.is_some_and(|(_, size)| size > 0 || stamp.has_shm) {
        "readonly_shm=1"
    } else {
        "immutable=1"
    };
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_URI;
    let mut conn =
        Connection::open_with_flags(format!("file:{}?{mode}", uri_path(&stamp.db)), flags)?;
    let timeout = Duration::from_secs(2);
    let deadline = Instant::now() + timeout;
    conn.busy_timeout(timeout)?;
    conn.set_limit(Limit::SQLITE_LIMIT_LENGTH, 1 << 20)?;
    conn.progress_handler(1000, Some(move || Instant::now() >= deadline))?;
    let mut stmt = conn.prepare(
        "SELECT conversation_id, workspace_uris FROM conversation_summaries
         WHERE octet_length(conversation_id) BETWEEN 1 AND 4096
           AND octet_length(workspace_uris) BETWEEN 2 AND 1048576
         LIMIT 100000",
    )?;
    let mut rows = stmt.query([])?;
    let mut remaining_bytes: usize = 16 << 20;
    while let Some(row) = rows.next()? {
        let (Ok(id), Ok(raw)) = (row.get::<_, String>(0), row.get::<_, String>(1)) else {
            continue;
        };
        let Some(left) = remaining_bytes.checked_sub(id.len() + raw.len()) else {
            break;
        };
        remaining_bytes = left;
        if let Some(cwd) = serde_json::from_str(&raw)
            .ok()
            .and_then(|uris| workspace(&uris, host_data))
        {
            projects.insert(id, cwd);
        }
    }
    Ok(())
}
