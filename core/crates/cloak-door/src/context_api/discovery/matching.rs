//! Match the public action catalog locally. Matching never grants access.
use cloak_core::external_mcp::parse_external_mcp_tool_name;
use cloak_core::find_domain_for_tool;
use serde_json::Value;
use std::cmp::Reverse;

const FILLER: &str = "a an the my me i to for of in on at with from is are be do can have you could \
    would available use what which how much many any some that help need want and or please \
    el la los las un una mi mis de del en quiero necesito cuanto cuanta \
    al por para con y o que cual cuales como hay es son esta estan";

pub(super) fn exact_position(definitions: &[Value], trimmed: &str) -> Option<usize> {
    if let Some(pos) = definitions.iter().position(|t| t["name"] == trimmed) {
        return Some(pos);
    }
    let mut ci = definitions.iter().enumerate().filter(|(_, t)| {
        t["name"]
            .as_str()
            .is_some_and(|n| n.eq_ignore_ascii_case(trimmed))
    });
    match (ci.next(), ci.next()) {
        (Some((pos, _)), None) => Some(pos),
        _ => None,
    }
}

pub(super) fn filter_and_rank(definitions: &mut Vec<Value>, trimmed: &str) {
    let raw_lower = trimmed.to_lowercase();
    let is_id = !raw_lower.contains(char::is_whitespace)
        && raw_lower.contains('_')
        && !provider(&raw_lower);
    // Index both "OpenFace" and "open face". Query casing does not change the match.
    let mut raw = if provider(&raw_lower) {
        vec![raw_lower.clone()]
    } else {
        tokenize(&raw_lower, true)
    };
    if let Some(i) = raw.windows(2).position(|pair| pair == ["look", "up"]) {
        raw.splice(i..i + 2, ["search".to_owned()]);
    }
    if raw.is_empty() {
        definitions.clear();
        return;
    }
    let mut terms: Vec<String> = raw
        .iter()
        .filter(|t| !FILLER.split_whitespace().any(|word| word == t.as_str()))
        .map(|t| normalize(t))
        .collect();
    if raw.iter().any(|word| word == "downloading") {
        terms.push("active".to_owned());
    }
    let strict = terms.is_empty();
    if strict {
        terms = raw;
    }
    let mut scored: Vec<(i32, Value)> = definitions
        .drain(..)
        .filter_map(|t| score(&t, &raw_lower, is_id, &terms, strict).map(|s| (s, t)))
        .collect();
    scored.sort_by_key(|(s, _)| Reverse(*s));
    definitions.extend(scored.into_iter().map(|(_, t)| t));
}

fn fold(c: char) -> char {
    match c.to_lowercase().next().unwrap_or(c) {
        'á' | 'à' | 'ä' | 'â' => 'a',
        'é' | 'è' | 'ë' | 'ê' => 'e',
        'í' | 'ì' | 'ï' | 'î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' => 'o',
        'ú' | 'ù' | 'ü' | 'û' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        other => other,
    }
}

fn tokenize(text: &str, raw_only: bool) -> Vec<String> {
    let mut out = Vec::new();
    for chunk in text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
    {
        let start = out.len();
        let (mut cur, mut prev_lower) = (String::new(), false);
        for ch in chunk.chars() {
            if ch.is_uppercase() && prev_lower {
                out.push(std::mem::take(&mut cur));
            }
            prev_lower = ch.is_lowercase();
            cur.push(fold(ch));
        }
        out.push(cur);
        if out.len() > start + 1 {
            out.push(out[start..].concat());
        }
    }
    if raw_only {
        out
    } else {
        out.into_iter().map(|t| normalize(&t)).collect()
    }
}

