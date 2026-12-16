use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

use serde::Deserialize;

use crate::agents::{self, AgentPlugin};

static AGENT_REGISTRY: OnceLock<Vec<AgentDef>> = OnceLock::new();
static REMOTE_REGISTRY: OnceLock<Vec<RemoteDef>> = OnceLock::new();

/// Runtime agent definition (built-in + config merged).
pub struct AgentDef {
    pub id: String,
    pub plugin: &'static dyn AgentPlugin,
    pub glob_patterns: Vec<String>,
    pub path_markers: Vec<String>,
    /// Extra patterns without a marker of their own: their matches are used
    /// only when they already map back to this agent's plugin.
    pub unattributed_patterns: Vec<String>,
    /// Built-in locations of subagent transcripts the main patterns miss,
    /// collected only when subagents are included.
    pub subagent_patterns: Vec<String>,
    pub disabled: bool,
    pub description: String,
    pub is_builtin: bool,
}

impl AgentDef {
    pub fn matches_path(&self, path: &Path) -> bool {
        let s = path.to_string_lossy();
        self.path_markers.iter().any(|marker| s.contains(marker))
    }
}

/// Remote host definition for SSH session aggregation.
pub struct RemoteDef {
    pub name: String,
    pub host: String,
    pub ai_history_path: String,
}

/// TOML deserialization structures.
#[derive(Deserialize, Default)]
struct AhrcConfig {
    #[serde(default)]
    agents: HashMap<String, AgentEntry>,
    #[serde(default)]
    remotes: HashMap<String, RemoteEntry>,
}

#[derive(Deserialize, Default)]
struct AgentEntry {
    plugin: Option<String>,
    file_patterns: Option<Vec<String>>,
    extra_patterns: Option<Vec<String>>,
    disabled: Option<bool>,
}

#[derive(Deserialize, Default)]
struct RemoteEntry {
    /// Optional in TOML so that one malformed `[remotes.*]` entry does not
    /// invalidate the entire `~/.ai-historyrc` parse. Required at the validation
    /// step in `load_remotes`.
    host: Option<String>,
    ai_history_path: Option<String>,
}

/// Built-in agent definition (env var + default directory prefix).
struct BuiltinInfo {
    env_var: &'static str,
    default_prefix: &'static str,
}

fn builtin_env_info(agent_id: &str) -> Option<BuiltinInfo> {
    match agent_id {
        "claude" => Some(BuiltinInfo {
            env_var: "CLAUDE_CONFIG_DIR",
            default_prefix: ".claude",
        }),
        "codex" => Some(BuiltinInfo {
            env_var: "CODEX_HOME",
            default_prefix: ".codex",
        }),
        "gemini" => Some(BuiltinInfo {
            env_var: "GEMINI_CLI_HOME",
            default_prefix: ".gemini",
        }),
        "copilot" => Some(BuiltinInfo {
            env_var: "COPILOT_HOME",
            default_prefix: ".copilot",
        }),
        // cursor-agent keeps projects/ under CURSOR_DATA_DIR; CURSOR_CONFIG_DIR
        // only moves its config files.
        "cursor" => Some(BuiltinInfo {
            env_var: "CURSOR_DATA_DIR",
            default_prefix: ".cursor",
        }),
        "grok" => Some(BuiltinInfo {
            env_var: "GROK_HOME",
            default_prefix: ".grok",
        }),
        // opencode follows the XDG base directory spec: $XDG_DATA_HOME/opencode.
        "opencode" => Some(BuiltinInfo {
            env_var: "XDG_DATA_HOME",
            default_prefix: ".local/share",
        }),
        // "agy": Antigravity CLI has no documented env var for its data dir
        // (~/.gemini/antigravity-cli); patterns are always home-relative.
        _ => None,
    }
}

/// Expand a leading `~/` to the home directory path.
fn expand_tilde(s: &str, home: &Path) -> String {
    if let Some(rest) = s.strip_prefix("~/") {
        home.join(rest).to_string_lossy().to_string()
    } else {
        s.to_string()
    }
}

/// Expand `~` to home directory. Validate that patterns start with `~/` or `/`.
fn expand_pattern(pattern: &str, home: &Path) -> Result<String, String> {
    if pattern.starts_with("~/") || pattern.starts_with('/') {
        Ok(expand_tilde(pattern, home))
    } else {
        Err(format!(
            "Invalid pattern '{}': must start with ~/ or /",
            pattern
        ))
    }
}

