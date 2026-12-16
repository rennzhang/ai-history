use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Field {
    Agent,
    Project,
    ProjectRaw,
    ModifiedAt,
    FileMtime,
    CreatedAt,
    Title,
    FirstPrompt,
    LastPrompt,
    Prompts,
    Responses,
    Messages,
    Transcript,
    Matched,
    Path,
    Cwd,
    Id,
    ResumeCmd,
    Turns,
    Size,
    Running,
    Pid,
    Archived,
    ParentId,
}

impl Field {
    pub fn name(&self) -> &'static str {
        match self {
            Field::Agent => "agent",
            Field::Project => "project",
            Field::ProjectRaw => "project_raw",
            Field::ModifiedAt => "modified_at",
            Field::FileMtime => "file_mtime",
            Field::CreatedAt => "created_at",
            Field::Title => "title",
            Field::FirstPrompt => "first_prompt",
            Field::LastPrompt => "last_prompt",
            Field::Prompts => "prompts",
            Field::Responses => "responses",
            Field::Messages => "messages",
            Field::Transcript => "transcript",
            Field::Matched => "matched",
            Field::Path => "path",
            Field::Cwd => "cwd",
            Field::Id => "id",
            Field::ResumeCmd => "resume_cmd",
            Field::Turns => "turns",
            Field::Size => "size",
            Field::Running => "running",
            Field::Pid => "pid",
            Field::Archived => "archived",
            Field::ParentId => "parent_id",
        }
    }

    pub fn all() -> Vec<Field> {
        vec![
            Field::Agent,
            Field::Project,
            Field::ProjectRaw,
            Field::ModifiedAt,
            Field::FileMtime,
            Field::CreatedAt,
            Field::Title,
            Field::FirstPrompt,
            Field::LastPrompt,
            Field::Prompts,
            Field::Responses,
            Field::Messages,
            Field::Transcript,
            Field::Matched,
            Field::Path,
            Field::Cwd,
            Field::Id,
            Field::ResumeCmd,
            Field::Turns,
            Field::Size,
            Field::Running,
            Field::Pid,
            Field::Archived,
            Field::ParentId,
        ]
    }

    pub fn all_names() -> &'static str {
        "agent, project, project_raw, modified_at, file_mtime, created_at, title, first_prompt, last_prompt, prompts, responses, messages, transcript, matched, path, cwd, id, resume_cmd, turns, size, running, pid, archived, parent_id"
    }

    pub fn description(&self) -> &'static str {
        match self {
            Field::Agent => "Agent name",
            Field::Project => "Normalized project name (usually basename of cwd)",
            Field::ProjectRaw => "Agent-native project identifier",
            Field::ModifiedAt => {
                "Session activity time (agent-normalized; what --since/--until filter on)"
            }
            Field::FileMtime => "Session file modification time (raw; never used for filtering)",
            Field::CreatedAt => "Session created time",
            Field::Title => "Session title or first prompt",
            Field::FirstPrompt => "First user prompt",
            Field::LastPrompt => "Last user prompt",
            Field::Prompts => "User prompts as JSON array",
            Field::Responses => "Agent responses as JSON array",
            Field::Messages => "All messages as JSON array [{role, text}, ...]",
            Field::Transcript => "Joined transcript text",
            Field::Matched => "Matching excerpts for QUERY",
            Field::Path => "Session file path",
            Field::Cwd => "Session working directory",
            Field::Id => "Agent-specific session id (for get and resume)",
            Field::ResumeCmd => "Shell command to resume",
            Field::Turns => "User prompt count",
            Field::Size => "Session file size in bytes",
            Field::Running => "Whether the session is currently running",
            Field::Pid => "PID of running agent process",
            Field::Archived => "Whether the agent archived the session (Codex)",
            Field::ParentId => "Id of the session that spawned this subagent session",
        }
    }

    pub fn example(&self) -> &'static str {
        match self {
            Field::Agent => "claude",
            Field::Project => "myapp",
            Field::ProjectRaw => "Users-you-src-myapp",
            Field::ModifiedAt => "2026-03-20 10:30",
            Field::FileMtime => "2026-03-20 10:31",
            Field::CreatedAt => "2026-03-20 09:00",
            Field::Title => "fix auth token handling",
            Field::FirstPrompt => "fix the auth bug in login.rs",
            Field::LastPrompt => "looks good, ship it",
            Field::Prompts => "[\"fix the auth bug\",\"ship it\"]",
            Field::Responses => "[\"I'll fix the token...\",\"Done!\"]",
            Field::Messages => {
                "[{\"role\":\"user\",\"text\":\"fix auth\"},{\"role\":\"assistant\",\"text\":\"Done!\"}]"
            }
            Field::Transcript => "User: fix the auth bug...",
            Field::Matched => "...auth token was expired...",
            Field::Path => "~/.claude/projects/-myapp/abc.jsonl",
            Field::Cwd => "/Users/you/src/myapp",
            Field::Id => "abc12345-...",
            Field::ResumeCmd => "cd '/path' && 'claude' '--resume' 'id'",
            Field::Turns => "12",
            Field::Size => "34567",
            Field::Running => "true",
            Field::Pid => "12345",
            Field::Archived => "false",
            Field::ParentId => "abc12345-...",
        }
    }

    /// Whether this field should be compared numerically when sorting.
    pub fn is_numeric(&self) -> bool {
        matches!(self, Field::Turns | Field::Size | Field::Pid)
    }
}

