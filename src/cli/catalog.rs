use super::*;

#[derive(Parser, Debug)]
pub struct MemoryArgs {
    /// Select output fields (comma-separated, replaces defaults)
    #[arg(short = 'o', long = "fields")]
    pub fields: Option<String>,

    /// Add fields to defaults (comma-separated)
    #[arg(short = 'O', long = "extra-fields")]
    extra_fields: Option<String>,

    /// Output as table (default on TTY)
    #[arg(long = "table", conflicts_with_all = ["tsv", "ltsv", "json"])]
    table: bool,

    /// Output as TSV (tab-separated values; default when piped)
    #[arg(long = "tsv", conflicts_with_all = ["table", "ltsv", "json"])]
    tsv: bool,

    /// Output as LTSV (Labeled Tab-Separated Values)
    #[arg(long = "ltsv", conflicts_with_all = ["table", "json", "tsv"])]
    ltsv: bool,

    /// Output as JSON Lines
    #[arg(long = "json", conflicts_with_all = ["table", "ltsv", "tsv"])]
    pub json: bool,

    /// Output format: json, table, tsv, ltsv, pretty (alias for the flags above)
    #[arg(long = "format", value_name = "FORMAT", conflicts_with_all = ["table", "tsv", "ltsv", "json"])]
    pub format: Option<FormatFlag>,

    /// Set by an explicit `--format pretty`: force the human layout even when
    /// stdout is not a terminal.
    #[arg(skip)]
    pretty: bool,

    /// Sort by field (default: modified_at)
    #[arg(short = 'S', long = "sort")]
    sort: Option<String>,

    /// Sort ascending
    #[arg(long = "asc", conflicts_with = "desc")]
    asc: bool,

    /// Sort descending (default)
    #[arg(long = "desc", conflicts_with = "asc")]
    desc: bool,

    /// Filter by memory type (instruction/rule/memory/skill, or a memory's own type such as feedback)
    #[arg(short = 't', long = "type")]
    pub memory_type: Option<String>,

    /// List available output fields and exit (use with --json for machine-readable output)
    #[arg(short = 'L', long = "list-fields")]
    pub field_list: bool,
}

impl MemoryArgs {
    /// Translate `--format` into the flags above.
    pub fn apply_format(&mut self) -> Result<(), String> {
        apply_format(
            self.format,
            "memory",
            &mut self.json,
            &mut self.table,
            &mut self.tsv,
            &mut self.ltsv,
            &mut self.pretty,
        )
    }

    pub fn wants_pager(&self) -> bool {
        !self.json && !self.ltsv && !self.tsv && !self.table && !self.field_list
    }
}

#[derive(Debug)]
pub struct MemoryResolvedArgs {
    pub fields: Vec<MemoryField>,
    pub output_format: OutputFormat,
    pub sort_order: SortOrder,
    pub sort_field: MemoryField,
    pub memory_type: Option<String>,
}

impl MemoryResolvedArgs {
    pub fn from_args(raw: MemoryArgs) -> Result<Self, String> {
        let output_format =
            OutputFormat::from_flags(raw.json, raw.ltsv, raw.tsv, raw.table, raw.pretty);
        let sort_order = SortOrder::from_flag(raw.asc);
        let sort_field = match raw.sort.as_deref() {
            Some(s) => s.parse::<MemoryField>()?,
            None => MemoryField::ModifiedAt,
        };

        let default_fields = vec![
            MemoryField::Agent,
            MemoryField::Project,
            MemoryField::Type,
            MemoryField::Name,
            MemoryField::ModifiedAt,
            MemoryField::Description,
        ];
        let fields = if let Some(ref f) = raw.fields {
            parse_field_list(f)?
        } else if let Some(ref f) = raw.extra_fields {
            let mut fields = default_fields;
            fields.extend(parse_field_list::<MemoryField>(f)?);
            fields
        } else {
            default_fields
        };

        Ok(MemoryResolvedArgs {
            fields,
            output_format,
            sort_order,
            sort_field,
            memory_type: raw.memory_type,
        })
    }

    /// Build args for `ai-history memory -i` (includes Path for key; sort matches list output).
    pub fn from_args_interactive(raw: &MemoryArgs) -> Result<Self, String> {
        let sort_order = SortOrder::Desc;
        let sort_field = match raw.sort.as_deref() {
            Some(s) => s.parse::<MemoryField>()?,
            None => MemoryField::ModifiedAt,
        };

        let mut fields: Vec<MemoryField> = if let Some(ref f) = raw.fields {
            parse_field_list(f)?
        } else {
            vec![
                MemoryField::Agent,
                MemoryField::Project,
                MemoryField::Type,
                MemoryField::Name,
                MemoryField::ModifiedAt,
            ]
        };

        // Ensure Path is always present (used as key for selection)
        if !fields.contains(&MemoryField::Path) {
            fields.insert(0, MemoryField::Path);
        } else if fields[0] != MemoryField::Path {
            fields.retain(|&x| x != MemoryField::Path);
            fields.insert(0, MemoryField::Path);
        }

        Ok(MemoryResolvedArgs {
            fields,
            output_format: OutputFormat::Tsv,
            sort_order,
            sort_field,
            memory_type: raw.memory_type.clone(),
        })
    }
}