/// Derive path_markers from glob patterns.
/// Uses the fixed (non-glob) prefix of each pattern as the marker.
fn derive_path_markers(patterns: &[String]) -> Vec<String> {
    let mut markers = Vec::new();
    for pattern in patterns {
        // Take the path up to the first glob character
        let prefix: String = pattern
            .chars()
            .take_while(|c| !matches!(c, '*' | '?' | '['))
            .collect();
        // Trim trailing slash
        let prefix = prefix.trim_end_matches('/');
        if !prefix.is_empty() && !markers.contains(&prefix.to_string()) {
            markers.push(prefix.to_string());
        }
    }
    markers
}

/// Path marker for an `extra_patterns` entry of a built-in agent: the
/// literal part of the pattern. An exact path is its own marker, a glob
/// within the file name keeps the literal prefix (`~/archive/claude-*`),
/// and a glob spanning directories is cut back to a directory boundary
/// (`~/.c*/x.db` -> `~`). Markers are matched as substrings and the longest
/// wins, so a marker that also matches HOME itself (or an alias of it), or
/// part of another agent's default location (`~/.c*.db` -> `~/.c` inside
/// `~/.claude/`), would claim other agents' files and is not returned.
fn extra_path_marker(pattern: &str, home: &Path, other_patterns: &[String]) -> Option<String> {
    let fixed: String = pattern
        .chars()
        .take_while(|c| !matches!(c, '*' | '?' | '['))
        .collect();
    let marker = if pattern[fixed.len()..].contains('/') {
        &fixed[..fixed.rfind('/')?]
    } else {
        fixed.as_str()
    };
    let marker = marker.trim_end_matches('/');
    if marker.is_empty()
        || home.to_string_lossy().contains(marker)
        || other_patterns.iter().any(|p| p.contains(marker))
    {
        return None;
    }
    Some(marker.to_string())
}

/// Resolve the base directory for a built-in agent (respects env var override).
pub fn resolve_agent_base(agent_id: &str) -> Option<std::path::PathBuf> {
    let info = builtin_env_info(agent_id)?;
    if let Ok(custom_dir) = std::env::var(info.env_var) {
        let trimmed = custom_dir.trim();
        if !trimmed.is_empty() {
            let home = crate::agents::common::canonical_home();
            return Some(std::path::PathBuf::from(expand_tilde(trimmed, &home)));
        }
    }
    let home = crate::agents::common::canonical_home();
    Some(home.join(info.default_prefix))
}

/// Apply env var override to built-in patterns.
/// If the env var is set, replace the default prefix with the env var value.
fn apply_env_override(patterns: &[&str], home: &Path, info: &BuiltinInfo) -> Vec<String> {
    if let Ok(custom_dir) = std::env::var(info.env_var) {
        let trimmed = custom_dir.trim();
        if trimmed.is_empty() {
            return patterns
                .iter()
                .map(|p| home.join(p).to_string_lossy().to_string())
                .collect();
        }
        let custom_dir = expand_tilde(trimmed, home);
        let custom_dir = custom_dir.trim_end_matches('/');
        patterns
            .iter()
            .map(|p| {
                // Replace the default prefix (e.g., .claude) with custom dir
                if let Some(rest) = p.strip_prefix(info.default_prefix) {
                    format!("{}{}", custom_dir, rest)
                } else {
                    home.join(p).to_string_lossy().to_string()
                }
            })
            .collect()
    } else {
        patterns
            .iter()
            .map(|p| home.join(p).to_string_lossy().to_string())
            .collect()
    }
}

fn builtin_agents(home: &Path) -> Vec<AgentDef> {
    agents::all_plugins()
        .iter()
        .map(|plugin| {
            let id = plugin.id().to_string();
            let subagent_patterns = match builtin_env_info(&id) {
                Some(info) => apply_env_override(plugin.subagent_glob_patterns(), home, &info),
                None => plugin
                    .subagent_glob_patterns()
                    .iter()
                    .map(|p| home.join(p).to_string_lossy().to_string())
                    .collect(),
            };
            let (glob_patterns, env_overridden) = if let Some(info) = builtin_env_info(&id) {
                let patterns = apply_env_override(plugin.glob_patterns(), home, &info);
                let overridden = std::env::var(info.env_var)
                    .map(|v| !v.trim().is_empty())
                    .unwrap_or(false);
                (patterns, overridden)
            } else {
                let patterns = plugin
                    .glob_patterns()
                    .iter()
                    .map(|p| home.join(p).to_string_lossy().to_string())
                    .collect();
                (patterns, false)
            };
            let path_markers = if env_overridden {
                derive_path_markers(&glob_patterns)
            } else {
                plugin
                    .path_markers()
                    .iter()
                    .map(|s| s.to_string())
                    .collect()
            };
            AgentDef {
                id,
                plugin: *plugin,
                glob_patterns,
                path_markers,
                unattributed_patterns: Vec::new(),
                subagent_patterns,
                disabled: false,
                description: plugin.description().to_string(),
                is_builtin: true,
            }
        })
        .collect()
}

