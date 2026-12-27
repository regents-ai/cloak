//! Bundled offline Cloak Guide catalog, sub-millisecond local search, link sanitizer,
//! and damaged-manifest/index recovery fallback (PRD Rev 1 §12).

use cloak_platform::chrome::{CloakDestination, ExternalBrowserConfirmState};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod bundled {
    include!(concat!(env!("OUT_DIR"), "/offline_docs_bundle.rs"));
}

pub const RECOVERY_GUIDE_KEY: &str = "cloak/recovery";

const RECOVERY_GUIDE_MARKDOWN: &str = "\
# Cloak Offline Recovery Guide\n\n\
The bundled guide index or manifest could not be loaded cleanly. Essential offline recovery:\n\n\
- **Turn off cloud:** Open Settings -> General (`Cmd+,` / `Ctrl+,`) and select **Local only** or **Offline Session**.\n\
- **Where did my files go?:** Cloak never modifies project files until you explicitly approve **Apply changes**.\n\
- **Linux checks unavailable:** Reading files and reviewing diffs remain available without an execution guest.\n\
- **Delete a conversation:** Delete from the Chat sidebar to stop active turns and clear saved thread data.\n";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuideHeading {
    pub anchor: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuidePageMeta {
    pub key: String,
    pub group: String,
    pub title: String,
    pub description: String,
    pub path: String,
    pub canonical_url: String,
    pub relative_file: String,
    pub sha256: String,
    pub source_commit: String,
    #[serde(default)]
    pub supplement: bool,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub headings: Vec<GuideHeading>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GuideManifestFile {
    source_commit: String,
    pages: Vec<GuidePageMeta>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchIndexEntry {
    key: String,
    group: String,
    title: String,
    path: String,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    headings: Vec<String>,
    #[serde(default)]
    body_excerpt: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchIndexFile {
    entries: Vec<SearchIndexEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuideSearchHit {
    pub key: String,
    pub group: String,
    pub title: String,
    pub path: String,
    pub score: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_anchor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_snippet: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct PreparedSection {
    anchor: Option<String>,
    heading_raw: Option<String>,
    heading_lower: String,
    lines: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
struct PreparedSearchEntry {
    key: String,
    group: String,
    title: String,
    path: String,
    fields_lower: [String; 5],
    sections: Vec<PreparedSection>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuideLinkTarget {
    InternalPage { key: String, anchor: Option<String> },
    AppRoute { url: String },
    ExternalCopyOnly { url: String },
    ExternalConfirm { url: String },
    Blocked { reason: String },
}

/// Complete offline manual catalog with built-in damaged-index and damaged-manifest fallbacks.
#[derive(Debug, Clone)]
pub struct OfflineGuideCatalog {
    pub source_commit: String,
    pub pages: Vec<GuidePageMeta>,
    pub degraded_manifest: bool,
    pub degraded_index: bool,
    bodies: BTreeMap<String, String>,
    prepared_entries: Vec<PreparedSearchEntry>,
}

impl OfflineGuideCatalog {
    /// Loads the compiled-in 51-page Cloak Guide + Desktop Supplements (zero disk/network I/O).
    pub fn bundled() -> Self {
        let map = bundled::BUNDLED_PAGES
            .iter()
            .map(|&(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        Self::from_json_and_pages(
            bundled::BUNDLED_MANIFEST_JSON,
            bundled::BUNDLED_SEARCH_INDEX_JSON,
            map,
        )
    }

    /// Parses a manifest + search index with safe degradation if either payload is damaged.
    pub fn from_json_and_pages(
        manifest_json: &str,
        index_json: &str,
        bodies: BTreeMap<String, String>,
    ) -> Self {
        let Ok(manifest) = serde_json::from_str::<GuideManifestFile>(manifest_json) else {
            return Self::compiled_recovery_fallback();
        };
        if manifest.pages.is_empty() {
            return Self::compiled_recovery_fallback();
        }
        let index_entries = serde_json::from_str::<SearchIndexFile>(index_json)
            .map(|i| i.entries)
            .unwrap_or_default();
        let degraded_index = index_entries.is_empty();
        let prepared_entries = build_prepared_entries(&manifest.pages, index_entries, &bodies);
        Self {
            source_commit: manifest.source_commit,
            pages: manifest.pages,
            degraded_manifest: false,
            degraded_index,
            bodies,
            prepared_entries,
        }
    }

    fn compiled_recovery_fallback() -> Self {
        let bodies = BTreeMap::from([(RECOVERY_GUIDE_KEY.into(), RECOVERY_GUIDE_MARKDOWN.into())]);
        let pages = vec![GuidePageMeta {
            key: RECOVERY_GUIDE_KEY.into(),
            group: "Recovery".into(),
            title: "Cloak Offline Recovery Guide".into(),
            description: "Compiled-in fallback when guide metadata is damaged.".into(),
            path: "/docs/cloak/recovery".into(),
            canonical_url: "https://regents.sh/docs/cloak".into(),
            relative_file: "recovery.md".into(),
            sha256: String::new(),
            source_commit: "recovery-builtin".into(),
            supplement: true,
            aliases: vec!["recovery".into(), "help".into()],
            headings: Vec::new(),
        }];
        let prepared_entries = build_prepared_entries(&pages, Vec::new(), &bodies);
        Self {
            source_commit: "recovery-builtin".into(),
            pages,
            degraded_manifest: true,
            degraded_index: true,
            bodies,
            prepared_entries,
        }
    }

    pub fn page_meta(&self, key: &str) -> Option<&GuidePageMeta> {
        self.pages.iter().find(|p| p.key == key)
    }

    /// Resolves a page key, `/docs/cloak/...` path, short slug (`install`), or alias.
    pub fn resolve_page_key(&self, raw: &str) -> Option<&GuidePageMeta> {
        let trimmed = raw.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            return None;
        }
        let target_key = trimmed
            .strip_prefix("/docs/")
            .unwrap_or(trimmed)
            .trim_matches('/');
        let prefixed = (target_key != "cloak" && !target_key.starts_with("cloak/"))
            .then(|| format!("cloak/{target_key}"));
        self.pages.iter().find(|p| {
            p.key == target_key
                || p.path == trimmed
                || prefixed.as_deref() == Some(p.key.as_str())
                || p.aliases.iter().any(|a| a == trimmed || a == target_key)
        })
    }

    pub fn page_markdown(&self, key: &str) -> Option<&str> {
        self.bodies.get(key).map(String::as_str)
    }

    /// Searches bundled offline guide pages against pre-normalized title, aliases, headings,
    /// excerpt, and full bundled Markdown (zero per-call full-body lowercasing).
    pub fn search(&self, query: &str) -> Vec<GuideSearchHit> {
        let query = query
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        if query.is_empty() {
            return self
                .pages
                .iter()
                .map(|p| make_hit(&p.key, &p.group, &p.title, &p.path, 1, None, None))
                .collect();
        }
        let terms: Vec<&str> = query
            .split(|c: char| !c.is_alphanumeric())
            .filter(|t| !t.is_empty())
            .collect();
        const WEIGHTS: [(u32, u32); 5] = [(80, 10), (100, 10), (60, 6), (40, 3), (24, 2)];

        let mut scored: Vec<GuideSearchHit> = self
            .prepared_entries
            .iter()
            .filter_map(|e| {
                let score: u32 = e
                    .fields_lower
                    .iter()
                    .zip(WEIGHTS)
                    .map(|(text, (p, t))| match_score(text, &query, &terms, p, t))
                    .sum();
                if score == 0 {
                    return None;
                }
                let (anchor, snippet) = find_best_passage(&e.sections, &query, &terms);
                Some(make_hit(
                    &e.key, &e.group, &e.title, &e.path, score, anchor, snippet,
                ))
            })
            .collect();
        scored.sort_by_cached_key(|hit| {
            (
                hit.title.to_lowercase() != query,
                std::cmp::Reverse(hit.score),
                hit.key.clone(),
            )
        });
        scored
    }

    pub fn resolve_link_from(
        &self,
        current_key: &str,
        href: &str,
        strict_offline: bool,
    ) -> GuideLinkTarget {
        let trimmed = href.trim();
        let Some(fragment) = trimmed.strip_prefix('#') else {
            return self.resolve_link(trimmed, strict_offline);
        };
        let anchor = fragment.trim();
        if has_disallowed_link_chars(trimmed) {
            blocked_link("Link contains disallowed control or bidi characters.")
        } else if anchor.is_empty() || anchor.chars().any(char::is_whitespace) {
            blocked_link("Invalid section anchor.")
        } else if self.page_meta(current_key).is_none() {
            blocked_link("Current guide page unavailable.")
        } else {
            GuideLinkTarget::InternalPage {
                key: current_key.to_owned(),
                anchor: Some(anchor.to_owned()),
            }
        }
    }

    pub fn resolve_link(&self, href: &str, strict_offline: bool) -> GuideLinkTarget {
        let trimmed = href.trim();
        if trimmed.is_empty() {
            return blocked_link("Empty link target.");
        }
        if has_disallowed_link_chars(trimmed) {
            return blocked_link("Link contains disallowed control or bidi characters.");
        }
        if has_ascii_prefix_ci(trimmed, &["cloak://", "cloak-dev://"]) {
            return match CloakDestination::parse_cloak_url(trimmed) {
                Ok(CloakDestination::OAuthCallbackRedacted { .. }) => {
                    blocked_link("OAuth callback links cannot be invoked from the offline guide.")
                }
                Ok(_) => GuideLinkTarget::AppRoute {
                    url: trimmed.to_owned(),
                },
                Err(err) => blocked_link(err),
            };
        }
        // Host boundary enforced so `https://regents.shcloak/...` never matches `https://regents.sh`.
        let internal = strip_ascii_prefix_ci(trimmed, "https://regents.sh")
            .and_then(|rest| is_guide_path(rest, "/docs/cloak").then_some(rest))
            .or_else(|| {
                (is_guide_path(trimmed, "/docs/cloak") || is_guide_path(trimmed, "cloak"))
                    .then_some(trimmed)
            })
            .or_else(|| strip_ascii_prefix_ci(trimmed, "cloak-help://"));
        if let Some(raw) = internal {
            let (path, anchor) = raw.split_once('#').unwrap_or((raw, ""));
            let path_part = path.split('?').next().unwrap_or("").trim_end_matches('/');
            return match self.resolve_page_key(path_part) {
                Some(meta) => GuideLinkTarget::InternalPage {
                    key: meta.key.clone(),
                    anchor: (!anchor.trim().is_empty()).then(|| anchor.trim().to_owned()),
                },
                None => blocked_link(format!("Offline guide topic not found: {path_part}")),
            };
        }
        let url = if trimmed.starts_with('/') && !trimmed.starts_with("//") {
            if trimmed.contains("..")
                || trimmed.contains('\\')
                || trimmed.chars().any(char::is_whitespace)
            {
                return blocked_link(format!("Invalid site path: {trimmed}"));
            }
            format!("https://regents.sh{trimmed}")
        } else if has_ascii_prefix_ci(trimmed, &["https://", "http://"]) {
            trimmed.to_owned()
        } else {
            return blocked_link(format!("Disallowed link scheme: {trimmed}"));
        };
        match ExternalBrowserConfirmState::prepare(&url, strict_offline) {
            Ok(_) if strict_offline => GuideLinkTarget::ExternalCopyOnly { url },
            Ok(_) => GuideLinkTarget::ExternalConfirm { url },
            Err(reason) => blocked_link(reason),
        }
    }
}

fn make_hit(
    key: &str,
    group: &str,
    title: &str,
    path: &str,
    score: u32,
    matched_anchor: Option<String>,
    matched_snippet: Option<String>,
) -> GuideSearchHit {
    GuideSearchHit {
        key: key.to_owned(),
        group: group.to_owned(),
        title: title.to_owned(),
        path: path.to_owned(),
        score,
        matched_anchor,
        matched_snippet,
    }
}

fn blocked_link(reason: impl Into<String>) -> GuideLinkTarget {
    GuideLinkTarget::Blocked {
        reason: reason.into(),
    }
}

fn has_disallowed_link_chars(s: &str) -> bool {
    s.chars()
        .any(|c| c.is_control() || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'))
}

fn strip_ascii_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    s.get(..prefix.len())
        .filter(|head| head.eq_ignore_ascii_case(prefix))
        .map(|_| &s[prefix.len()..])
}

fn has_ascii_prefix_ci(s: &str, prefixes: &[&str]) -> bool {
    prefixes
        .iter()
        .any(|p| strip_ascii_prefix_ci(s, p).is_some())
}

fn is_guide_path(path: &str, prefix: &str) -> bool {
    path.strip_prefix(prefix)
        .is_some_and(|tail| tail.is_empty() || tail.starts_with(['/', '#', '?']))
}

fn build_prepared_entries(
    pages: &[GuidePageMeta],
    mut entries: Vec<SearchIndexEntry>,
    bodies: &BTreeMap<String, String>,
) -> Vec<PreparedSearchEntry> {
    for page in pages {
        if !entries.iter().any(|e| e.key == page.key) {
            entries.push(SearchIndexEntry {
                key: page.key.clone(),
                group: page.group.clone(),
                title: page.title.clone(),
                path: page.path.clone(),
                aliases: page.aliases.clone(),
                headings: page.headings.iter().map(|h| h.title.clone()).collect(),
                body_excerpt: page.description.clone(),
            });
        }
    }
    entries
        .into_iter()
        .map(|e| {
            let md = bodies.get(&e.key).map_or("", String::as_str);
            PreparedSearchEntry {
                fields_lower: [
                    e.aliases.join(" ").to_lowercase(),
                    e.title.to_lowercase(),
                    e.headings.join(" ").to_lowercase(),
                    e.body_excerpt.to_lowercase(),
                    md.to_lowercase(),
                ],
                key: e.key,
                group: e.group,
                title: e.title,
                path: e.path,
                sections: parse_prepared_sections(md),
            }
        })
        .collect()
}

/// Computes a GitHub / offline-manifest compatible heading slug shared with the Help reader.
pub fn guide_heading_anchor_slug(raw_heading: &str) -> String {
    let mut slug = String::with_capacity(raw_heading.len());
    let mut sep = false;
    for ch in raw_heading.chars() {
        if ch.is_ascii_alphanumeric() {
            if sep {
                slug.push('-');
            }
            slug.push(ch.to_ascii_lowercase());
            sep = false;
        } else if ch == '-' || ch.is_whitespace() {
            sep = !slug.is_empty();
        }
    }
    slug
}

/// Parses an ATX Markdown heading line (`# .. ######`) into `(clean_line, title, explicit_anchor)`.
pub fn parse_guide_heading_line(trimmed: &str) -> Option<(String, String, Option<String>)> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    let rest = trimmed
        .get(hashes..)
        .filter(|r| (1..=6).contains(&hashes) && r.starts_with([' ', '\t']))?;
    let raw_title = rest.trim().trim_end_matches('#').trim();
    let explicit = raw_title
        .strip_suffix('}')
        .and_then(|t| t.rsplit_once("{#"))
        .map(|(t, a)| (t.trim(), a.trim()))
        .filter(|(_, a)| {
            !a.is_empty()
                && a.chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
        });
    let (title, explicit) = match explicit {
        Some((t, a)) => (t, Some(a.to_ascii_lowercase())),
        None => (raw_title, None),
    };
    if title.is_empty() {
        return None;
    }
    Some((
        format!("{} {title}", &trimmed[..hashes]),
        title.to_owned(),
        explicit,
    ))
}

fn parse_prepared_sections(md: &str) -> Vec<PreparedSection> {
    let mut sections = Vec::new();
    let mut current = PreparedSection::default();
    let mut seen_slugs = BTreeMap::<String, usize>::new();
    let mut in_fence: Option<&str> = None;

    for line in md.lines() {
        let trimmed = line.trim_start();
        let text = if let Some(fence) = in_fence {
            if trimmed.starts_with(fence) {
                in_fence = None;
                continue;
            }
            trimmed
        } else if let Some(fence) = ["```", "~~~"].into_iter().find(|&m| trimmed.starts_with(m)) {
            in_fence = Some(fence);
            continue;
        } else if let Some((_, title, explicit_anchor)) = parse_guide_heading_line(trimmed) {
            if !current.lines.is_empty() || current.heading_raw.is_some() {
                sections.push(current);
            }
            let base = explicit_anchor.unwrap_or_else(|| guide_heading_anchor_slug(&title));
            let anchor = (!base.is_empty()).then(|| {
                let count = seen_slugs.entry(base.clone()).or_default();
                *count += 1;
                if *count == 1 {
                    base
                } else {
                    format!("{base}-{}", *count - 1)
                }
            });
            current = PreparedSection {
                anchor,
                heading_lower: title.to_lowercase(),
                heading_raw: Some(title),
                lines: Vec::new(),
            };
            continue;
        } else {
            let text = trimmed.trim_end();
            if text
                .chars()
                .all(|ch| matches!(ch, '-' | '_' | '*' | '=' | '|' | ':' | ' '))
            {
                continue;
            }
            text
        };
        if !text.is_empty() {
            current.lines.push((text.to_owned(), text.to_lowercase()));
        }
    }
    if !current.lines.is_empty() || current.heading_raw.is_some() {
        sections.push(current);
    }
    sections
}

fn match_score(
    text: &str,
    query: &str,
    terms: &[&str],
    phrase_points: u32,
    term_points: u32,
) -> u32 {
    if whole_match(text, query).is_some() {
        return phrase_points;
    }
    if terms.len() < 2 {
        return u32::from(text.contains(query));
    }
    let words = terms
        .iter()
        .filter(|term| whole_match(text, term).is_some())
        .count();
    words as u32 * term_points + u32::from(text.contains(query))
}

fn whole_match(text: &str, query: &str) -> Option<usize> {
    text.match_indices(query).find_map(|(start, _)| {
        let inside_word = text[..start].ends_with(char::is_alphanumeric)
            || text[start + query.len()..].starts_with(char::is_alphanumeric);
        (!inside_word).then_some(start)
    })
}

fn find_best_passage(
    sections: &[PreparedSection],
    query: &str,
    terms: &[&str],
) -> (Option<String>, Option<String>) {
    let (mut best, mut out) = (0u32, (None, None));
    for s in sections {
        let hs = match_score(&s.heading_lower, query, terms, 40, 8);
        if hs > best {
            best = hs;
            out = (s.anchor.as_ref(), s.heading_raw.as_ref());
        }
        for (raw, lower) in &s.lines {
            let sc = match_score(lower, query, terms, 36, 7);
            let total = sc + if sc > 0 && hs > 0 { 4 } else { 0 };
            if total > best || (sc > 0 && total == best && hs == best) {
                best = total;
                out = (s.anchor.as_ref(), Some(raw));
            }
        }
    }
    (out.0.cloned(), out.1.map(|t| clean_snippet(t, query)))
}

fn clean_snippet(raw: &str, query: &str) -> String {
    let mut delinked = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some((prefix, after_open)) = rest.split_once('[') {
        delinked.push_str(prefix);
        if let Some((label, after_paren)) = after_open.split_once("](")
            && let Some((_, suffix)) = after_paren.split_once(')')
        {
            delinked.push_str(label);
            rest = suffix;
        } else {
            delinked.push('[');
            rest = after_open;
        }
    }
    delinked.push_str(rest);
    let collapsed = delinked
        .trim()
        .trim_start_matches(['#', '>', '-', '*', ' '])
        .replace("**", "")
        .replace('`', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let lower = collapsed.to_lowercase();
    let start = whole_match(&lower, query)
        .or_else(|| lower.find(query))
        .map_or(0, |i| lower[..i].chars().count().saturating_sub(36));
    let mut chars = collapsed.chars().skip(start);
    let mut snippet: String = chars.by_ref().take(112).collect();
    if start > 0 {
        snippet.insert(0, '…');
    }
    if chars.next().is_some() {
        snippet.push('…');
    }
    snippet
}
