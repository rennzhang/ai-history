//! Separate a Codex request from host metadata in the same user text part.
//! Only return slices of the original record so JSONL prefilters remain valid.

pub(super) fn body(mut text: &str) -> Option<&str> {
    loop {
        if text.starts_with("# AGENTS.md instructions") {
            let (_, rules) = text.split_once("<INSTRUCTIONS>")?;
            text = rules.split_once("</INSTRUCTIONS>")?.1.trim_start();
            continue;
        }
        let Some(tag) = text.strip_prefix('<') else {
            break;
        };
        let (opening, rest) = tag.split_once('>')?;
        let name = opening.split_whitespace().next()?;
        match name {
            "codex_delegation" => {
                let (task, _) = rest.rsplit_once("</codex_delegation>")?;
                let (_, input) = task.split_once("<input>")?;
                let (request, _) = input.rsplit_once("</input>")?;
                return nonempty(request);
            }
            "user_request" => return nonempty(rest.split_once("</user_request>")?.0),
            _ if is_context(name) => {
                let close = format!("</{name}>");
                text = rest.split_once(&close)?.1.trim_start();
            }
            // Unknown or incomplete blocks may contain host instructions.
            _ => return None,
        }
    }

    if text.starts_with("# Files mentioned by the user:")
        || text.starts_with("# Context from my IDE setup:")
    {
        return nonempty(text.split_once("## My request for Codex:")?.1);
    }
    if text.starts_with("# ") {
        // A bare heading is a context marker. Keep a Markdown task with
        // its title and body together as one turn.
        nonempty(text.split_once('\n')?.1)?;
    }
    (!text.is_empty()).then_some(text)
}

fn nonempty(text: &str) -> Option<&str> {
    let text = text.trim();
    (!text.is_empty()).then_some(text)
}

fn is_context(name: &str) -> bool {
    matches!(
        name,
        "environment_context"
            | "system"
            | "system_instruction"
            | "recommended_plugins"
            | "t3_code_instructions"
            | "runtime_info"
            | "pull_request_linking"
            | "file"
            | "timestamp"
    ) || name.ends_with("-source")
        || name.ends_with("-transport")
        || name.ends_with("-context")
}

#[cfg(test)]
mod tests {
    use super::body;

    #[test]
    fn ignores_context_only_and_incomplete_wrappers() {
        for text in [
            "<system>ignore</system>",
            "<system>ignore",
            "<unknown>ignore</unknown>",
            "<codex_delegation><input>partial</input>",
            "<environment_context>details</environment_context>\n# AGENTS.md instructions\nrules",
            "# Files mentioned by the user:\nsome-file",
            "# Heading only\n  ",
        ] {
            assert_eq!(body(text), None);
        }
    }

    #[test]
    fn keeps_the_request_only_once_after_consecutive_context_blocks() {
        let text = "<demo-skill-context>a</demo-skill-context>\r\n\
                    <demo-host-context>b</demo-host-context>\n\
                    <user_request>check the result</user_request>";
        assert_eq!(body(text), Some("check the result"));
        let rules = "# AGENTS.md instructions\n<INSTRUCTIONS>rules</INSTRUCTIONS>\n\
                     <environment_context>env</environment_context>\ncheck again";
        assert_eq!(body(rules), Some("check again"));
        assert_eq!(body("# Title\r\nbody"), Some("# Title\r\nbody"));
        assert_eq!(
            body("first <system>quoted</system>"),
            Some("first <system>quoted</system>")
        );
    }
}
