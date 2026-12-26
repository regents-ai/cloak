//! Extract reviewable statements from the user's own messages. Assistant
//! replies, hidden messages, alternate branches and raw exports stay out.
use crate::ai_profile::{AiProfileCategory, MAX_PROFILE_IMPORT_BYTES};
use crate::privacy_shield::PrivacyShield;
use serde_json::Value;
use std::collections::HashSet;

const MAX_JSON: usize = 150 << 20;
const MAX_TURNS: usize = 5000;
const MAX_SUGGESTIONS: usize = 40;

pub struct Suggestions {
    pub source: &'static str,
    pub items: Vec<(AiProfileCategory, String)>,
}

fn user_text(message: &Value) -> Option<String> {
    let content = if message["author"]["role"] == "user" {
        if message["metadata"]["is_visually_hidden_from_conversation"] == true {
            return None;
        }
        &message["content"]
    } else if message["sender"] == "human" || message["sender"] == "user" {
        message
    } else {
        return None;
    };
    if let Some(text) = content["text"].as_str().filter(|s| !s.trim().is_empty()) {
        return Some(text.to_owned());
    }
    let parts = content["parts"]
        .as_array()
        .or_else(|| content["content"].as_array())?;
    Some(
        parts
            .iter()
            .filter_map(|p| p.as_str().or_else(|| p["text"].as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

fn chatgpt_branch(conversation: &Value) -> Vec<&Value> {
    let mut messages = Vec::new();
    let mut visited = HashSet::new();
    let Some(nodes) = conversation["mapping"].as_object() else {
        return messages;
    };
    let reverse = conversation["current_node"]
        .as_str()
        .filter(|id| nodes.contains_key(*id));
    let mut cursor = reverse.or_else(|| {
        nodes
            .iter()
            .find(|(_, n)| n["parent"].as_str().is_none_or(|k| !nodes.contains_key(k)))
            .map(|(id, _)| id.as_str())
    });
    while let Some(id) = cursor
        && visited.len() < 2 * MAX_TURNS
        && visited.insert(id)
        && let Some(node) = nodes.get(id)
    {
        messages.push(&node["message"]);
        cursor = if reverse.is_some() {
            node["parent"].as_str()
        } else {
            node["children"][0].as_str()
        };
    }
    if reverse.is_some() {
        messages.reverse();
    }
    messages
}

pub fn suggestions(raw: &[u8]) -> Result<Suggestions, String> {
    if raw.len() > MAX_PROFILE_IMPORT_BYTES {
        return Err("Choose an export smaller than 250 MB.".into());
    }
    let json;
    let bytes = if raw.starts_with(b"PK") {
        json = crate::attachments::read_zip_member(raw, MAX_JSON as u64, |name| {
            name.rsplit('/').next() == Some("conversations.json")
                && !name.starts_with('/')
                && !name.starts_with("__MACOSX/")
                && !name.split('/').any(|part| part == "..")
        })
        .map_err(|_| "Choose an export containing conversations.json.")?;
        json.as_slice()
    } else {
        raw
    };
    if bytes.len() > MAX_JSON {
        return Err("The conversation file exceeds 150 MB.".into());
    }
    let conversations = serde_json::from_slice::<Vec<Value>>(bytes)
        .map_err(|_| "Choose a ChatGPT or Claude export in ZIP or JSON format.")?;
    if conversations.len() > 10_000 {
        return Err("Choose a file with up to 10,000 chats.".into());
    }
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    let mut source = None;
    for conversation in &conversations {
        let (provider, messages) = if conversation["mapping"].is_object() {
            ("ChatGPT", chatgpt_branch(conversation))
        } else if let Some(messages) = conversation["chat_messages"].as_array() {
            ("Claude", messages.iter().take(MAX_TURNS).collect())
        } else {
            continue;
        };
        if *source.get_or_insert(provider) != provider {
            return Err("Import one provider at a time.".into());
        }
        for text in messages.into_iter().take(MAX_TURNS).filter_map(user_text) {
            for line in text.lines().map(str::trim) {
                if !(8..=500).contains(&line.chars().count())
                    || !PrivacyShield::detect_secrets(line).is_empty()
                {
                    continue;
                }
                let key = line
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .to_lowercase();
                if let Some(cat) = classify_user_statement(&key)
                    && seen.insert(key)
                {
                    items.push((cat, line.to_string()));
                    if items.len() == MAX_SUGGESTIONS {
                        return Ok(Suggestions {
                            source: provider,
                            items,
                        });
                    }
                }
            }
        }
    }
    Ok(Suggestions {
        source: source.ok_or("No ChatGPT or Claude conversations found.")?,
        items,
    })
}

fn classify_user_statement(lower: &str) -> Option<AiProfileCategory> {
    const INSTRUCTIONS: &[&str] = &[
        "always ",
        "never ",
        "please keep ",
        "keep answers",
        "keep replies",
        "keep responses",
        "respond with",
        "reply with",
        "reply in ",
        "don't ",
        "do not ",
        "avoid ",
        "format ",
        "answer concisely",
        "be concise",
        "lead with ",
        "give me ",
        "show me ",
    ];
    const HOW_I_WORK: &[&str] = &[
        "i prefer ",
        "prefer ",
        "my workflow",
        "i use ",
        "i write in ",
        "i work with ",
        "i code in ",
        "our stack",
        "my stack",
        "my editor",
        "concise ",
        "bullet points",
        "diff first",
    ];
    const PROJECTS: &[&str] = &[
        "i'm building ",
        "i am building ",
        "working on ",
        "my project",
        "our project",
        "building a ",
        "building an ",
        "shipping ",
        "launching ",
    ];
    const ABOUT_ME: &[&str] = &[
        "i am a ",
        "i'm a ",
        "i work as ",
        "my role ",
        "i live in ",
        "my background",
        "my name is ",
        "i specialize in ",
    ];
    const LEARNED: &[&str] = &[
        "i learned ",
        "remember that ",
        "note that ",
        "key takeaway",
        "learned that ",
        "turns out ",
    ];
    if INSTRUCTIONS.iter().any(|k| lower.contains(k)) {
        Some(AiProfileCategory::MyInstructions)
    } else if HOW_I_WORK.iter().any(|k| lower.contains(k)) {
        Some(AiProfileCategory::HowIWork)
    } else if PROJECTS.iter().any(|k| lower.contains(k)) {
        Some(AiProfileCategory::MyProjects)
    } else if ABOUT_ME.iter().any(|k| lower.contains(k)) {
        Some(AiProfileCategory::AboutMe)
    } else if LEARNED.iter().any(|k| lower.contains(k)) {
        Some(AiProfileCategory::WhatIveLearned)
    } else {
        None
    }
}
