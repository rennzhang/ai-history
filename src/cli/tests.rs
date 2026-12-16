use super::*;

#[test]
fn test_field_from_str() {
    assert_eq!(Field::from_str("agent"), Ok(Field::Agent));
    assert_eq!(Field::from_str("modified_at"), Ok(Field::ModifiedAt));
    assert_eq!(Field::from_str("created_at"), Ok(Field::CreatedAt));
    assert_eq!(Field::from_str("id"), Ok(Field::Id));
    assert_eq!(Field::from_str("resume_cmd"), Ok(Field::ResumeCmd));
    assert_eq!(Field::from_str("first_prompt"), Ok(Field::FirstPrompt));
    assert_eq!(Field::from_str("transcript"), Ok(Field::Transcript));
    assert_eq!(Field::from_str("responses"), Ok(Field::Responses));
    assert_eq!(Field::from_str("messages"), Ok(Field::Messages));
    assert!(Field::from_str("invalid").is_err());
    assert!(Field::from_str("body").is_err());
}

#[test]
fn test_field_name_roundtrip() {
    for f in &Field::all() {
        assert_eq!(Field::from_str(f.name()), Ok(*f));
    }
}

#[test]
fn test_field_all_count() {
    assert_eq!(Field::all().len(), 24);
}

#[test]
fn test_field_all_no_duplicates() {
    let all = Field::all();
    let mut deduped = all.clone();
    deduped.sort();
    deduped.dedup();
    assert_eq!(all.len(), deduped.len());
}

#[test]
fn test_parse_fields_comma_separated() {
    let input = "agent,title,path";
    let fields: Result<Vec<Field>, _> = input
        .split(',')
        .map(|s| Field::from_str(s.trim()))
        .collect();
    assert_eq!(
        fields.unwrap(),
        vec![Field::Agent, Field::Title, Field::Path]
    );
}

#[test]
fn test_parse_fields_invalid_errors() {
    assert!(Field::from_str("nonexistent").is_err());
}

#[test]
fn test_field_filter_from_options() {
    let filters =
        FieldFilter::from_options(&Some("claude".to_string()), &Some("myapp".to_string()));
    assert_eq!(filters.len(), 2);
    assert_eq!(filters[0].field, Field::Agent);
    assert_eq!(filters[0].value, "claude");
    assert_eq!(filters[1].field, Field::Project);
    assert_eq!(filters[1].value, "myapp");
}

#[test]
fn test_field_filter_from_options_none() {
    let filters = FieldFilter::from_options(&None, &None);
    assert!(filters.is_empty());
}

#[test]
fn test_field_filter_matches_all() {
    let mut fields = BTreeMap::new();
    fields.insert(Field::Agent, "claude".to_string());
    fields.insert(Field::Project, "myapp".to_string());

    let filters = FieldFilter::from_options(&Some("claude".to_string()), &None);
    assert!(FieldFilter::matches_all(&filters, &fields));

    let filters = FieldFilter::from_options(&Some("codex".to_string()), &None);
    assert!(!FieldFilter::matches_all(&filters, &fields));

    let filters =
        FieldFilter::from_options(&Some("claude".to_string()), &Some("myapp".to_string()));
    assert!(FieldFilter::matches_all(&filters, &fields));

    let filters =
        FieldFilter::from_options(&Some("claude".to_string()), &Some("other".to_string()));
    assert!(!FieldFilter::matches_all(&filters, &fields));
}

#[test]
fn test_output_format_from_flags() {
    // Default depends on TTY/Pager status
    let default =
        if crate::pager::is_active() || std::io::IsTerminal::is_terminal(&std::io::stdout()) {
            OutputFormat::Pretty
        } else {
            OutputFormat::Tsv
        };
    assert_eq!(
        OutputFormat::from_flags(false, false, false, false, false),
        default
    );
    assert_eq!(
        OutputFormat::from_flags(false, false, true, false, false),
        OutputFormat::Tsv
    );
    assert_eq!(
        OutputFormat::from_flags(true, false, false, false, false),
        OutputFormat::Json
    );
    assert_eq!(
        OutputFormat::from_flags(false, true, false, false, false),
        OutputFormat::Ltsv
    );
    assert_eq!(
        OutputFormat::from_flags(false, false, false, true, false),
        OutputFormat::Table
    );
    // An explicit `--format pretty` wins over the TTY check.
    assert_eq!(
        OutputFormat::from_flags(false, false, false, false, true),
        OutputFormat::Pretty
    );
}

#[test]
fn test_sort_order_from_flag() {
    assert_eq!(SortOrder::from_flag(false), SortOrder::Desc);
    assert_eq!(SortOrder::from_flag(true), SortOrder::Asc);
}

#[test]
fn test_parse_field_list_valid() {
    let fields: Vec<Field> = parse_field_list("agent,title,path").unwrap();
    assert_eq!(fields, vec![Field::Agent, Field::Title, Field::Path]);
}

#[test]
fn test_parse_field_list_with_spaces() {
    let fields: Vec<Field> = parse_field_list("agent , title , path").unwrap();
    assert_eq!(fields, vec![Field::Agent, Field::Title, Field::Path]);
}

#[test]
fn test_parse_field_list_empty_items() {
    let fields: Vec<Field> = parse_field_list("agent,,title,").unwrap();
    assert_eq!(fields, vec![Field::Agent, Field::Title]);
}

#[test]
fn test_parse_field_list_project_fields() {
    let fields: Vec<ProjectField> = parse_field_list("project,agents,cwd").unwrap();
    assert_eq!(
        fields,
        vec![
            ProjectField::Project,
            ProjectField::Agents,
            ProjectField::Cwd
        ]
    );
}
