use super::*;

/// Get the color for a project field.
pub fn project_field_color(field: &ProjectField) -> &'static str {
    match field {
        ProjectField::Project => GREEN,
        ProjectField::ProjectRaw => DIM,
        ProjectField::Cwd => MAGENTA,
        ProjectField::SessionCount => BOLD,
        ProjectField::Sessions => DIM,
        ProjectField::Agents => CYAN,
        ProjectField::LastModifiedAt | ProjectField::FirstCreatedAt => BLUE,
    }
}

/// Colorize a project field value.
fn colorize_project(field: &ProjectField, val: &str) -> String {
    color::colorize(project_field_color(field), val)
}

/// Output project records in the requested format.
pub fn output_projects(
    records: &[std::collections::BTreeMap<ProjectField, String>],
    fields: &[ProjectField],
    format: &OutputFormat,
) {
    match format {
        OutputFormat::Pretty | OutputFormat::Table => output_projects_table(records, fields),
        OutputFormat::Tsv => output_projects_tsv(records, fields),
        OutputFormat::Ltsv => output_projects_ltsv(records, fields),
        OutputFormat::Json => output_projects_jsonl(records, fields),
    }
}

fn output_projects_table(
    records: &[std::collections::BTreeMap<ProjectField, String>],
    fields: &[ProjectField],
) {
    let is_tty = color::use_color();

    let rows: Vec<Vec<String>> = records
        .iter()
        .map(|record| {
            fields
                .iter()
                .map(|f| {
                    let val = record.get(f).map(|v| v.as_str()).unwrap_or("");
                    sanitize_for_display(val)
                })
                .collect()
        })
        .collect();

    let header: Vec<String> = fields.iter().map(|f| f.name().to_uppercase()).collect();
    let mut all_rows = vec![header.clone()];
    all_rows.extend(rows.iter().cloned());
    let widths = compute_column_widths(&all_rows);
    let colors: Vec<&str> = if is_tty {
        fields.iter().map(|f| project_field_color(f)).collect()
    } else {
        Vec::new()
    };

    if is_tty {
        println!("{}{}{}", DIM, format_columns(&header, &widths, &[]), RESET);
    } else {
        println!("{}", format_columns(&header, &widths, &[]));
    }

    for row in &rows {
        println!("{}", format_columns(row, &widths, &colors));
    }
}

fn output_projects_tsv(
    records: &[std::collections::BTreeMap<ProjectField, String>],
    fields: &[ProjectField],
) {
    let is_tty = color::use_color();
    for record in records {
        let values: Vec<String> = fields
            .iter()
            .map(|f| {
                let val = record.get(f).map(|v| v.as_str()).unwrap_or("");
                let escaped = escape_tsv(val);
                if is_tty {
                    colorize_project(f, &escaped)
                } else {
                    escaped
                }
            })
            .collect();
        println!("{}", values.join("\t"));
    }
}

fn output_projects_ltsv(
    records: &[std::collections::BTreeMap<ProjectField, String>],
    fields: &[ProjectField],
) {
    for record in records {
        let pairs: Vec<String> = fields
            .iter()
            .map(|f| {
                let val = record.get(f).map(|v| v.as_str()).unwrap_or("");
                format!("{}:{}", f.name(), escape_tsv(val))
            })
            .collect();
        println!("{}", pairs.join("\t"));
    }
}

fn output_projects_jsonl(
    records: &[std::collections::BTreeMap<ProjectField, String>],
    fields: &[ProjectField],
) {
    for record in records {
        let mut map = serde_json::Map::new();
        for field in fields {
            let val = record.get(field).cloned().unwrap_or_default();
            // sessions as JSON array
            if *field == ProjectField::Sessions
                && let Ok(arr) = serde_json::from_str::<serde_json::Value>(&val)
            {
                map.insert(field.name().to_string(), arr);
                continue;
            }
            // session_count as number
            if *field == ProjectField::SessionCount
                && let Ok(n) = val.parse::<u64>()
            {
                map.insert(
                    field.name().to_string(),
                    serde_json::Value::Number(n.into()),
                );
                continue;
            }
            map.insert(field.name().to_string(), serde_json::Value::String(val));
        }
        if let Ok(json) = serde_json::to_string(&map) {
            println!("{}", json);
        }
    }
}

