use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::cli::Field;

#[derive(Debug, Clone)]
pub struct Session {
    /// Local sessions: absolute filesystem path. Remote sessions (from
    /// `--remote`): the value is `"<remote_name>:<absolute_remote_path>"`,
    /// which is NOT a valid local path — never pass it to `metadata()` /
    /// `read_to_string()` / etc. Read `Field::Path` for display, and route
    /// through `remote::parse_remote_path` before any filesystem access.
    pub path: PathBuf,
    pub fields: BTreeMap<Field, String>,
}

/// Logical identity before field resolution. Configured agents may share a parser.
#[derive(Debug, PartialEq, Eq, Hash)]
pub struct SessionKey {
    pub agent: &'static str,
    pub id: String,
    pub parent: String,
    omp_child: Option<OsString>,
}

impl SessionKey {
    // OMP siblings can all inherit the parent's id. The transcript filename
    // identifies the child even when the whole session directory is copied.
    pub fn omp_child<'a>(path: &'a Path, parent: &str) -> Option<&'a OsStr> {
        if !parent.is_empty() && crate::agents::find_plugin_for_path(path).id() == "omp" {
            path.file_name()
        } else {
            None
        }
    }

    pub fn read(path: &Path, home: &Path, agent: Option<&str>, prefix: &str) -> Option<Self> {
        let owner = crate::config::find_agent_for_path(path)?;
        if agent.is_some_and(|wanted| wanted != owner.id) {
            return None;
        }
        let id = owner.plugin.session_id(path, home)?;
        if id.is_empty() || !id.starts_with(prefix) {
            return None;
        }
        let parent = owner.plugin.parent_session_id(path).unwrap_or_default();
        Some(Self {
            agent: &owner.id,
            id,
            omp_child: Self::omp_child(path, &parent).map(OsStr::to_owned),
            parent,
        })
    }
}
