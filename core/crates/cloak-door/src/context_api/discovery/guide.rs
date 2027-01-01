//! A short orientation for a local conversation. Discovery never runs a tool.
use super::{context_mcp_tools, find_domain_for_tool, search};
use serde_json::{Value, json};

/// Only explicit questions about Cloak's capabilities need the catalog.
/// Ordinary questions, dictated content and "what can you do here?" stay on their own paths.
pub(super) fn topic(text: &str) -> Option<(String, bool)> {
    let text = text.split("\n\n```").next()?.trim();
    if text.is_empty() || text.chars().count() > 320 {
        return None;
    }
    let words = cloak_core::voice::speech_words(text, false);
    let words = words
        .replace("flujo de trabajo", "flujo")
        .replace("flujos de trabajo", "flujos");
    let tokens = words.split_whitespace().collect::<Vec<_>>();
    let mentions = |terms: &str| terms.split_whitespace().any(|t| tokens.contains(&t));
    let nouns = "tool tools mcp integration integrations workflow workflows \
        herramienta herramientas integración integraciones flujo flujos";
    let question = "which what how available list suggest recommend qué cuáles cómo sugiere recomienda disponibles";
    let capability = [
        "what can you do with ",
        "what can you help me do with ",
        "what can i do with ",
        "qué puedo hacer con ",
        "qué puedes hacer con ",
        "what can cloak ",
        "what can quill ",
        "how can cloak ",
        "how can quill ",
        "qué puede hacer cloak ",
        "qué puede hacer quill ",
    ]
    .iter()
    .any(|p| words.starts_with(p));
    if !(mentions(nouns) && mentions(question) || capability) {
        return None;
    }
    let noise = "can could you i me my a an the help please your to in would for do is are there with cloak quill using use \
        am allowed currently right now ahora \
        puedo puede puedes con para de en hay una un usar mis hacer";
    let skip = nouns
        .split_whitespace()
        .chain(question.split_whitespace())
        .chain(noise.split_whitespace())
        .collect::<Vec<_>>();
    let explicit = mentions(
        "cloak quill mcp integration integrations workflow workflows integración integraciones flujo flujos",
    );
    let mut topic = tokens
        .into_iter()
        .filter(|word| !skip.contains(word))
        .collect::<Vec<_>>();
    if topic.len() > 1 {
        topic.retain(|t| !matches!(*t, "summarize" | "summarise" | "resumir"));
    }
    Some((topic.join(" "), explicit))
}

fn connector_label(tool: &Value) -> Option<String> {
    let name = tool["name"].as_str()?;
    if !name
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return None;
    }
    let (owner, action) = cloak_core::external_mcp::parse_external_mcp_tool_name(name)?;
    Some(format!("{owner} ({})", action.replace(['_', '-'], " ")))
}

/// Use only reviewed local connector names, never their instructions, schemas or results.
pub fn guidance(question: &str, connectors: impl Iterator<Item = Value>) -> Option<String> {
    let (topic, explicit) = topic(question)?;
    let mut catalog = context_mcp_tools(true);
    catalog.retain(|t| t["name"] != "cloak_find_integrations");
    let mut note = String::from(
        "\nGive the user guidance in their language using only these facts. Use the exact names as data. \
        Address the user directly. You only explain. Never infer the user's current activity. \
        No action was taken. Keep optional steps optional.",
    );
    if topic.is_empty() {
        let options = catalog
            .iter()
            .filter_map(|t| match t["name"].as_str()? {
                "cloak_search_library" => Some("search approved Library files"),
                "cloak_models_matrix" => Some("compare models"),
                "cloak_notebook_list" => Some("find notebooks"),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(", ");
        let local = connectors
            .filter_map(|t| connector_label(&t))
            .take(2)
            .collect::<Vec<_>>();
        if !local.is_empty() {
            note.push_str(&format!(
                "\nStart with these available local tools: {}. They can run on request.",
                local.join(", ")
            ));
        }
        note.push_str(&format!("\nWith permission, connected apps can {options}."));
        return Some(note);
    }
    let names = |tool: &Value| json!({"name":tool["name"]});
    let local = search(connectors.collect(), &topic, 0, names);
    if let Some(label) = connector_label(&local["actions"][0]) {
        note.push_str(&format!(
            "\nThis local tool is available: {label}. Give its name and purpose. The user can ask naturally."
        ));
        return Some(note);
    }
    let matches = search(catalog.clone(), &topic, 0, names);
    if let Some(name) = matches["actions"][0]["name"].as_str() {
        if matches!(name, "cloak_delegate" | "cloak_assign") && super::matching::cloud_topic(&topic)
        {
            note.push_str(&format!(
                "\nSay this in the user's language: Voice stays local. One option for a connected app is \
                 {name}. Cloud requests need permission, a configured route and a spending limit. \
                 No cloud provider was contacted."
            ));
        } else if let Some(steps) = workflow(&catalog, name) {
            note.push_str("\nTell the user these steps: ");
            note.push_str(steps);
        } else if let Some(tool) = catalog.iter().find(|t| t["name"] == name) {
            let label = find_domain_for_tool(name).map_or("Cloak", |d| d.display_name);
            let desc = tool["description"].as_str().unwrap_or("");
            note.push_str(&format!(
                "\nWith permission, a connected app can use {label}: {desc}"
            ));
        }
    } else if explicit {
        note.push_str("\nSay only: I couldn't find a matching integration.");
    } else {
        // For example, “What tools do I need to fix a bike?” is an ordinary question.
        return None;
    }
    Some(note)
}

fn workflow(catalog: &[Value], name: &str) -> Option<&'static str> {
    // Suggest a handoff only when the best match starts it and all the steps are available.
    let (steps, answer): (&[&str], _) = match name {
        "cloak_models_matrix" | "cloak_swarm_search" => (
            &["cloak_models_matrix", "cloak_swarm_search"],
            "Check which models fit your device in Local, then search for those models in Swarm.",
        ),
        "cloak_swarm_propose_download" => (
            &[
                "cloak_models_matrix",
                "cloak_swarm_search",
                "cloak_swarm_propose_download",
            ],
            "Check model fit in Local and search in Swarm. If you request a download through an agent, \
            review it yourself under Agent Download Proposals in Swarm. No download was requested.",
        ),
        "cloak_swarm_status" => (
            &["cloak_swarm_status", "cloak_swarm_search"],
            "Check active model downloads in Local, then Swarm. You can also search for models there.",
        ),
        "cloak_notebook_list" | "cloak_notebook_get" | "cloak_notebook_get_cells" => (
            &[
                "cloak_notebook_list",
                "cloak_notebook_get_cells",
                "cloak_write_draft",
            ],
            "Choose a notebook and review its cells. You can ask an approved agent to summarize \
            them and optionally save the draft to Private Inbox.",
        ),
        "cloak_search_library" => (
            &["cloak_search_library", "cloak_write_draft"],
            "Search your approved files in Library. After you choose sources, \
            you can optionally save a summary to Private Inbox.",
        ),
        _ => return None,
    };
    steps
        .iter()
        .all(|n| catalog.iter().any(|t| t["name"] == *n))
        .then_some(answer)
}