fn normalize(word: &str) -> String {
    if let Some(stem) = word.strip_suffix("ies") {
        return format!("{stem}y");
    }
    if word == "locales" {
        return "local".to_owned();
    }
    let stem = if word.len() > 3
        && !["ss", "us", "is", "https", "ipfs"]
            .iter()
            .any(|s| word.ends_with(s))
    {
        word.strip_suffix('s').unwrap_or(word)
    } else {
        word
    };
    match stem {
        "buscar" | "busca" | "busqueda" | "searching" => "search",
        "cazar" | "caza" | "hunting" => "hunt",
        "listar" | "lista" => "list",
        "mostrar" | "muestra" | "ver" => "show",
        "leer" => "read",
        "elegir" | "elige" | "comparar" | "compara" | "choose" | "comparison" => "compare",
        "mejor" | "better" => "recommended",
        "ajustar" | "cabe" => "fit",
        "abrir" | "abre" => "open",
        "estado" => "status",
        "activo" | "activa" | "actual" | "curso" | "currently" | "progress" => "active",
        "descarga" | "descargar" | "downloading" => "download",
        "transferencia" | "transferir" | "transferring" => "transfer",
        "dinero" => "money",
        "solicitar" | "solicitud" | "pedir" | "requesting" => "request",
        "proponer" | "propuesta" | "proposal" | "proposed" | "proposing" => "propose",
        "borrador" => "draft",
        "modelo" => "model",
        "locally" => "local",
        "cuaderno" | "libreta" => "notebook",
        "tarea" | "trabajo" => "task",
        "recompensa" => "bounty",
        "billetera" | "cartera" => "wallet",
        "cuenta" => "account",
        "pago" | "payment" => "pay",
        "perfil" => "profile",
        "nube" => "cloud",
        "instalado" | "instalada" | "installed" => "install",
        "documento" => "document",
        "agente" | "subagent" => "agent",
        "proveedor" => "provider",
        "memoria" => "memory",
        "proyecto" => "project",
        "biblioteca" => "library",
        "archivo" => "file",
        "nota" => "note",
        other => other,
    }
    .to_owned()
}

pub(super) fn cloud_topic(query: &str) -> bool {
    query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .any(|word| {
            matches!(word.to_ascii_lowercase().as_str(), "cloud" | "nube") || provider(word)
        })
}

fn provider(name: &str) -> bool {
    cloak_core::DoorRoute::from_cli_slug(name)
        .is_some_and(|route| route.is_cloud() && route != cloak_core::DoorRoute::BoundlessX402)
}

fn synonyms(term: &str) -> &'static [&'static str] {
    match term {
        "check" => &["status", "show", "get", "compare"],
        "transfer" => &["send"],
        "money" => &["pay", "wallet", "fund"],
        "save" => &["write", "draft"],
        "request" => &["propose", "draft", "stage"],
        "propose" => &["request", "draft", "stage"],
        "hunt" => &["list", "search", "find", "discover"],
        "find" => &["search", "list", "discover", "get"],
        "search" => &["find", "query", "scan", "lookup", "read"],
        "open" => &["get", "list", "read"],
        "list" => &["show", "browse", "discover", "fetch"],
        "show" => &["list", "get", "read", "status", "compare"],
        "read" => &["get", "inspect", "list", "fetch"],
        "active" => &["running", "live", "current"],
        "task" => &["job", "work", "bounty"],
        "model" => &["weight", "quant"],
        _ => &[],
    }
}

fn score(tool: &Value, query: &str, is_id: bool, terms: &[String], strict: bool) -> Option<i32> {
    let id = tool["name"].as_str()?;
    // Only a task accepts a host-pinned route. Discovery never contacts that host.
    if id == "cloak_assign" && query.starts_with("openrouter/") {
        return Some(6);
    }
    if is_id {
        let lower = id.to_lowercase();
        return lower
            .contains(query)
            .then(|| i32::from(lower.starts_with(query)));
    }
    let domain = find_domain_for_tool(id);
    let external = parse_external_mcp_tool_name(id);
    let name = tokenize(external.map_or(id, |(_, tool)| tool), strict);
    let label = [
        domain.map(|d| d.display_name),
        domain.map(|d| d.domain_id),
        external.map(|(server, _)| server),
    ]
    .into_iter()
    .flatten()
    .flat_map(|s| tokenize(s, strict))
    .collect::<Vec<_>>();
    let description = tokenize(tool["description"].as_str().unwrap_or_default(), strict);
    // Every content word must match. A synonym in the name beats an incidental word in the description.
    terms
        .iter()
        .map(|term| {
            let fields = [&name, &label, &description];
            if let Some(i) = fields.iter().position(|words| words.contains(term)) {
                return Some(6 - i as i32);
            }
            if matches!(id, "cloak_assign" | "cloak_delegate") && provider(term) {
                return Some(3);
            }
            if strict {
                return None;
            }
            fields
                .iter()
                .position(|words| words.iter().any(|w| synonyms(term).contains(&w.as_str())))
                .map(|i| 5 - 2 * i as i32)
        })
        .sum()
}
