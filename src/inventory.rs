use crate::agents::common::{canonical_home, format_mtime};
use crate::cli::Field;
use crate::color::{BOLD, DIM, RESET};
use crate::{agents, cli, collector, color, config, remote, resolver};
use std::collections::BTreeMap;
use std::fs;
use std::time::SystemTime;

/// One row of `agents`: a configured agent (or a remote-only one) with its
/// session count and latest activity.
struct AgentRow {
    id: String,
    description: String,
    capabilities: String,
    patterns: String,
    subagent_patterns: String,
    project_desc: &'static str,
    plugin: &'static str,
    disabled: bool,
    remote: String,
    sessions: usize,
    latest: String,
}

/// Capability names an agent's plugin advertises, in display order.
fn agent_capabilities(agent: &config::AgentDef) -> Vec<&'static str> {
    let p = agent.plugin;
    let mut v = Vec::new();
    if p.can_search() {
        v.push("search");
    }
    if p.can_get() {
        v.push("get");
    }
    if p.can_resume() {
        v.push("resume");
    }
    if p.can_detect_running() {
        v.push("running");
    }
    // Memory files are found through the built-in agent's own locations, so a
    // custom alias of the same plugin lists none.
    if agent.is_builtin && p.can_memory() {
        v.push("memory");
    }
    v
}

struct AgentStats {
    total: usize,
    latest: SystemTime,
    cwd_count: usize,
    cwd_latest: Option<SystemTime>,
}

