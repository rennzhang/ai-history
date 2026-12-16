use super::*;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GetFormat {
    Pretty,
    Raw,
    Json,
    Md,
    Tsv,
}

/// Roles `get` can print. Search `--kind` also has tool records; this
/// filter is conversation sides only, so turn numbers stay intact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "lower")]
pub enum GetRole {
    User,
    Assistant,
}

impl GetRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }
}

#[derive(Parser, Debug)]
pub struct GetArgs {
    /// Open a position returned by search (includes tool input/output)
    #[arg(long, conflicts_with_all = ["head", "tail", "turns", "turn", "from_turn", "to_turn", "outline", "follow", "raw", "tsv", "fields", "highlight", "budget"])]
    pub at: Option<String>,

    /// Number of surrounding searchable source records (default with --at: 2)
    #[arg(short = 'C', long, requires = "at", value_parser = clap::value_parser!(u32).range(0..=1000))]
    pub context: Option<u32>,

    #[command(flatten)]
    pub common: CommonArgs,

    /// Show first N messages only (0 = all)
    #[arg(long = "head", conflicts_with = "tail")]
    pub head: Option<usize>,

    /// Show last N messages only (0 = all)
    #[arg(long = "tail")]
    pub tail: Option<usize>,

    /// Show the last N turns (a user message plus its replies; 0 = all)
    #[arg(long = "turns", conflicts_with_all = ["head", "tail"])]
    pub turns: Option<usize>,

    /// Print one line per turn; --turns N shows the newest N (default: 40)
    #[arg(long, conflicts_with_all = ["head", "tail", "turn", "at", "follow", "fields", "tsv", "budget", "max_chars"])]
    pub outline: bool,

    /// Print only turn N (1-based, the numbering --outline lists)
    #[arg(long = "turn", value_name = "N", value_parser = clap::value_parser!(u32).range(1..),
          conflicts_with_all = ["turns", "head", "tail", "outline", "at", "follow", "fields", "tsv", "from_turn", "to_turn"])]
    pub turn: Option<u32>,

    /// Show turns from N (1-based, inclusive) to --to-turn or the last turn
    #[arg(long = "from-turn", value_name = "N", value_parser = clap::value_parser!(u32).range(1..),
          conflicts_with_all = ["turn", "turns", "head", "tail", "outline", "at", "follow", "fields", "tsv"])]
    pub from_turn: Option<u32>,

    /// Show turns up to M (1-based, inclusive) starting at --from-turn or turn 1
    #[arg(long = "to-turn", value_name = "M", value_parser = clap::value_parser!(u32).range(1..),
          conflicts_with_all = ["turn", "turns", "head", "tail", "outline", "at", "follow", "fields", "tsv"])]
    pub to_turn: Option<u32>,

    /// Keep both ends of messages longer than N characters (default: 2000)
    #[arg(long = "max-chars", value_name = "N", value_parser = clap::value_parser!(u32).range(2..),
          conflicts_with_all = ["full", "fields", "tsv"])]
    pub max_chars: Option<u32>,

    /// Drop whole turns from the old end until the printed output fits N characters
    #[arg(long = "budget", value_name = "N", value_parser = clap::value_parser!(u32).range(1..),
          conflicts_with_all = ["full", "fields", "tsv"])]
    pub budget: Option<u32>,

    /// Print every message in full: no folding, no truncation, no budget
    #[arg(long, conflicts_with_all = ["max_chars", "budget"])]
    pub full: bool,

    /// Pretty-print with colors (default)
    #[arg(long = "pretty", conflicts_with_all = ["raw", "json", "md", "tsv"])]
    pretty: bool,

    /// Output raw session file content
    #[arg(long = "raw", conflicts_with_all = ["pretty", "json", "md", "tsv"])]
    raw: bool,

    /// Output normalized JSON Lines ({"role":"user","text":"..."})
    #[arg(long = "json", conflicts_with_all = ["pretty", "raw", "md", "tsv"])]
    json: bool,

    /// Output as Markdown (## User / ## Assistant headers)
    #[arg(long = "md", conflicts_with_all = ["pretty", "raw", "json", "tsv"])]
    md: bool,

    /// Output session metadata fields as TSV (use with -o; default field: title)
    #[arg(long = "tsv", conflicts_with_all = ["pretty", "raw", "json", "md"])]
    pub tsv: bool,

    /// Output format: json, tsv, md, pretty (alias for the flags above)
    #[arg(long = "format", value_name = "FORMAT", conflicts_with_all = ["pretty", "raw", "json", "md", "tsv"])]
    pub format: Option<FormatFlag>,

    /// Follow session output in real-time (like tail -f)
    #[arg(short = 'f', long = "follow")]
    pub follow: bool,

    /// Highlight matching text in pretty output (case-insensitive)
    #[arg(long = "highlight", value_name = "PATTERN", conflicts_with_all = ["raw", "json", "md"])]
    pub highlight: Option<String>,

    /// Only these conversation sides (`user`, `assistant`, comma-separated).
    /// Default: both. Turn windows still count user messages.
    #[arg(long, value_enum, value_delimiter = ',')]
    pub kind: Vec<GetRole>,

    /// Session ID or path
    pub session: Option<String>,
}

