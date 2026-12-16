use super::*;

#[derive(Parser, Debug)]
pub struct ListArgs {
    #[command(flatten)]
    pub common: CommonArgs,

    /// Add fields to defaults (comma-separated)
    #[arg(short = 'O', long = "extra-fields")]
    extra_fields: Option<String>,

    /// Output as one-line table (default on TTY is multi-line list format)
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

    /// Max characters for transcript field
    #[arg(long = "transcript-limit", default_value_t = 500)]
    transcript_limit: usize,

    /// Max characters for auto-generated title (0 = no limit)
    #[arg(long = "title-limit", default_value_t = 50)]
    title_limit: usize,

    /// Sort by field (default: modified_at)
    #[arg(short = 'S', long = "sort")]
    sort: Option<String>,

    /// Sort ascending
    #[arg(long = "asc", conflicts_with = "desc")]
    asc: bool,

    /// Sort descending (default)
    #[arg(long = "desc", conflicts_with = "asc")]
    desc: bool,

    /// Max rows to return (0 = no limit); scanning continues past rejected
    /// files until the rows are found, bounded by --scan/-n
    #[arg(long = "limit", default_value_t = 0)]
    pub limit: usize,

    /// List available output fields and exit (use with --json for machine-readable output)
    #[arg(short = 'L', long = "list-fields")]
    pub field_list: bool,
}

impl ListArgs {
    /// Whether LTSV format is requested (for -i mode: selector display format).
    pub fn ltsv(&self) -> bool {
        self.ltsv
    }

    /// Translate `--format` into the flags above.
    pub fn apply_format(&mut self) -> Result<(), String> {
        apply_format(
            self.format,
            "list",
            &mut self.json,
            &mut self.table,
            &mut self.tsv,
            &mut self.ltsv,
            &mut self.pretty,
        )
    }

    /// Parse --sort into Field (default: ModifiedAt).
    pub fn sort_field(&self) -> Result<Field, String> {
        match self.sort.as_deref() {
            Some(s) => s.parse::<Field>(),
            None => Ok(Field::ModifiedAt),
        }
    }

    /// Whether this command should use the pager.
    pub fn wants_pager(&self) -> bool {
        !self.json && !self.ltsv && !self.tsv && !self.table && !self.field_list
    }
}

#[derive(Debug)]
pub struct Args {
    pub search_mode: SearchMode,
    pub output_format: OutputFormat,
    pub fields: Vec<Field>,
    /// Max session files to scan (`--scan` / `-n`).
    pub scan: usize,
    /// Max rows to return (`--limit`); 0 = no limit.
    pub row_limit: usize,
    pub sort_order: SortOrder,
    pub sort_field: Field,
    pub query: String,
    pub transcript_limit: usize,
    pub title_limit: usize,
    pub filters: Vec<FieldFilter>,
    /// Compiled `--title` filter; applied after the title is resolved.
    pub title_re: Option<regex::Regex>,
    /// Treat the query as whitespace-separated words that must all appear.
    pub all_words: bool,
    pub since: Option<SystemTime>,
    pub until: Option<SystemTime>,
    pub running: bool,
}