fn collect_stats(filter: &cli::FilterArgs) -> Result<BTreeMap<&'static str, AgentStats>, String> {
    let home = canonical_home();
    let cwd = std::env::current_dir()
        .ok()
        .and_then(|p| fs::canonicalize(&p).ok())
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();

    let since = filter.since_time()?;
    let until = filter.until_time()?;

    let files = collector::collect_files(filter.scan);

    let resolve_fields = [Field::Cwd];
    let mut stats: BTreeMap<&str, AgentStats> = BTreeMap::new();

    for (path, mtime) in &files {
        // Apply time filters
        if let Some(since) = since
            && *mtime < since
        {
            continue;
        }
        if let Some(until) = until
            && *mtime > until
        {
            continue;
        }

        let agent = config::find_agent_for_path(path);
        let plugin = agent
            .map(|a| a.plugin)
            .unwrap_or_else(agents::unknown_plugin);
        let id = agent.map(|a| a.id.as_str()).unwrap_or("unknown");

        let fields = resolver::resolve_fields(
            path,
            plugin,
            *mtime,
            &home,
            &resolve_fields,
            &Default::default(),
        );
        let session_cwd = fields.get(&Field::Cwd).map(|v| v.as_str()).unwrap_or("");
        let in_cwd = session_cwd == cwd;

        let entry = stats.entry(id).or_insert(AgentStats {
            total: 0,
            latest: SystemTime::UNIX_EPOCH,
            cwd_count: 0,
            cwd_latest: None,
        });
        entry.total += 1;
        if *mtime > entry.latest {
            entry.latest = *mtime;
        }
        if in_cwd {
            entry.cwd_count += 1;
            if entry.cwd_latest.is_none_or(|t| *mtime > t) {
                entry.cwd_latest = Some(*mtime);
            }
        }
    }

    Ok(stats)
}
fn local_rows(filter: &cli::FilterArgs, stats: &BTreeMap<&str, AgentStats>) -> Vec<AgentRow> {
    // `-a` widens the counts from the current directory to every session.
    let scoped = !filter.all;

    // The configured inventory drives the output, so agents with no session
    // files still appear (with zero sessions) — the `list-agents` superset.
    let mut rows: Vec<AgentRow> = Vec::new();
    let mut push_local = |agent: &config::AgentDef, stats: Option<&AgentStats>| {
        let (sessions, latest) = match stats {
            Some(s) if scoped => (
                s.cwd_count,
                s.cwd_latest.map(format_mtime).unwrap_or_default(),
            ),
            Some(s) => (s.total, format_mtime(s.latest)),
            None => (0, String::new()),
        };
        rows.push(AgentRow {
            id: agent.id.clone(),
            description: agent.description.clone(),
            capabilities: agent_capabilities(agent).join(","),
            patterns: agent.glob_patterns.join(","),
            subagent_patterns: agent.subagent_patterns.join(","),
            project_desc: agent.plugin.project_desc(),
            plugin: agent.plugin.id(),
            disabled: agent.disabled,
            remote: String::new(),
            sessions,
            latest,
        });
    };
    for agent in config::agents() {
        if let Some(only) = &filter.agent
            && &agent.id != only
        {
            continue;
        }
        push_local(agent, stats.get(agent.id.as_str()));
    }
    // Sessions that match no configured agent would otherwise vanish from the
    // summary; keep them under their (usually "unknown") bucket.
    for (id, s) in stats {
        if config::agents().iter().any(|a| a.id == *id) {
            continue;
        }
        if let Some(only) = filter.agent.as_deref()
            && only != *id
        {
            continue;
        }
        let (sessions, latest) = if scoped {
            (
                s.cwd_count,
                s.cwd_latest.map(format_mtime).unwrap_or_default(),
            )
        } else {
            (s.total, format_mtime(s.latest))
        };
        rows.push(AgentRow {
            id: (*id).to_string(),
            description: String::new(),
            capabilities: String::new(),
            patterns: String::new(),
            subagent_patterns: String::new(),
            project_desc: "",
            plugin: "unknown",
            disabled: false,
            remote: String::new(),
            sessions,
            latest,
        });
    }

    rows
}
/// `agents`: one row per configured agent (built-in and ~/.ai-historyrc),
/// including agents with zero sessions, each with its session count and latest
/// activity. Merges the session summary of the old `agent` command with the
/// provider inventory of the old `list-agents`. Without `-a` the counts are
/// scoped to the current directory, like `list`.
pub(super) fn run(
    filter: &cli::FilterArgs,
    output_format: cli::OutputFormat,
) -> Result<(), String> {
    let stats = collect_stats(filter)?;
    let mut rows = local_rows(filter, &stats);
    if !filter.remote.is_empty() {
        let remotes = remote::resolve_remotes(&filter.remote)?;
        for (remote_name, rs) in remote::fetch_remote_agent_stats(&remotes, filter) {
            let known = config::agents().iter().find(|a| a.id == rs.agent);
            rows.push(AgentRow {
                id: rs.agent,
                description: known.map(|a| a.description.clone()).unwrap_or_default(),
                capabilities: known
                    .map(|a| agent_capabilities(a).join(","))
                    .unwrap_or_default(),
                patterns: known.map(|a| a.glob_patterns.join(",")).unwrap_or_default(),
                subagent_patterns: known
                    .map(|a| a.subagent_patterns.join(","))
                    .unwrap_or_default(),
                project_desc: known.map(|a| a.plugin.project_desc()).unwrap_or(""),
                plugin: known.map(|a| a.plugin.id()).unwrap_or("unknown"),
                disabled: false,
                remote: remote_name,
                sessions: rs.sessions,
                latest: rs.latest,
            });
        }
    }

    // Agents that actually have sessions lead; ties keep the configured
    // (id-ascending) order.
    rows.sort_by(|a, b| b.sessions.cmp(&a.sessions).then_with(|| a.id.cmp(&b.id)));

    print_rows(&rows, output_format);
    Ok(())
}