impl FromStr for Field {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "agent" => Ok(Field::Agent),
            "project" => Ok(Field::Project),
            "project_raw" => Ok(Field::ProjectRaw),
            "modified_at" => Ok(Field::ModifiedAt),
            "file_mtime" => Ok(Field::FileMtime),
            "created_at" => Ok(Field::CreatedAt),
            "title" => Ok(Field::Title),
            "first_prompt" => Ok(Field::FirstPrompt),
            "last_prompt" => Ok(Field::LastPrompt),
            "prompts" => Ok(Field::Prompts),
            "responses" => Ok(Field::Responses),
            "messages" => Ok(Field::Messages),
            "transcript" => Ok(Field::Transcript),
            "matched" => Ok(Field::Matched),
            "path" => Ok(Field::Path),
            "cwd" => Ok(Field::Cwd),
            "id" => Ok(Field::Id),
            "resume_cmd" => Ok(Field::ResumeCmd),
            "turns" => Ok(Field::Turns),
            "size" => Ok(Field::Size),
            "running" => Ok(Field::Running),
            "pid" => Ok(Field::Pid),
            "archived" => Ok(Field::Archived),
            "parent_id" => Ok(Field::ParentId),
            _ => Err(format!(
                "unknown field '{}'. available: {}",
                s,
                Field::all_names()
            )),
        }
    }
}

/// Filter by agent/project. Builds where-filter list from --agent/--project.
#[derive(Debug, Clone)]
pub struct FieldFilter {
    pub field: Field,
    pub value: String,
}

impl FieldFilter {
    pub fn matches_all(filters: &[FieldFilter], fields: &BTreeMap<Field, String>) -> bool {
        filters
            .iter()
            .all(|f| fields.get(&f.field).map(|v| v.as_str()).unwrap_or("") == f.value)
    }

    pub fn ensure_fields(filters: &[FieldFilter], resolve_fields: &mut Vec<Field>) {
        for f in filters {
            if !resolve_fields.contains(&f.field) {
                resolve_fields.push(f.field);
            }
        }
    }

    /// Build filter list from --agent/--project options.
    pub fn from_options(agent: &Option<String>, project: &Option<String>) -> Vec<FieldFilter> {
        let mut filters = Vec::new();
        if let Some(a) = agent {
            filters.push(FieldFilter {
                field: Field::Agent,
                value: a.clone(),
            });
        }
        if let Some(p) = project {
            filters.push(FieldFilter {
                field: Field::Project,
                value: p.clone(),
            });
        }
        filters
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ProjectField {
    Project,
    ProjectRaw,
    Cwd,
    SessionCount,
    Sessions,
    Agents,
    LastModifiedAt,
    FirstCreatedAt,
}

#[allow(dead_code)]
impl ProjectField {
    pub fn name(&self) -> &'static str {
        match self {
            ProjectField::Project => "project",
            ProjectField::ProjectRaw => "project_raw",
            ProjectField::Cwd => "cwd",
            ProjectField::SessionCount => "session_count",
            ProjectField::Sessions => "sessions",
            ProjectField::Agents => "agents",
            ProjectField::LastModifiedAt => "last_modified_at",
            ProjectField::FirstCreatedAt => "first_created_at",
        }
    }

    pub fn all() -> Vec<ProjectField> {
        vec![
            ProjectField::Project,
            ProjectField::ProjectRaw,
            ProjectField::Cwd,
            ProjectField::SessionCount,
            ProjectField::Sessions,
            ProjectField::Agents,
            ProjectField::LastModifiedAt,
            ProjectField::FirstCreatedAt,
        ]
    }

    pub fn all_names() -> &'static str {
        "project, project_raw, cwd, session_count, sessions, agents, last_modified_at, first_created_at"
    }

    pub fn description(&self) -> &'static str {
        match self {
            ProjectField::Project => "Normalized project name",
            ProjectField::ProjectRaw => "Agent-native identifiers (comma-separated)",
            ProjectField::Cwd => "Working directory",
            ProjectField::SessionCount => "Session count",
            ProjectField::Sessions => "Session details as JSON array",
            ProjectField::Agents => "Agent names (comma-separated)",
            ProjectField::LastModifiedAt => "Last session modified time",
            ProjectField::FirstCreatedAt => "First session created time",
        }
    }

    pub fn example(&self) -> &'static str {
        match self {
            ProjectField::Project => "myapp",
            ProjectField::ProjectRaw => "src/github.com/org/myapp",
            ProjectField::Cwd => "/home/user/src/github.com/org/myapp",
            ProjectField::SessionCount => "42",
            ProjectField::Sessions => r#"[{"agent":"claude","title":"fix auth",...}]"#,
            ProjectField::Agents => "claude, codex, gemini",
            ProjectField::LastModifiedAt => "2026-03-21 15:16",
            ProjectField::FirstCreatedAt => "2026-01-15 10:00",
        }
    }

    /// Whether this field should be compared numerically when sorting.
    pub fn is_numeric(&self) -> bool {
        matches!(self, ProjectField::SessionCount)
    }
}

