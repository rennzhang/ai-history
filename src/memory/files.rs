//! Project memory discovery. Resolve file targets separately from their
//! displayed project paths, including linked global rules.
use super::*;
use std::io::Read;

pub(crate) const MAX_MEMORY_FILE_BYTES: u64 = 8 << 20;

fn read_regular_file(path: &Path) -> Option<String> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    // The path has already been resolved. Reject a swapped final link and
    // avoid blocking on a pipe before we can inspect the opened file.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_MEMORY_FILE_BYTES)
        .read_to_end(&mut bytes)
        .ok()?;
    match String::from_utf8(bytes) {
        Ok(content) => Some(content),
        Err(error) => {
            // A character cut by the cap should not cost us the whole UTF-8 prefix.
            let utf8 = error.utf8_error();
            if error.as_bytes().len() as u64 != MAX_MEMORY_FILE_BYTES || utf8.error_len().is_some()
            {
                return None;
            }
            let mut prefix = error.into_bytes();
            prefix.truncate(utf8.valid_up_to());
            String::from_utf8(prefix).ok()
        }
    }
}

fn is_repository(dir: &Path) -> bool {
    let git = dir.join(".git");
    git.is_file() || git.join("HEAD").is_file()
}

fn project_root(dir: &Path, home: &Path) -> Option<PathBuf> {
    let dir = fs::canonicalize(dir).ok()?;
    // A dotfiles repository at HOME or above it is too broad.
    let root = dir
        .ancestors()
        .find(|d| is_repository(d))
        .filter(|top| !home.starts_with(top))
        .unwrap_or(&dir);
    Some(root.to_path_buf())
}

/// Check the configuration file itself before parsing its instructions.
pub(crate) fn read_instruction_config(path: &Path, home: &Path, global: bool) -> Option<String> {
    let real = fs::canonicalize(path).ok()?;
    if !global && !real.starts_with(project_root(path.parent()?, home)?) {
        return None;
    }
    read_regular_file(&real)
}

#[derive(Default)]
struct Globals {
    files: HashSet<PathBuf>,
    agent_dirs: HashSet<PathBuf>,
    routes: HashSet<PathBuf>,
}

impl Globals {
    fn add_file(&mut self, entry: &MemoryEntry) {
        // A global path may cross several directory symlinks. Each resolved
        // intermediate directory and its parents are routes, not entire trees.
        for listed in entry.path.ancestors().skip(1) {
            if let Ok(dir) = fs::canonicalize(listed) {
                self.routes.extend(dir.ancestors().map(Path::to_path_buf));
            }
        }
        self.routes
            .extend(entry.source.ancestors().skip(1).map(Path::to_path_buf));
        self.files.insert(entry.source.clone());
    }
}

struct ProjectBoundary<'a> {
    root: PathBuf,
    global_files: &'a HashSet<PathBuf>,
    walk: Walk<'a>,
}

impl ProjectBoundary<'_> {
    fn admit(&self, path: &Path) -> Option<PathBuf> {
        let real = fs::canonicalize(path).ok()?;
        if self.global_files.contains(&real) {
            return Some(real);
        }
        if !real.starts_with(&self.root) {
            return None;
        }
        let markdown = real
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("mdc"));
        // A project can link to documentation or to a file of the same
        // name. A link to an unrelated file such as .env is not a rule.
        (markdown || real.file_name() == path.file_name()).then_some(real)
    }
}

/// Read one memory/instruction file into an entry. Empty files are skipped.
fn read_entry(
    path: PathBuf,
    agent: &'static str,
    project: &str,
    kind: MemoryKind,
    boundary: Option<&ProjectBoundary>,
) -> Option<MemoryEntry> {
    let source = match boundary {
        Some(boundary) => boundary.admit(&path)?,
        None => fs::canonicalize(&path).ok()?,
    };
    let content = read_regular_file(&source)?;
    if content.trim().is_empty() {
        return None;
    }
    let (mtime, ctime, size) = file_meta(&source);
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let stem = path
        .file_stem()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let non_empty = |s: String, fallback: String| if s.is_empty() { fallback } else { s };

    let (memory_type, name, description, body) = match kind {
        MemoryKind::Instruction => ("instruction".to_string(), file_name, String::new(), content),
        MemoryKind::Rule => {
            let (fm, body) = parse_frontmatter(&content);
            ("rule".to_string(), file_name, fm.description, body)
        }
        MemoryKind::Memory => {
            let (fm, body) = parse_frontmatter(&content);
            (
                non_empty(fm.memory_type, "memory".to_string()),
                non_empty(fm.name, stem),
                fm.description,
                body,
            )
        }
        MemoryKind::Skill => {
            let (fm, body) = parse_frontmatter(&content);
            let dir_name = path
                .parent()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or(stem);
            (
                "skill".to_string(),
                non_empty(fm.name, dir_name),
                fm.description,
                body,
            )
        }
    };

    Some(MemoryEntry {
        path,
        source,
        mtime,
        ctime,
        size,
        agent,
        project: project.to_string(),
        memory_type,
        name,
        description,
        body,
    })
}

