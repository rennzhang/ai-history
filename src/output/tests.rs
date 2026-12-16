use super::*;
use std::collections::BTreeMap;
use std::path::PathBuf;

fn make_session(fields: Vec<(Field, &str)>) -> Session {
    let mut map = BTreeMap::new();
    for (f, v) in fields {
        map.insert(f, v.to_string());
    }
    Session {
        path: PathBuf::from("/tmp/test.jsonl"),
        fields: map,
    }
}

#[test]
fn test_output_tsv_format() {
    let sessions = vec![make_session(vec![
        (Field::Agent, "claude"),
        (Field::Project, "myapp"),
    ])];
    let fields = vec![Field::Agent, Field::Project];
    output_tsv(&sessions, &fields, "");
}

#[test]
fn test_output_ltsv_format() {
    let sessions = vec![make_session(vec![
        (Field::Agent, "claude"),
        (Field::Project, "myapp"),
    ])];
    let fields = vec![Field::Agent, Field::Project];
    output_ltsv(&sessions, &fields);
}

#[test]
fn test_escape_tsv() {
    assert_eq!(escape_tsv("hello"), "hello");
    assert_eq!(escape_tsv("a\tb"), "a\\tb");
    assert_eq!(escape_tsv("a\nb"), "a\\nb");
    assert_eq!(escape_tsv("a\r\nb"), "a\\r\\nb");
    // Backslashes pass through unchanged so non-path fields (title,
    // transcript, …) appear verbatim to external consumers.
    assert_eq!(escape_tsv("C:\\Users\\foo"), "C:\\Users\\foo");
    assert_eq!(escape_tsv("line1\nline2\tcol"), "line1\\nline2\\tcol");
}

#[test]
fn test_escape_tsv_lossless_round_trip() {
    // The lossless variant must be a true inverse of unescape_tsv for
    // every input — including paths that look like escape sequences in
    // their literal form (e.g. `/tmp/ai-history\tcase` where `\t` is two chars).
    for s in [
        "hello",
        "a\tb",   // real TAB
        "a\nb",   // real LF
        "a\r\nb", // real CRLF
        "a\\b",   // single backslash
        "C:\\Users\\foo",
        "/tmp/ai-history\\tcase/x", // literal `\t` in filename
        "/path\\with\nmix\tof\\\\stuff",
    ] {
        let encoded = escape_tsv_lossless(s);
        let decoded = unescape_tsv(&encoded);
        assert_eq!(
            decoded, s,
            "round-trip failed: {:?} -> {:?} -> {:?}",
            s, encoded, decoded
        );
    }
}

#[test]
fn test_unescape_tsv_basic() {
    assert_eq!(unescape_tsv("hello"), "hello");
    assert_eq!(unescape_tsv("a\\tb"), "a\tb");
    assert_eq!(unescape_tsv("a\\nb"), "a\nb");
    assert_eq!(unescape_tsv("a\\r\\nb"), "a\r\nb");
    assert_eq!(unescape_tsv("a\\\\b"), "a\\b");
    // Unknown escape sequence: backslash kept verbatim.
    assert_eq!(unescape_tsv("a\\xb"), "a\\xb");
    // Trailing lone backslash: kept.
    assert_eq!(unescape_tsv("a\\"), "a\\");
}

#[test]
fn test_output_jsonl_prompts_as_array() {
    let sessions = vec![make_session(vec![
        (Field::Title, "fix-bug"),
        (Field::Prompts, r#"["hello","world"]"#),
    ])];
    let fields = vec![Field::Title, Field::Prompts];
    output_jsonl(&sessions, &fields);
}

#[test]
fn test_strip_ansi_plain_text() {
    assert_eq!(strip_ansi("hello world"), "hello world");
}

#[test]
fn test_strip_ansi_csi_sequence() {
    assert_eq!(strip_ansi("\x1b[31mred\x1b[0m"), "red");
    assert_eq!(strip_ansi("\x1b[1;34mbold blue\x1b[0m"), "bold blue");
}

#[test]
fn test_strip_ansi_osc_sequence() {
    // OSC with BEL terminator
    assert_eq!(strip_ansi("\x1b]0;title\x07text"), "text");
    // OSC with ST terminator
    assert_eq!(strip_ansi("\x1b]0;title\x1b\\text"), "text");
}

#[test]
fn test_strip_ansi_c0_controls() {
    // NUL, BEL, BS should be stripped; \n \r \t preserved
    assert_eq!(strip_ansi("a\x00b\x07c\x08d"), "abcd");
    assert_eq!(strip_ansi("a\nb\rc\td"), "a\nb\rc\td");
}

#[test]
fn test_strip_ansi_c1_controls() {
    assert_eq!(strip_ansi("a\u{0080}b\u{009f}c"), "abc");
}

#[test]
fn test_sanitize_for_display_with_ansi() {
    assert_eq!(
        sanitize_for_display("\x1b[31mred\x1b[0m\nline2"),
        "red line2"
    );
}