fn print_json(rows: &[AgentRow]) {
    for row in rows {
        let mut obj = serde_json::Map::new();
        obj.insert("id".to_string(), serde_json::Value::String(row.id.clone()));
        obj.insert(
            "description".to_string(),
            serde_json::Value::String(row.description.clone()),
        );
        obj.insert(
            "capabilities".to_string(),
            serde_json::Value::Array(
                row.capabilities
                    .split(',')
                    .filter(|c| !c.is_empty())
                    .map(|c| serde_json::Value::String(c.to_string()))
                    .collect(),
            ),
        );
        obj.insert(
            "patterns".to_string(),
            serde_json::Value::Array(
                row.patterns
                    .split(',')
                    .filter(|p| !p.is_empty())
                    .map(|p| serde_json::Value::String(p.to_string()))
                    .collect(),
            ),
        );
        obj.insert(
            "subagent_patterns".to_string(),
            serde_json::Value::Array(
                row.subagent_patterns
                    .split(',')
                    .filter(|p| !p.is_empty())
                    .map(|p| serde_json::Value::String(p.to_string()))
                    .collect(),
            ),
        );
        obj.insert(
            "project_desc".to_string(),
            serde_json::Value::String(row.project_desc.to_string()),
        );
        obj.insert(
            "plugin".to_string(),
            serde_json::Value::String(row.plugin.to_string()),
        );
        obj.insert(
            "disabled".to_string(),
            serde_json::Value::Bool(row.disabled),
        );
        if !row.remote.is_empty() {
            obj.insert(
                "remote".to_string(),
                serde_json::Value::String(row.remote.clone()),
            );
        }
        obj.insert(
            "sessions".to_string(),
            serde_json::Value::Number(row.sessions.into()),
        );
        obj.insert(
            "latest".to_string(),
            serde_json::Value::String(row.latest.clone()),
        );
        println!("{}", serde_json::Value::Object(obj));
    }
}
fn print_rows(rows: &[AgentRow], output_format: cli::OutputFormat) {
    let display_label = |row: &AgentRow| -> String {
        if row.remote.is_empty() {
            row.id.clone()
        } else {
            format!("{} ({})", row.id, row.remote)
        }
    };

    match output_format {
        cli::OutputFormat::Json => print_json(rows),
        cli::OutputFormat::Ltsv => {
            for row in rows {
                let mut line = format!(
                    "id:{}\tsessions:{}\tlatest:{}\tcapabilities:{}\tpatterns:{}\tplugin:{}",
                    row.id, row.sessions, row.latest, row.capabilities, row.patterns, row.plugin
                );
                if !row.remote.is_empty() {
                    line.push_str(&format!("\tremote:{}", row.remote));
                }
                println!("{line}");
            }
        }
        cli::OutputFormat::Table => {
            let is_tty = color::use_color();
            let (b, d, r) = if is_tty {
                (BOLD, DIM, RESET)
            } else {
                ("", "", "")
            };
            let labels: Vec<String> = rows.iter().map(display_label).collect();
            let agent_w = labels.iter().map(|l| l.len()).max().unwrap_or(5).max(5);
            let count_w = rows
                .iter()
                .map(|row| row.sessions.to_string().len())
                .max()
                .unwrap_or(8)
                .max(8);
            println!(
                "{d}{:<agent_w$}  {:>count_w$}  LATEST{r}",
                "AGENT", "SESSIONS"
            );
            for (label, row) in labels.iter().zip(rows.iter()) {
                println!(
                    "{b}{:<agent_w$}{r}  {:>count_w$}  {d}{}{r}",
                    label, row.sessions, row.latest
                );
            }
        }
        cli::OutputFormat::Pretty => {
            for row in rows {
                let status = if row.disabled { " (disabled)" } else { "" };
                let count = if row.sessions == 1 {
                    "1 session".to_string()
                } else {
                    format!("{} sessions", row.sessions)
                };
                let latest = if row.latest.is_empty() {
                    String::new()
                } else {
                    format!(", latest {}", row.latest)
                };
                println!("{}{}", display_label(row), status);
                println!("{:<14}{count}{latest}", "");
                if !row.description.is_empty() {
                    println!("{:<14}{}", "", row.description);
                }
                if !row.patterns.is_empty() {
                    println!("{:<14}Patterns:     {}", "", row.patterns);
                }
                if !row.subagent_patterns.is_empty() {
                    println!("{:<14}Subagents:    {}", "", row.subagent_patterns);
                }
                if !row.capabilities.is_empty() {
                    println!("{:<14}Capabilities: {}", "", row.capabilities);
                }
                if !row.project_desc.is_empty() {
                    println!("{:<14}Project:      {}", "", row.project_desc);
                }
                println!();
            }
        }
        cli::OutputFormat::Tsv => {
            // Only emit the `remote` column when at least one row has it, so
            // local-only invocations keep the legacy 3-column shape.
            let has_remote = rows.iter().any(|row| !row.remote.is_empty());
            for row in rows {
                if has_remote {
                    println!(
                        "{}\t{}\t{}\t{}",
                        row.id, row.remote, row.sessions, row.latest
                    );
                } else {
                    println!("{}\t{}\t{}", row.id, row.sessions, row.latest);
                }
            }
        }
    }
}