/// Expand memory sources into entries. Skills are listed only on request
/// (`-t skill`), since installed skills can far outnumber memory files.
fn expand_sources(
    sources: Vec<MemorySource>,
    agent: &'static str,
    project: &str,
    with_skills: bool,
    boundary: Option<&ProjectBoundary>,
) -> Vec<MemoryEntry> {
    let mut entries = Vec::new();
    for source in sources {
        if source.kind == MemoryKind::Skill && !with_skills {
            continue;
        }
        let mut paths = glob_files(&source.pattern(), boundary.map(|b| &b.walk));
        paths.sort();
        entries.extend(
            paths
                .into_iter()
                .filter_map(|p| read_entry(p, agent, project, source.kind, boundary)),
        );
    }
    entries
}

/// Deepest directory level a recursive (`**`) memory pattern descends to.
const RECURSIVE_GLOB_MAX_DEPTH: usize = 16;

/// Files matching `pattern`. The `glob` crate follows directory symlinks
/// without cycle detection, so recursive patterns are walked here instead,
/// skipping directories already visited (by canonical path).
/// With `walk`, every pattern is walked here and only the directories it
/// allows are entered, so a project's links cannot make it list other trees.
fn glob_files(pattern: &str, walk: Option<&Walk>) -> Vec<PathBuf> {
    // `.` components are no-ops; drop them so they do not defeat matching.
    // Preserve `..` because its meaning can depend on symlinks.
    let normalized: String = pattern
        .split('/')
        .filter(|c| *c != ".")
        .collect::<Vec<_>>()
        .join("/");
    let pattern = normalized.as_str();
    // Literal paths need no directory listing. Project paths are still
    // checked against the resolved boundary before opening the file.
    let wildcard = first_wildcard(pattern);
    if wildcard == pattern.len() {
        let path = PathBuf::from(unescape_glob(pattern));
        return path.is_file().then_some(path).into_iter().collect();
    }
    let recursive = pattern.contains("**");
    let parent = pattern.split('/').any(|c| c == "..");
    if parent && walk.is_some() {
        return Vec::new();
    }
    if (!recursive && walk.is_none()) || parent {
        return glob::glob(pattern)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|p| p.is_file())
            .collect();
    }
    let Ok(matcher) = glob::Pattern::new(pattern) else {
        return Vec::new();
    };
    let options = glob::MatchOptions {
        require_literal_separator: true,
        ..glob::MatchOptions::new()
    };
    // Walk from the literal directory prefix (up to the first wildcard).
    let root = match pattern[..wildcard].rfind('/') {
        Some(0) => PathBuf::from("/"),
        Some(i) => PathBuf::from(unescape_glob(&pattern[..i])),
        None => return Vec::new(),
    };
    // Without `**`, a pattern descends exactly as many levels as it has
    // directory components below the walk root.
    let max_depth = if recursive {
        RECURSIVE_GLOB_MAX_DEPTH
    } else {
        let below = unescape_glob(pattern)
            .strip_prefix(&*root.to_string_lossy())
            .map_or(0, |rest| rest.split('/').filter(|c| !c.is_empty()).count());
        below.saturating_sub(1)
    };
    let mut files = Vec::new();
    // Each entry carries the canonical directories on its own path from the
    // root, so only a symlink back into that chain (a cycle) is cut; the same
    // directory reached along another path is still walked there.
    let mut stack: Vec<(PathBuf, Vec<PathBuf>)> = vec![(root, Vec::new())];
    while let Some((dir, mut chain)) = stack.pop() {
        let Ok(canonical) = fs::canonicalize(&dir) else {
            continue;
        };
        if chain.contains(&canonical) || walk.is_some_and(|walk| !walk.allows(&canonical)) {
            continue;
        }
        chain.push(canonical);
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if chain.len() <= max_depth {
                    stack.push((path, chain.clone()));
                }
            } else if path.is_file() && matcher.matches_path_with(&path, options) {
                files.push(path);
            }
        }
    }
    files
}