impl Args {
    pub fn from_list_args(raw: ListArgs, filter: &FilterArgs) -> Result<Self, String> {
        let query = filter.query.clone().unwrap_or_default();
        let search_mode = filter.search_mode();
        let output_format =
            OutputFormat::from_flags(raw.json, raw.ltsv, raw.tsv, raw.table, raw.pretty);
        let sort_order = SortOrder::from_flag(raw.asc);
        let sort_field = match raw.sort.as_deref() {
            Some(s) => s.parse::<Field>()?,
            None => Field::ModifiedAt,
        };

        let default_fields = if output_format == OutputFormat::Pretty {
            if !query.is_empty() {
                vec![
                    Field::Agent,
                    Field::Project,
                    Field::Cwd,
                    Field::CreatedAt,
                    Field::ModifiedAt,
                    Field::Title,
                    Field::FirstPrompt,
                    Field::Matched,
                    Field::Id,
                ]
            } else {
                vec![
                    Field::Agent,
                    Field::Project,
                    Field::Cwd,
                    Field::CreatedAt,
                    Field::ModifiedAt,
                    Field::Title,
                    Field::FirstPrompt,
                    Field::Id,
                ]
            }
        } else if !query.is_empty() {
            vec![
                Field::Agent,
                Field::Project,
                Field::ModifiedAt,
                Field::Size,
                Field::Title,
                Field::Matched,
                Field::Id,
            ]
        } else {
            vec![
                Field::Agent,
                Field::Project,
                Field::ModifiedAt,
                Field::Size,
                Field::Title,
                Field::Id,
            ]
        };
        let fields = if let Some(fields) = raw.common.parse_fields()? {
            fields
        } else if let Some(ref f) = raw.extra_fields {
            let mut fields = default_fields;
            fields.extend(parse_field_list::<Field>(f)?);
            fields
        } else {
            default_fields
        };

        let since = filter.since_time()?;
        let until = filter.until_time()?;
        let title_re = filter.title_regex()?;
        let title_limit = if output_format == OutputFormat::Pretty {
            0
        } else {
            raw.title_limit
        };

        Ok(Args {
            search_mode,
            output_format,
            fields,
            scan: filter.scan,
            row_limit: raw.limit,
            sort_order,
            sort_field,
            query,
            transcript_limit: raw.transcript_limit,
            title_limit,
            filters: filter.to_filters(),
            title_re,
            all_words: filter.all_words,
            since,
            until,
            running: filter.running,
        })
    }
}

/// Interactive mode options (fuzzy finder).
#[derive(Parser, Debug)]
pub struct InteractiveArgs {
    /// Interactive mode via fuzzy finder (like git rebase -i)
    #[arg(short = 'i', long = "interactive", global = true)]
    pub interactive: bool,

    /// Selector executable path (for -i mode; default: $AI_HISTORY_SELECTOR or fzf)
    #[arg(short = 's', global = true, requires = "interactive")]
    pub selector: Option<String>,

    /// Disable preview in interactive mode
    #[arg(long = "no-preview", global = true, requires = "interactive")]
    pub no_preview: bool,

    /// Override display columns in interactive selector (comma-separated field names)
    #[arg(long = "interactive-display", global = true, requires = "interactive")]
    pub interactive_display: Option<String>,
}

impl InteractiveArgs {
    /// Parse `--interactive-display` for the picker.
    ///
    /// `allow_matched` controls whether `Field::Matched` may appear. `ai-history get
    /// -i` runs the picker through query-aware ResolveOpts so `matched`
    /// populates correctly there. `ai-history list -i` still uses the cheap
    /// `default_with_title_limit(30)` opts for the picker pass, so `matched`
    /// would always be empty and `pipeline.rs` would drop every candidate;
    /// reject it there.
    pub fn parse_display_fields(&self, allow_matched: bool) -> Result<Option<Vec<Field>>, String> {
        let Some(spec) = self.interactive_display.as_ref() else {
            return Ok(None);
        };
        let fields = parse_field_list::<Field>(spec)?;
        if fields.is_empty() {
            return Err(
                "--interactive-display requires at least one field name (got empty list)".into(),
            );
        }
        if fields.contains(&Field::Path) {
            return Err(
                "--interactive-display cannot include `path` (it is used as the hidden \
                 selection key, not a display column). Use a different field set."
                    .into(),
            );
        }
        if !allow_matched && fields.contains(&Field::Matched) {
            return Err(
                "--interactive-display cannot include `matched` for `ai-history list -i` \
                 (the list picker uses display-only resolve opts that don't populate \
                 this field). Use `-o matched` for post-selection output, or use \
                 `ai-history get -i --interactive-display matched` which has query-aware opts."
                    .into(),
            );
        }
        Ok(Some(fields))
    }
}