/// Load config and build agent + remote registries.
fn load_config(home: &Path) -> (Vec<AgentDef>, Vec<RemoteDef>) {
    let mut agents = builtin_agents(home);
    // Read ~/.ai-historyrc if it exists
    let ahrc_path = home.join(".ai-historyrc");
    let config = if ahrc_path.exists() {
        match std::fs::read_to_string(&ahrc_path) {
            Ok(content) => match toml::from_str::<AhrcConfig>(&content) {
                Ok(config) => config,
                Err(e) => {
                    eprintln!("Warning: failed to parse ~/.ai-historyrc: {}", e);
                    AhrcConfig::default()
                }
            },
            Err(e) => {
                eprintln!("Warning: failed to read ~/.ai-historyrc: {}", e);
                AhrcConfig::default()
            }
        }
    } else {
        return (agents, Vec::new());
    };

    apply_overrides(home, &mut agents, &config);
    let remotes = load_remotes(&config);
    (agents, remotes)
}

fn apply_overrides(home: &Path, agents: &mut Vec<AgentDef>, config: &AhrcConfig) {
    // Built-in locations, for rejecting extra-pattern markers that overlap them.
    let builtin_patterns: Vec<(String, Vec<String>)> = agents
        .iter()
        .map(|a| (a.id.clone(), a.glob_patterns.clone()))
        .collect();

    for (agent_id, entry) in &config.agents {
        if let Some(existing) = agents.iter_mut().find(|a| a.id == *agent_id) {
            // Override built-in agent
            if entry.disabled.unwrap_or(false) {
                existing.disabled = true;
            }
            if let Some(extra) = &entry.extra_patterns {
                for pattern in extra {
                    match expand_pattern(pattern, home) {
                        Ok(expanded) => {
                            // Paths collected from extra locations must still
                            // map back to this agent.
                            let other_patterns: Vec<String> = builtin_patterns
                                .iter()
                                .filter(|(id, _)| id != agent_id)
                                .flat_map(|(_, patterns)| patterns.iter().cloned())
                                .collect();
                            match extra_path_marker(&expanded, home, &other_patterns) {
                                Some(marker) => {
                                    if !existing.path_markers.contains(&marker) {
                                        existing.path_markers.push(marker);
                                    }
                                }
                                None => {
                                    eprintln!(
                                        "Warning: ~/.ai-historyrc [agents.{}]: extra pattern '{}' cannot be \
                                         told apart from HOME or another agent's directory; only \
                                         matches already inside this agent's own locations are used \
                                         (use a dedicated directory or name prefix)",
                                        agent_id, pattern
                                    );
                                    // Still scanned: matches under the agent's default
                                    // locations map back to it; the collector skips others.
                                    existing.unattributed_patterns.push(expanded.clone());
                                }
                            }
                            existing.glob_patterns.push(expanded);
                        }
                        Err(e) => {
                            eprintln!("Warning: ~/.ai-historyrc [agents.{}]: {}", agent_id, e)
                        }
                    }
                }
            }
        } else {
            // New custom agent
            let Some(plugin_name) = &entry.plugin else {
                eprintln!(
                    "Warning: ~/.ai-historyrc [agents.{}]: 'plugin' is required for custom agents",
                    agent_id
                );
                continue;
            };
            let Some(plugin) = agents::find_builtin_plugin(plugin_name) else {
                eprintln!(
                    "Warning: ~/.ai-historyrc [agents.{}]: unknown plugin '{}'",
                    agent_id, plugin_name
                );
                continue;
            };
            let Some(file_patterns) = &entry.file_patterns else {
                eprintln!(
                    "Warning: ~/.ai-historyrc [agents.{}]: 'file_patterns' is required for custom agents",
                    agent_id
                );
                continue;
            };

            let mut glob_patterns = Vec::new();
            for pattern in file_patterns {
                match expand_pattern(pattern, home) {
                    Ok(expanded) => glob_patterns.push(expanded),
                    Err(e) => eprintln!("Warning: ~/.ai-historyrc [agents.{}]: {}", agent_id, e),
                }
            }

            let path_markers = derive_path_markers(&glob_patterns);
            agents.push(AgentDef {
                id: agent_id.clone(),
                plugin,
                glob_patterns,
                path_markers,
                unattributed_patterns: Vec::new(),
                subagent_patterns: Vec::new(),
                disabled: entry.disabled.unwrap_or(false),
                description: plugin.description().to_string(),
                is_builtin: false,
            });
        }
    }
}

