//! Message fields that need a scan of the logical session.
use super::*;
use crate::agents::{Message, MessageRole};

/// Fields that require iterating through all messages.
const MESSAGE_FIELDS: &[Field] = &[
    Field::FirstPrompt,
    Field::LastPrompt,
    Field::Prompts,
    Field::Responses,
    Field::Messages,
    Field::Transcript,
    Field::Turns,
];

/// Fields that require collecting ALL messages (not just the first user message).
const HEAVY_MESSAGE_FIELDS: &[Field] = &[
    Field::Prompts,
    Field::Responses,
    Field::Messages,
    Field::Transcript,
];

pub(super) fn read_message_fields(
    path: &Path,
    plugin: &dyn AgentPlugin,
    fields: &[Field],
    opts: &ResolveOpts,
    preloaded_mmap: Option<&[u8]>,
    needs_title: bool,
) -> BTreeMap<Field, String> {
    let first_for_title = needs_title && fields.contains(&Field::Title);
    if !first_for_title && !fields.iter().any(|f| MESSAGE_FIELDS.contains(f)) {
        return BTreeMap::new();
    }
    let visit_messages = |visit: &mut dyn FnMut(Message) -> bool| match preloaded_mmap {
        Some(data) => plugin.iter_messages_from_bytes(path, data, visit),
        None => plugin.iter_messages(path, visit),
    };

    if fields.iter().any(|f| HEAVY_MESSAGE_FIELDS.contains(f)) {
        let mut collected = Vec::new();
        let bounded = plugin.has_compressed_segment(path);
        let mut retained = 0;
        visit_messages(&mut |message| {
            if bounded {
                retained += message.text.len() + size_of::<Message>();
                if !crate::agents::compressed::within_budget(retained) {
                    collected.clear();
                    return false;
                }
            }
            collected.push(message);
            true
        });
        let mut requested = fields.to_vec();
        if first_for_title && !fields.contains(&Field::FirstPrompt) {
            requested.push(Field::FirstPrompt);
        }
        resolve_message_fields(&collected, &requested, opts.transcript_limit)
    } else {
        let needs_first_prompt = first_for_title || fields.contains(&Field::FirstPrompt);
        let needs_turns = fields.contains(&Field::Turns);
        let needs_last_prompt = fields.contains(&Field::LastPrompt);
        let mut first_prompt: Option<String> = None;
        let mut last_prompt = String::new();
        let mut turn_count: usize = 0;

        visit_messages(&mut |message| {
            if message.role == MessageRole::User {
                turn_count += 1;
                if first_prompt.is_none() && needs_first_prompt {
                    first_prompt = Some(message.text.clone());
                    if !needs_turns && !needs_last_prompt {
                        return false;
                    }
                }
                if needs_last_prompt {
                    last_prompt = message.text;
                }
            }
            true
        });

        let mut result = BTreeMap::new();
        if let Some(fp) = first_prompt {
            result.insert(Field::FirstPrompt, fp);
        }
        if needs_last_prompt {
            result.insert(Field::LastPrompt, last_prompt);
        }
        if needs_turns {
            result.insert(Field::Turns, turn_count.to_string());
        }
        result
    }
}

/// Collect all messages once and derive multiple fields from them.
fn resolve_message_fields(
    messages: &[Message],
    fields: &[Field],
    transcript_limit: usize,
) -> BTreeMap<Field, String> {
    let mut map = BTreeMap::new();

    for field in fields {
        if !MESSAGE_FIELDS.contains(field) {
            continue;
        }
        let value = match field {
            Field::FirstPrompt => messages
                .iter()
                .find(|m| m.role == MessageRole::User)
                .map(|m| m.text.clone())
                .unwrap_or_default(),
            Field::LastPrompt => messages
                .iter()
                .rev()
                .find(|m| m.role == MessageRole::User)
                .map(|m| m.text.clone())
                .unwrap_or_default(),
            Field::Prompts => {
                let arr: Vec<_> = messages
                    .iter()
                    .filter(|m| m.role == MessageRole::User)
                    .map(|m| serde_json::Value::String(m.text.clone()))
                    .collect();
                serde_json::to_string(&arr).unwrap_or_else(|_| "[]".to_string())
            }
            Field::Responses => {
                let arr: Vec<_> = messages
                    .iter()
                    .filter(|m| m.role == MessageRole::Assistant)
                    .map(|m| serde_json::Value::String(m.text.clone()))
                    .collect();
                serde_json::to_string(&arr).unwrap_or_else(|_| "[]".to_string())
            }
            Field::Messages => {
                let arr: Vec<_> = messages
                    .iter()
                    .map(|m| {
                        let role = match m.role {
                            MessageRole::User => "user",
                            MessageRole::Assistant => "assistant",
                        };
                        let mut item = serde_json::Map::new();
                        item.insert(
                            "role".to_string(),
                            serde_json::Value::String(role.to_string()),
                        );
                        item.insert(
                            "text".to_string(),
                            serde_json::Value::String(m.text.clone()),
                        );
                        serde_json::Value::Object(item)
                    })
                    .collect();
                serde_json::to_string(&arr).unwrap_or_else(|_| "[]".to_string())
            }
            Field::Transcript => {
                let mut body = String::new();
                for m in messages {
                    if !body.is_empty() {
                        body.push('\n');
                    }
                    body.push_str(&m.text);
                    if transcript_limit > 0 && body.chars().count() >= transcript_limit {
                        body = body.chars().take(transcript_limit).collect();
                        body.push_str("..");
                        break;
                    }
                }
                body
            }
            Field::Turns => messages
                .iter()
                .filter(|m| m.role == MessageRole::User)
                .count()
                .to_string(),
            _ => unreachable!(),
        };
        map.insert(*field, value);
    }

    map
}
