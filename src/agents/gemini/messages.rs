use super::*;

/// Convert one Gemini message record into a transcript message and visit it.
/// Returns `false` to stop iteration.
pub(super) fn visit_message(
    val: &serde_json::Value,
    visit: &mut dyn FnMut(Message) -> bool,
) -> bool {
    let ts = val.get("timestamp").and_then(|v| v.as_str());
    match val.get("type").and_then(|v| v.as_str()) {
        Some("user") => {
            // chats/session-*.json(l) uses "content", logs.json uses "message"
            let text = val
                .get("content")
                .and_then(first_text_part)
                .or_else(|| val.get("message").and_then(|v| v.as_str()));
            if let Some(text) = text
                && !text.starts_with('<')
            {
                return visit(Message::user(text.to_string()).with_ts(ts));
            }
        }
        Some("gemini") => {
            if let Some(text) = val.get("content").and_then(assistant_text) {
                return visit(Message::assistant(text).with_ts(ts));
            }
        }
        _ => {}
    }
    true
}

/// Search texts of one Gemini message record: the user prompt, each answer
/// part of a turn (visited separately, so each is one JSON string), and its
/// tool calls with their arguments and results. Returns `false` to stop.
pub(super) fn visit_search_record(val: &serde_json::Value, visit: &mut TypedVisitor<'_>) -> bool {
    match val.get("type").and_then(|v| v.as_str()) {
        // every prompt part (injected context `<...>` is skipped), and tool
        // results sent back as `functionResponse` parts of a user turn
        Some("user") => {
            let prompts_ok = {
                let mut visit_prompt = |text: &str| text.starts_with('<') || visit(K::User, text);
                val.get("content")
                    .is_none_or(|content| visit_text_parts(content, &mut visit_prompt))
                    && val
                        .get("message")
                        .and_then(|v| v.as_str())
                        .is_none_or(&mut visit_prompt)
            };
            prompts_ok
                && val
                    .get("content")
                    .and_then(|v| v.as_array())
                    .is_none_or(|parts| {
                        parts.iter().all(|part| {
                            ["functionCall", "functionResponse"].iter().all(|key| {
                                part.get(*key).is_none_or(|v| {
                                    visit_function_part(v, &mut |text| {
                                        visit(
                                            if *key == "functionCall" {
                                                K::ToolInput
                                            } else {
                                                K::ToolOutput
                                            },
                                            text,
                                        )
                                    })
                                })
                            })
                        })
                    })
        }
        Some("gemini") => {
            let content_ok = match val.get("content") {
                Some(serde_json::Value::String(text)) => visit(K::Assistant, text),
                Some(serde_json::Value::Array(parts)) => parts.iter().all(|part| {
                    if part.get("thought").and_then(|v| v.as_bool()) == Some(true) {
                        return true;
                    }
                    part.get("text")
                        .and_then(|v| v.as_str())
                        .is_none_or(|text| visit(K::Assistant, text))
                        && ["functionCall", "functionResponse"].iter().all(|key| {
                            part.get(key).is_none_or(|v| {
                                visit_function_part(v, &mut |text| {
                                    visit(
                                        if *key == "functionCall" {
                                            K::ToolInput
                                        } else {
                                            K::ToolOutput
                                        },
                                        text,
                                    )
                                })
                            })
                        })
                }),
                _ => true,
            };
            content_ok
                && val
                    .get("toolCalls")
                    .and_then(|v| v.as_array())
                    .is_none_or(|calls| {
                        calls.iter().all(|call| {
                            visit_tool_call(call.get("name"), call.get("args"), &mut |text| {
                                visit(K::ToolInput, text)
                            }) && call.get("result").is_none_or(|result| {
                                visit_tool_result(result, &mut |text| visit(K::ToolOutput, text))
                            })
                        })
                    })
        }
        _ => true,
    }
}

/// A tool call's `result`: `functionResponse` parts or other output.
fn visit_tool_result(result: &serde_json::Value, visit: &mut dyn FnMut(&str) -> bool) -> bool {
    let Some(items) = result.as_array() else {
        return visit_tool_output(result, visit);
    };
    items.iter().all(|item| match item.get("functionResponse") {
        Some(response) => visit_function_part(response, visit),
        None => visit_tool_output(item, visit),
    })
}

/// A `functionCall` (`name`, `args`) or `functionResponse` (`name`,
/// `response`) part; its `id` is not searched.
fn visit_function_part(part: &serde_json::Value, visit: &mut dyn FnMut(&str) -> bool) -> bool {
    part.get("name")
        .and_then(|v| v.as_str())
        .is_none_or(&mut *visit)
        && part.get("args").is_none_or(|v| visit_all_strings(v, visit))
        && part
            .get("response")
            .is_none_or(|v| visit_tool_output(v, visit))
}

/// Answer text of a Gemini turn. `content` is a string, or (after a
/// `$set.messages` checkpoint) a Parts array mixing thought summaries
/// (`"thought": true`), function calls and answer text; only the answer
/// text is kept. Tool-call-only and thought-only turns yield `None`.
fn assistant_text(content: &serde_json::Value) -> Option<String> {
    let text: String = match content {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(parts) => parts
            .iter()
            .filter(|p| p.get("thought").and_then(|v| v.as_bool()) != Some(true))
            .filter_map(|p| p.get("text").and_then(|v| v.as_str()))
            .collect(),
        _ => return None,
    };
    (!text.trim().is_empty()).then_some(text)
}