/// Load remote definitions from parsed config.
fn load_remotes(config: &AhrcConfig) -> Vec<RemoteDef> {
    let mut remotes = Vec::new();
    for (name, entry) in &config.remotes {
        let host = match entry.host.as_deref().map(str::trim) {
            Some(h) if !h.is_empty() => h.to_string(),
            _ => {
                eprintln!(
                    "Warning: remote '{}' is missing required `host`. Skipping.",
                    name
                );
                continue;
            }
        };
        let ai_history_path = entry
            .ai_history_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("ai-history")
            .to_string();
        if ai_history_path.starts_with('~')
            || (ai_history_path.contains('/') && !ai_history_path.starts_with('/'))
        {
            eprintln!(
                "Warning: remote '{}' has ai_history_path '{}' which is not an absolute path or bare command. \
                 Use an absolute path (e.g. /usr/local/bin/ai-history) or a bare command name (e.g. ai-history). Skipping.",
                name, ai_history_path
            );
            continue;
        }
        remotes.push(RemoteDef {
            name: name.clone(),
            host,
            ai_history_path,
        });
    }
    remotes.sort_by(|a, b| a.name.cmp(&b.name));
    remotes
}

/// Initialize the global agent and remote registries. Call once at startup.
pub fn init(home: &Path) {
    if AGENT_REGISTRY.get().is_some() && REMOTE_REGISTRY.get().is_some() {
        return;
    }
    let (agents, remotes) = load_config(home);
    AGENT_REGISTRY.get_or_init(|| agents);
    REMOTE_REGISTRY.get_or_init(|| remotes);
}

/// Get all agents (including disabled).
pub fn agents() -> &'static [AgentDef] {
    AGENT_REGISTRY
        .get()
        .expect("config::init() must be called before config::agents()")
}

/// Get all configured remotes.
pub fn remotes() -> &'static [RemoteDef] {
    REMOTE_REGISTRY
        .get()
        .expect("config::init() must be called before config::remotes()")
}

/// Find a remote by name.
pub fn find_remote(name: &str) -> Option<&'static RemoteDef> {
    remotes().iter().find(|r| r.name == name)
}

/// Get only active (non-disabled) agents.
pub fn active_agents() -> impl Iterator<Item = &'static AgentDef> {
    agents().iter().filter(|a| !a.disabled)
}

/// Find the best matching active agent for a path.
/// Prefers the agent with the longest matching path_marker (most specific match).
/// The longest match is chosen across *all* agents (including disabled ones) so
/// that disabling a specific agent (e.g. `agy` under `.gemini/antigravity-cli/`)
/// does not make its files fall through to a less specific agent (`gemini`).
pub fn find_agent_for_path(path: &Path) -> Option<&'static AgentDef> {
    best_agent_for_path(agents(), path)
}

fn best_agent_for_path<'a>(candidates: &'a [AgentDef], path: &Path) -> Option<&'a AgentDef> {
    let path_str = path.to_string_lossy();
    candidates
        .iter()
        .filter(|a| a.matches_path(path))
        .max_by_key(|a| {
            let longest = a
                .path_markers
                .iter()
                .filter(|m| path_str.contains(m.as_str()))
                .map(|m| m.len())
                .max()
                .unwrap_or(0);
            // On equal marker length prefer an active agent over a disabled one
            // (deterministic regardless of registry order).
            (longest, !a.disabled)
        })
        .filter(|a| !a.disabled)
}

/// Find an active agent's plugin by path.
pub fn find_plugin_for_path(path: &Path) -> &'static dyn AgentPlugin {
    find_agent_for_path(path)
        .map(|a| a.plugin)
        .unwrap_or_else(agents::unknown_plugin)
}

#[cfg(test)]
mod tests;