impl GetArgs {
    /// Build a GetArgs for internal use (e.g. from fuzzy selection).
    pub fn with_session(
        head: Option<usize>,
        session: Option<String>,
        highlight: Option<String>,
    ) -> Self {
        GetArgs {
            at: None,
            context: None,
            common: CommonArgs { fields: None },
            head,
            tail: None,
            turns: None,
            outline: false,
            turn: None,
            from_turn: None,
            to_turn: None,
            max_chars: None,
            budget: None,
            full: false,
            pretty: false,
            raw: false,
            json: false,
            md: false,
            tsv: false,
            format: None,
            follow: false,
            highlight,
            kind: Vec::new(),
            session,
        }
    }

    /// Translate `--format` into the flags above.
    pub fn apply_format(&mut self) -> Result<(), String> {
        match self.format {
            None => Ok(()),
            Some(FormatFlag::Json) => {
                self.json = true;
                Ok(())
            }
            Some(FormatFlag::Tsv) => {
                self.tsv = true;
                Ok(())
            }
            Some(FormatFlag::Md) => {
                self.md = true;
                Ok(())
            }
            Some(FormatFlag::Pretty) => {
                self.pretty = true;
                Ok(())
            }
            Some(other) => Err(format!(
                "`get --format {}` is not supported; valid values: json, tsv, md, pretty",
                other.as_str()
            )),
        }
    }

    pub fn format(&self) -> GetFormat {
        if self.raw {
            GetFormat::Raw
        } else if self.json {
            GetFormat::Json
        } else if self.md {
            GetFormat::Md
        } else if self.tsv {
            GetFormat::Tsv
        } else {
            GetFormat::Pretty
        }
    }

    /// Whether this command should use the pager.
    pub fn wants_pager(&self) -> bool {
        if self.follow {
            return false;
        }
        // Metadata mode (-o or --tsv) emits a single short TSV line — never page.
        if self.common.fields.is_some() || self.tsv {
            return false;
        }
        matches!(self.format(), GetFormat::Pretty | GetFormat::Md)
    }

    /// Parse -o fields for metadata output mode.
    /// -o implies metadata mode (TSV output). --tsv without -o defaults to title.
    /// Returns an error when -o is combined with transcript-only flags
    /// (--raw/--json/--md/--follow); those would otherwise be silently ignored.
    /// `Field::Path` is hoisted to the first column when present so the output
    /// can be piped back into `ai-history get`/`ai-history resume` (which read the first
    /// TSV field as the session reference).
    pub fn meta_fields(&self) -> Result<Option<Vec<Field>>, String> {
        let explicit = self.common.fields.is_some();
        let fields = match self.common.parse_fields()? {
            Some(fields) if fields.is_empty() => {
                return Err("-o/--fields requires at least one field name (got empty list)".into());
            }
            Some(fields) => Some(hoist_path_first(fields)),
            None if self.tsv => Some(vec![Field::Title]),
            None => None,
        };
        if fields.is_some() {
            // --tsv already conflicts with raw/json/md at the clap level; the
            // remaining gap is `-o` without `--tsv`, plus `--head` / `--pretty`
            // which only apply to transcript output. Reject explicitly so
            // mistakes in scripts don't get silently swallowed.
            if explicit && (self.raw || self.json || self.md || self.pretty) {
                return Err(
                    "-o/--fields cannot be combined with --raw/--json/--md/--pretty \
                     (these flags select transcript output; metadata mode is implied by -o)"
                        .into(),
                );
            }
            if self.follow {
                return Err(
                    "-o/--fields and --tsv cannot be combined with --follow \
                     (metadata mode emits a single line; --follow only applies to pretty transcript)"
                        .into(),
                );
            }
            if self.head.is_some()
                || self.tail.is_some()
                || self.turns.is_some()
                || self.from_turn.is_some()
                || self.to_turn.is_some()
            {
                return Err("-o/--fields and --tsv cannot be combined with \
                     --head/--tail/--turns/--from-turn/--to-turn \
                     (metadata mode emits one line per session; those flags only \
                     limit transcript messages)"
                    .into());
            }
            if self.highlight.is_some() {
                return Err(
                    "-o/--fields and --tsv cannot be combined with --highlight \
                     (metadata mode emits TSV without ANSI; --highlight only applies to pretty transcript)"
                        .into(),
                );
            }
            // `messages` / `prompts` / `responses` serialize the whole
            // conversation (megabytes on a long session), so they take an
            // explicit `--full`: the flag that already means "print it all".
            const HEAVY: [Field; 3] = [Field::Messages, Field::Prompts, Field::Responses];
            let heavy: Vec<&str> = fields
                .as_deref()
                .unwrap_or_default()
                .iter()
                .filter(|field| HEAVY.contains(*field))
                .map(|field| field.name())
                .collect();
            if !heavy.is_empty() && !self.full {
                return Err(format!(
                    "-o {} requires --full (these fields parse and print the whole session body)",
                    heavy.join(",")
                ));
            }
        }
        Ok(fields)
    }
}