/// Directories a bounded walk may enter (all canonical).
struct Walk<'a> {
    /// Directories whose whole tree may be walked: the repository and the
    /// agents' configuration directories.
    under: Vec<PathBuf>,
    /// Directories holding global memory files, which may be anywhere (a
    /// `rules` link into a dotfiles checkout, `~/CLAUDE.md`): only the way
    /// down to them is walked, not what else sits beside them.
    toward: &'a HashSet<PathBuf>,
}

impl Walk<'_> {
    fn allows(&self, dir: &Path) -> bool {
        self.under
            .iter()
            .any(|r| dir.starts_with(r) || r.starts_with(dir))
            || self.toward.contains(dir)
    }
}

/// Byte offset of the first wildcard in `pattern`, skipping characters
/// escaped by `glob::Pattern::escape` (`[*]`, `[?]`, `[[]`, `[]]`).
fn first_wildcard(pattern: &str) -> usize {
    let bytes = pattern.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'*' | b'?' => return i,
            b'[' if i + 2 < bytes.len()
                && bytes[i + 2] == b']'
                && matches!(bytes[i + 1], b'*' | b'?' | b'[' | b']') =>
            {
                i += 3;
            }
            b'[' => return i,
            _ => i += 1,
        }
    }
    bytes.len()
}