/// Get the color for a memory field.
pub fn memory_field_color(field: &MemoryField) -> &'static str {
    match field {
        MemoryField::Agent => CYAN,
        MemoryField::Project => GREEN,
        MemoryField::Type => BOLD,
        MemoryField::Name => "",
        MemoryField::Description => DIM,
        MemoryField::ModifiedAt | MemoryField::CreatedAt => BLUE,
        MemoryField::Size | MemoryField::Lines => DIM,
        MemoryField::FileName => "",
        MemoryField::Path => MAGENTA,
        MemoryField::Body => "",
        MemoryField::Matched => YELLOW,
    }
}

/// Colorize a memory field value.
fn colorize_memory(field: &MemoryField, val: &str) -> String {
    color::colorize(memory_field_color(field), val)
}

/// Output memory records in the requested format.
pub fn output_memory(
    records: &[std::collections::BTreeMap<MemoryField, String>],
    fields: &[MemoryField],
    format: &OutputFormat,
    query: &str,
) {
    match format {
        OutputFormat::Pretty | OutputFormat::Table => output_memory_table(records, fields, query),
        OutputFormat::Tsv => output_memory_tsv(records, fields, query),
        OutputFormat::Ltsv => output_memory_ltsv(records, fields),
        OutputFormat::Json => output_memory_jsonl(records, fields),
    }
}

fn output_memory_table(
    records: &[std::collections::BTreeMap<MemoryField, String>],
    fields: &[MemoryField],
    query: &str,
) {
    let is_tty = color::use_color();
    let highlight_re = if is_tty && !query.is_empty() {
        Regex::new(&format!("(?i){}", query)).ok()
    } else {
        None
    };

    let rows: Vec<Vec<String>> = records
        .iter()
        .map(|record| {
            fields
                .iter()
                .map(|f| {
                    let val = record.get(f).map(|v| v.as_str()).unwrap_or("");
                    sanitize_for_display(val)
                })
                .collect()
        })
        .collect();

    let header: Vec<String> = fields.iter().map(|f| f.name().to_uppercase()).collect();
    let mut all_rows = vec![header.clone()];
    all_rows.extend(rows.iter().cloned());
    let widths = compute_column_widths(&all_rows);
    let colors: Vec<&str> = if is_tty {
        fields.iter().map(|f| memory_field_color(f)).collect()
    } else {
        Vec::new()
    };

    if is_tty {
        println!("{}{}{}", DIM, format_columns(&header, &widths, &[]), RESET);
    } else {
        println!("{}", format_columns(&header, &widths, &[]));
    }

    for row in &rows {
        let formatted = format_columns(row, &widths, &colors);
        if let Some(ref re) = highlight_re {
            println!("{}", highlight_matches(&formatted, re));
        } else {
            println!("{}", formatted);
        }
    }
}

fn output_memory_tsv(
    records: &[std::collections::BTreeMap<MemoryField, String>],
    fields: &[MemoryField],
    query: &str,
) {
    let is_tty = color::use_color();
    let highlight_re = if is_tty && !query.is_empty() {
        Regex::new(&format!("(?i){}", query)).ok()
    } else {
        None
    };

    for record in records {
        let values: Vec<String> = fields
            .iter()
            .map(|f| {
                let val = record.get(f).map(|v| v.as_str()).unwrap_or("");
                let escaped = escape_tsv(val);
                if is_tty {
                    colorize_memory(f, &escaped)
                } else {
                    escaped
                }
            })
            .collect();
        let line = values.join("\t");
        if let Some(ref re) = highlight_re {
            println!("{}", highlight_matches(&line, re));
        } else {
            println!("{}", line);
        }
    }
}

fn output_memory_ltsv(
    records: &[std::collections::BTreeMap<MemoryField, String>],
    fields: &[MemoryField],
) {
    for record in records {
        let pairs: Vec<String> = fields
            .iter()
            .map(|f| {
                let val = record.get(f).map(|v| v.as_str()).unwrap_or("");
                format!("{}:{}", f.name(), escape_tsv(val))
            })
            .collect();
        println!("{}", pairs.join("\t"));
    }
}

fn output_memory_jsonl(
    records: &[std::collections::BTreeMap<MemoryField, String>],
    fields: &[MemoryField],
) {
    for record in records {
        let mut map = serde_json::Map::new();
        for field in fields {
            let val = record.get(field).cloned().unwrap_or_default();
            map.insert(field.name().to_string(), serde_json::Value::String(val));
        }
        if let Ok(json) = serde_json::to_string(&map) {
            println!("{}", json);
        }
    }
}
