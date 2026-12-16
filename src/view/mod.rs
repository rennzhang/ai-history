//! Presentation layer for `get` output.
//!
//! Everything a human reads — the meta header, turn grouping, folded process
//! messages, omission marks, the outline and the character budget — is built
//! here. `get.rs` only resolves arguments and hands the session over, and the
//! provider parsers under `agents/` never format anything.
//!
//! The marks themselves are defined once, in [`marks`].

pub(crate) mod marks;
mod render;
mod turn;

pub(crate) use marks::{DEFAULT_IMPLICIT_TURNS, DEFAULT_MAX_CHARS};
pub(crate) use render::{
    cap_record, render_json, render_outline, render_transcript, Fmt, Options,
};
pub(crate) use turn::Window;

/// Which sides of a turn `get` prints. Turn numbers stay global: a user
/// message still opens turn N even when `--kind assistant` hides it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoleFilter {
    pub user: bool,
    pub assistant: bool,
}

impl RoleFilter {
    pub const ALL: Self = Self {
        user: true,
        assistant: true,
    };

    pub fn from_flags(user: bool, assistant: bool) -> Self {
        if !user && !assistant {
            Self::ALL
        } else {
            Self { user, assistant }
        }
    }

    pub fn allows(self, role: crate::agents::MessageRole) -> bool {
        match role {
            crate::agents::MessageRole::User => self.user,
            crate::agents::MessageRole::Assistant => self.assistant,
        }
    }
}

/// Compile a case-insensitive matcher for the user pattern. The pattern is
/// `regex::escape`d before compilation, so it matches literal text — regex
/// metacharacters like `.` and `*` have no special meaning. Empty pattern
/// returns `Ok(None)`. Compilation failures (e.g. exceeding the regex size
/// limit) are surfaced as `Err` so `--highlight` doesn't silently no-op.
pub(crate) fn compile_highlight(pattern: &str) -> Result<Option<regex::Regex>, String> {
    if pattern.is_empty() {
        return Ok(None);
    }
    regex::RegexBuilder::new(&regex::escape(pattern))
        .case_insensitive(true)
        .build()
        .map(Some)
        .map_err(|e| format!("invalid --highlight pattern: {}", e))
}

/// Apply yellow-background highlighting to matching text.
/// Sets black fg + bright-yellow bg, and resets only fg/bg on exit
/// (\x1b[39;49m) so any surrounding DIM/BOLD attributes are preserved.
pub(crate) fn highlight_text(text: &str, re: &regex::Regex) -> String {
    const HL: &str = "\x1b[30;103m";
    const HL_END: &str = "\x1b[39;49m";
    re.replace_all(text, |caps: &regex::Captures| {
        format!("{}{}{}", HL, &caps[0], HL_END)
    })
    .into_owned()
}