/// Undo `glob::Pattern::escape` (`[*]` → `*`) on a literal pattern prefix.
fn unescape_glob(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('[') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        if let Some((end, ']')) = tail.char_indices().nth(2) {
            out.push_str(&tail[1..end]);
            rest = &tail[end + 1..];
        } else {
            out.push('[');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

/// Project-level memory and instruction files in one directory.
fn collect_project_files(
    dir: &Path,
    plugins: &[&'static dyn AgentPlugin],
    with_skills: bool,
    home: &Path,
    globals: &Globals,
) -> Vec<MemoryEntry> {
    let Some(root) = project_root(dir, home) else {
        return Vec::new();
    };
    let mut under = vec![root.clone()];
    under.extend(globals.agent_dirs.iter().cloned());
    let boundary = ProjectBoundary {
        root,
        global_files: &globals.files,
        walk: Walk {
            under,
            toward: &globals.routes,
        },
    };
    let project = dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut entries = expand_sources(
        shared_project_sources(dir),
        SHARED_AGENT,
        &project,
        with_skills,
        Some(&boundary),
    );
    for plugin in plugins {
        entries.extend(expand_sources(
            plugin.project_memory_sources(dir),
            plugin.id(),
            &project,
            with_skills,
            Some(&boundary),
        ));
    }
    entries
}

/// Where a file sits: its canonical parent directory plus its own name.
/// Aliases of the directory (a symlinked home) compare equal; a file that
/// is itself a symlink keeps its own location.
fn location_key(path: &Path) -> PathBuf {
    match (path.parent().map(fs::canonicalize), path.file_name()) {
        (Some(Ok(dir)), Some(name)) => dir.join(name),
        _ => path.to_path_buf(),
    }
}

/// Directories whose project files apply to `cwd`: inside a git repository,
/// every level from `cwd` up to the repository root (agents load
/// instructions from each of them); otherwise `cwd` alone.
fn current_project_dirs(cwd: &str) -> Vec<PathBuf> {
    let dir = PathBuf::from(cwd);
    match dir.ancestors().position(is_repository) {
        // Every level from the directory up to the repository root.
        Some(root) => dir
            .ancestors()
            .take(root + 1)
            .map(Path::to_path_buf)
            .collect(),
        None => vec![dir],
    }
}

/// Collect known project cwds from session files (for -a mode).
/// `--no-archived` hides sessions, not the projects they reveal.
fn collect_known_project_cwds() -> Vec<String> {
    let home = canonical_home();
    let files = collector::collect_project_files(0);
    let resolve_fields = vec![Field::Cwd];

    let cwds: HashSet<String> = files
        .par_iter()
        .filter_map(|(path, mtime)| {
            let plugin = agents::find_plugin_for_path(path);
            let fields = resolver::resolve_fields(
                path,
                plugin,
                *mtime,
                &home,
                &resolve_fields,
                &Default::default(),
            );
            fields.get(&Field::Cwd).filter(|v| !v.is_empty()).cloned()
        })
        .collect();

    cwds.into_iter().collect()
}

pub(super) fn collect_entries(filter: &FilterArgs, with_skills: bool) -> Vec<MemoryEntry> {
    let cwd = resolve_cwd(filter);
    let home = canonical_home();
    let plugins = memory_plugins();

    // Collect all entries
    let mut entries: Vec<MemoryEntry> = Vec::new();

    // 1. Memory the agents keep per project (e.g. Claude auto memory). Agents
    //    key it by the directory they started in, which may be any level up
    //    to the repository root.
    let current_dirs = current_project_dirs(&cwd);
    let cwd_filter: Option<Vec<String>> = (!filter.all).then(|| {
        current_dirs
            .iter()
            .map(|d| d.to_string_lossy().to_string())
            .collect()
    });
    for plugin in &plugins {
        for file in plugin.agent_memory_files(&home, cwd_filter.as_deref()) {
            entries.extend(read_entry(
                file.path,
                plugin.id(),
                &file.project,
                MemoryKind::Memory,
                None,
            ));
        }
    }

    // Read the configured sources once. Only files actually returned by
    // these sources can be imported from outside a repository.
    let mut globals = Globals::default();
    let mut global_entries = Vec::new();
    let sources = plugins
        .iter()
        .map(|plugin| (plugin.id(), plugin.global_memory_sources(&home)))
        .chain(std::iter::once((
            SHARED_AGENT,
            shared_global_sources(&home),
        )));
    for (agent, sources) in sources {
        for source in &sources {
            if let Ok(base) = fs::canonicalize(&source.base)
                && !home.starts_with(&base)
            {
                globals.agent_dirs.insert(base);
            }
        }
        global_entries.extend(expand_sources(
            sources,
            agent,
            GLOBAL_PROJECT,
            with_skills,
            None,
        ));
    }
    for entry in global_entries
        .iter()
        .chain(entries.iter().filter(|e| e.project == GLOBAL_PROJECT))
    {
        globals.add_file(entry);
    }
    // A project scan of the home directory itself reaches global files
    // (e.g. `~/.claude/CLAUDE.md` as `<dir>/.claude/CLAUDE.md`); those stay
    // global. Global files are keyed by their resolved directory and own
    // name (so a symlinked home still matches), project files by the
    // resolved project directory plus their path inside it (so symlinks
    // inside the project keep their project attribution).
    let global_paths: HashSet<(PathBuf, &'static str)> = global_entries
        .iter()
        .map(|e| (location_key(&e.path), e.agent))
        .collect();

    // 3. Project files (listed before global ones, see dedup below)
    let project_dirs: Vec<PathBuf> = if filter.all {
        // Scan known project cwds and their repository roots (sorted so
        // duplicate resolution is stable)
        let mut cwds = collect_known_project_cwds();
        cwds.sort_unstable();
        let mut seen = HashSet::new();
        cwds.iter()
            .filter_map(|dir| fs::canonicalize(dir).ok()) // skip non-existent dirs
            .flat_map(|dir| current_project_dirs(&dir.to_string_lossy()))
            // Only collect from dirs under home
            .filter(|c| c.starts_with(&home) && c.is_dir())
            .filter(|c| seen.insert(c.clone()))
            .collect()
    } else {
        current_dirs
    };
    let project_entries: Vec<Vec<MemoryEntry>> = project_dirs
        .par_iter()
        .map(|dir| {
            // Only the project directory itself is resolved: a symlinked
            // directory inside the project (e.g. `.claude/rules` shared with
            // `~/.claude/rules`) keeps its files attributed to the project.
            let root = fs::canonicalize(dir).unwrap_or_else(|_| dir.clone());
            collect_project_files(dir, &plugins, with_skills, &home, &globals)
                .into_iter()
                .filter(|e| {
                    let key = match e.path.strip_prefix(dir) {
                        Ok(rel) => root.join(rel),
                        Err(_) => location_key(&e.path),
                    };
                    !global_paths.contains(&(key, e.agent))
                })
                .collect()
        })
        .collect();
    entries.extend(project_entries.into_iter().flatten());
    entries.extend(global_entries);
    entries
}

#[cfg(test)]
mod tests;

fn resolve_cwd(filter: &FilterArgs) -> String {
    if let Some(ref d) = filter.dir {
        FilterArgs::resolve_dir(d)
    } else {
        std::env::current_dir()
            .ok()
            .and_then(|p| fs::canonicalize(&p).ok())
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default()
    }
}