impl FromStr for ProjectField {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "project" => Ok(ProjectField::Project),
            "project_raw" => Ok(ProjectField::ProjectRaw),
            "cwd" => Ok(ProjectField::Cwd),
            "session_count" => Ok(ProjectField::SessionCount),
            "sessions" => Ok(ProjectField::Sessions),
            "agents" => Ok(ProjectField::Agents),
            "last_modified_at" => Ok(ProjectField::LastModifiedAt),
            "first_created_at" => Ok(ProjectField::FirstCreatedAt),
            _ => Err(format!(
                "unknown field '{}'. available: {}",
                s,
                ProjectField::all_names()
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MemoryField {
    Agent,
    Project,
    Type,
    Name,
    Description,
    ModifiedAt,
    CreatedAt,
    Size,
    Lines,
    FileName,
    Path,
    Body,
    Matched,
}

#[allow(dead_code)]
impl MemoryField {
    pub fn name(&self) -> &'static str {
        match self {
            MemoryField::Agent => "agent",
            MemoryField::Project => "project",
            MemoryField::Type => "type",
            MemoryField::Name => "name",
            MemoryField::Description => "description",
            MemoryField::ModifiedAt => "modified_at",
            MemoryField::CreatedAt => "created_at",
            MemoryField::Size => "size",
            MemoryField::Lines => "lines",
            MemoryField::FileName => "file_name",
            MemoryField::Path => "path",
            MemoryField::Body => "body",
            MemoryField::Matched => "matched",
        }
    }

    pub fn all() -> Vec<MemoryField> {
        vec![
            MemoryField::Agent,
            MemoryField::Project,
            MemoryField::Type,
            MemoryField::Name,
            MemoryField::Description,
            MemoryField::ModifiedAt,
            MemoryField::CreatedAt,
            MemoryField::Size,
            MemoryField::Lines,
            MemoryField::FileName,
            MemoryField::Path,
            MemoryField::Body,
            MemoryField::Matched,
        ]
    }

    pub fn all_names() -> &'static str {
        "agent, project, type, name, description, modified_at, created_at, size, lines, file_name, path, body, matched"
    }

    pub fn description(&self) -> &'static str {
        match self {
            MemoryField::Agent => "Agent name",
            MemoryField::Project => "Decoded project path",
            MemoryField::Type => {
                "Memory type (instruction/rule/memory/skill, or a memory's own type such as feedback)"
            }
            MemoryField::Name => "Memory name (from frontmatter or filename)",
            MemoryField::Description => "Memory description (from frontmatter)",
            MemoryField::ModifiedAt => "File modified time",
            MemoryField::CreatedAt => "File creation time (birthtime)",
            MemoryField::Size => "File size in bytes",
            MemoryField::Lines => "Number of lines",
            MemoryField::FileName => "File name",
            MemoryField::Path => "File path",
            MemoryField::Body => "Memory body content",
            MemoryField::Matched => "Matched search snippet",
        }
    }

    pub fn is_numeric(&self) -> bool {
        matches!(self, MemoryField::Size | MemoryField::Lines)
    }

    pub fn example(&self) -> &'static str {
        match self {
            MemoryField::Agent => "claude",
            MemoryField::Project => "myapp",
            MemoryField::Type => "feedback",
            MemoryField::Name => "fzf/peco embed support keep",
            MemoryField::Description => "ahs should keep fzf/peco embedded...",
            MemoryField::ModifiedAt => "2026-03-21 15:16",
            MemoryField::CreatedAt => "2026-03-20 10:00",
            MemoryField::Size => "720",
            MemoryField::Lines => "11",
            MemoryField::FileName => "feedback_fzf_embed.md",
            MemoryField::Path => "~/.claude/projects/-Users-.../memory/feedback_fzf.md",
            MemoryField::Body => "Memory content text...",
            MemoryField::Matched => "...matched line...",
        }
    }
}

impl FromStr for MemoryField {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "agent" => Ok(MemoryField::Agent),
            "project" => Ok(MemoryField::Project),
            "type" => Ok(MemoryField::Type),
            "name" => Ok(MemoryField::Name),
            "description" => Ok(MemoryField::Description),
            "modified_at" => Ok(MemoryField::ModifiedAt),
            "created_at" => Ok(MemoryField::CreatedAt),
            "size" => Ok(MemoryField::Size),
            "lines" => Ok(MemoryField::Lines),
            "file_name" => Ok(MemoryField::FileName),
            "path" => Ok(MemoryField::Path),
            "body" => Ok(MemoryField::Body),
            "matched" => Ok(MemoryField::Matched),
            _ => Err(format!(
                "unknown field '{}'. available: {}",
                s,
                MemoryField::all_names()
            )),
        }
    }
}