#[derive(Parser, Debug)]
pub struct ProjectsArgs {
    /// Select output fields (comma-separated, replaces defaults)
    #[arg(short = 'o', long = "fields")]
    pub fields: Option<String>,

    /// Add fields to defaults (comma-separated)
    #[arg(short = 'O', long = "extra-fields")]
    extra_fields: Option<String>,

    /// Output as table (default on TTY)
    #[arg(long = "table", conflicts_with_all = ["tsv", "ltsv", "json"])]
    table: bool,

    /// Output as TSV (tab-separated values; default when piped)
    #[arg(long = "tsv", conflicts_with_all = ["table", "ltsv", "json"])]
    tsv: bool,

    /// Output as LTSV (Labeled Tab-Separated Values)
    #[arg(long = "ltsv", conflicts_with_all = ["table", "json", "tsv"])]
    ltsv: bool,

    /// Output as JSON Lines
    #[arg(long = "json", conflicts_with_all = ["table", "ltsv", "tsv"])]
    pub json: bool,

    /// Output format: json, table, tsv, ltsv, pretty (alias for the flags above)
    #[arg(long = "format", value_name = "FORMAT", conflicts_with_all = ["table", "tsv", "ltsv", "json"])]
    pub format: Option<FormatFlag>,

    /// Set by an explicit `--format pretty`: force the human layout even when
    /// stdout is not a terminal.
    #[arg(skip)]
    pretty: bool,

    /// Sort by field (default: last_modified_at)
    #[arg(short = 'S', long = "sort")]
    sort: Option<String>,

    /// Sort ascending
    #[arg(long = "asc", conflicts_with = "desc")]
    asc: bool,

    /// Sort descending (default)
    #[arg(long = "desc", conflicts_with = "asc")]
    desc: bool,

    /// List available output fields and exit (use with --json for machine-readable output)
    #[arg(short = 'L', long = "list-fields")]
    pub field_list: bool,
}

impl ProjectsArgs {
    /// Whether LTSV format is requested (for -i mode: selector display format).
    pub fn ltsv(&self) -> bool {
        self.ltsv
    }

    /// Translate `--format` into the flags above.
    pub fn apply_format(&mut self) -> Result<(), String> {
        apply_format(
            self.format,
            "project",
            &mut self.json,
            &mut self.table,
            &mut self.tsv,
            &mut self.ltsv,
            &mut self.pretty,
        )
    }

    pub fn wants_pager(&self) -> bool {
        !self.json && !self.ltsv && !self.tsv && !self.table && !self.field_list
    }
}

#[derive(Debug)]
pub struct ProjectsResolvedArgs {
    pub fields: Vec<ProjectField>,
    pub output_format: OutputFormat,
    pub sort_order: SortOrder,
    pub sort_field: ProjectField,
}

impl ProjectsResolvedArgs {
    pub fn from_args(raw: ProjectsArgs) -> Result<Self, String> {
        let output_format =
            OutputFormat::from_flags(raw.json, raw.ltsv, raw.tsv, raw.table, raw.pretty);
        let sort_order = SortOrder::from_flag(raw.asc);
        let sort_field = match raw.sort.as_deref() {
            Some(s) => s.parse::<ProjectField>()?,
            None => ProjectField::LastModifiedAt,
        };

        let default_fields = vec![
            ProjectField::Project,
            ProjectField::SessionCount,
            ProjectField::LastModifiedAt,
            ProjectField::Agents,
        ];
        let fields = if let Some(ref f) = raw.fields {
            parse_field_list(f)?
        } else if let Some(ref f) = raw.extra_fields {
            let mut fields = default_fields;
            fields.extend(parse_field_list::<ProjectField>(f)?);
            fields
        } else {
            default_fields
        };

        Ok(ProjectsResolvedArgs {
            fields,
            output_format,
            sort_order,
            sort_field,
        })
    }

    /// Build args for `ai-history projects -i` (includes cwd for the first column; sort matches list output).
    pub fn from_interactive(raw: &ProjectsArgs) -> Result<Self, String> {
        let sort_order = SortOrder::Desc;
        let sort_field = match raw.sort.as_deref() {
            Some(s) => s.parse::<ProjectField>()?,
            None => ProjectField::LastModifiedAt,
        };

        let mut fields: Vec<ProjectField> = if let Some(ref f) = raw.fields {
            parse_field_list(f)?
        } else {
            vec![
                ProjectField::Project,
                ProjectField::SessionCount,
                ProjectField::LastModifiedAt,
            ]
        };

        if !fields.contains(&ProjectField::Cwd) {
            fields.insert(0, ProjectField::Cwd);
        } else if fields[0] != ProjectField::Cwd {
            fields.retain(|&x| x != ProjectField::Cwd);
            fields.insert(0, ProjectField::Cwd);
        }

        Ok(ProjectsResolvedArgs {
            fields,
            output_format: OutputFormat::Tsv,
            sort_order,
            sort_field,
        })
    }
}
