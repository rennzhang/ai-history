//! Derive a readable session title from a first user prompt.
//!
//! Harnesses inject instruction blocks ahead of the real ask, wrapped in
//! `<tag>…</tag>` and often preceded by attachment or timestamp blocks. Taking
//! the first line of the raw prompt therefore produces titles like
//! `<some_tag>`. Strip those blocks, prefer the user-request body, and skip
//! lines that carry no human meaning (bare tags, attachment markers, dispatch
//! prefixes).

/// Instruction wrappers whose body is dropped before the user-request body is
/// read. This is data, like the per-provider title sources: extend it when a
/// new harness introduces a wrapper.
const INSTRUCTION_BLOCKS: &[&str] = &[
    "t3_code_instructions",
    "runtime_info",
    "pull_request_linking",
];

/// Line prefixes that mark machine metadata rather than a title.
const SKIP_PREFIXES: &[&str] = &["[ai-dispatch]", "<file ", "<timestamp>"];

/// Return the first human-meaningful line of a prompt, or `None` when the
/// prompt carries no user text at all (for example an attachment-only turn).
pub fn derive_from_prompt(prompt: &str) -> Option<String> {
    if let Some(body) = block_body(prompt, "user_request")
        && let Some(line) = first_meaningful_line(body)
    {
        return Some(line);
    }

    let mut text = prompt.to_string();
    for tag in INSTRUCTION_BLOCKS {
        text = strip_block(&text, tag);
    }
    text = strip_file_blocks(&text);
    first_meaningful_line(&text)
}

/// Body of `<tag>…</tag>`, or `None` when the tag is absent or empty.
fn block_body<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find(&close)? + start;
    Some(&text[start..end])
}

/// Remove every `<tag>…</tag>` block. An unclosed opening tag drops the rest of
/// the text: injected blocks always precede the user's words, so keeping the
/// remainder would surface instruction text as a title.
fn strip_block(text: &str, tag: &str) -> String {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(&open) {
        out.push_str(&rest[..start]);
        let after_open = start + open.len();
        match rest[after_open..].find(&close) {
            Some(end) => rest = &rest[after_open + end + close.len()..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// Remove `<file …>…</file>` attachment blocks, including unclosed ones.
fn strip_file_blocks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<file ") {
        out.push_str(&rest[..start]);
        match rest[start..].find("</file>") {
            Some(end) => rest = &rest[start + end + "</file>".len()..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// Leading wrappers that carry harness instructions or attachments rather than
/// user content. Data, not a dependency on any one tool.
const LEADING_BLOCKS: &[&str] = &[
    "t3_code_instructions",
    "runtime_info",
    "pull_request_linking",
    "file",
    "timestamp",
];

/// Strip leading injected blocks for matching, returning the remaining text
/// and the byte offset of its start in the original string. Positions stay
/// valid in the original text when the offset is added back.
pub fn strip_leading_injected(text: &str) -> (&str, usize) {
    let mut rest = text;
    let mut offset = 0;
    loop {
        let trimmed = rest.trim_start();
        offset += rest.len() - trimmed.len();
        rest = trimmed;
        if !rest.starts_with('<') {
            break;
        }
        let Some(close) = rest.find('>') else {
            break;
        };
        let tag = &rest[1..close];
        let name = tag
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_end_matches('/');
        if !LEADING_BLOCKS.contains(&name) {
            break;
        }
        let close_tag = format!("</{name}>");
        if let Some(end) = rest.find(&close_tag) {
            let consumed = end + close_tag.len();
            rest = &rest[consumed..];
            offset += consumed;
        } else {
            break;
        }
    }
    (rest, offset)
}

/// First line that is neither blank, a bare tag, nor a known metadata prefix.
fn first_meaningful_line(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('<') && line.ends_with('>') {
            continue;
        }
        if SKIP_PREFIXES.iter().any(|p| line.starts_with(p)) {
            continue;
        }
        return Some(line.to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const T3_PROMPT: &str = "<t3_code_instructions>\n## T3 Code interaction mode\n\nDo the thing.\n</t3_code_instructions>\n\n<user_request>\n请确认书签在重新打开阅读器后是否仍然可用。\n不要改仓库。\n</user_request>\n\n<runtime_info>you are running in T3</runtime_info>\n";

    #[test]
    fn prefers_user_request_over_instruction_block() {
        assert_eq!(
            derive_from_prompt(T3_PROMPT).as_deref(),
            Some("请确认书签在重新打开阅读器后是否仍然可用。")
        );
    }

    #[test]
    fn strips_blocks_when_user_request_is_absent() {
        let prompt = "<t3_code_instructions>\nrules\n</t3_code_instructions>\n\n真实问题在这里\n";
        assert_eq!(
            derive_from_prompt(prompt).as_deref(),
            Some("真实问题在这里")
        );
    }

    #[test]
    fn skips_dispatch_prefix() {
        let prompt = "[ai-dispatch]\n\nYou are an independent reviewer.\n";
        assert_eq!(
            derive_from_prompt(prompt).as_deref(),
            Some("You are an independent reviewer.")
        );
    }

    #[test]
    fn attachment_only_prompt_has_no_title() {
        let prompt = "<file name=\"/tmp/a.png\">\nbase64…\n</file>\n";
        assert_eq!(derive_from_prompt(prompt), None);
    }

    #[test]
    fn plain_prompt_is_unchanged() {
        assert_eq!(
            derive_from_prompt("修复登录超时\n第二行").as_deref(),
            Some("修复登录超时")
        );
    }

    #[test]
    fn unclosed_instruction_block_drops_its_body() {
        let prompt = "<t3_code_instructions>\nrules without a closing tag\n";
        assert_eq!(derive_from_prompt(prompt), None);
    }

    #[test]
    fn bare_tag_line_is_skipped() {
        let prompt =
            "<user_request>\n</user_request>\n<runtime_info>x</runtime_info>\n真正的标题\n";
        assert_eq!(derive_from_prompt(prompt).as_deref(), Some("真正的标题"));
    }
}

#[cfg(test)]
mod strip_tests {
    use super::strip_leading_injected;

    #[test]
    fn strips_leading_instruction_blocks_and_returns_offset() {
        let text = "<t3_code_instructions>\nrules\n</t3_code_instructions>\n\n<runtime_info>x</runtime_info>\n真实内容";
        let (rest, offset) = strip_leading_injected(text);
        assert_eq!(rest, "真实内容");
        assert_eq!(&text[offset..], "真实内容");
    }

    #[test]
    fn keeps_user_request_content() {
        let text = "<user_request>\n保留这段\n</user_request>";
        let (rest, offset) = strip_leading_injected(text);
        assert_eq!(rest, text);
        assert_eq!(offset, 0);
    }

    #[test]
    fn plain_text_is_untouched() {
        let (rest, offset) = strip_leading_injected("普通文本");
        assert_eq!(rest, "普通文本");
        assert_eq!(offset, 0);
    }
}
