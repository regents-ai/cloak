use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::privacy_shield::{PrivacyShield, RedactionMap};

/// A single redacted secret hit discovered by `ScrubEngine` (never retains raw values).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScrubSecretHit {
    pub file: String,
    pub line: usize,
    pub kinds: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitHookInstallResult {
    pub hook_path: PathBuf,
    pub already_installed: bool,
    pub appended_to_existing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScrubTextResult {
    pub scrubbed: String,
    pub secret_count: usize,
    pub entity_count: usize,
}

#[derive(Debug, Error)]
pub enum ScrubError {
    #[error("No .git directory found at {0}. Run inside a Git repository root.")]
    NotAGitRepository(String),
    #[error("Cloak couldn't read the files to check. Try again.")]
    Io(#[from] std::io::Error),
}

/// Zero-network secret/PII scanner, staged Git diff scanner, and Git pre-commit hook helper.
pub struct ScrubEngine;

impl ScrubEngine {
    pub const HOOK_MANAGED_START: &'static str = "# >>> cloak-scrub-hook >>>";
    pub const HOOK_MANAGED_END: &'static str = "# <<< cloak-scrub-hook <<<";

    /// Scans `text` line-by-line (plus multi-line PEM blocks) for secrets.
    pub fn scan_lines(text: &str, filename: &str) -> Vec<ScrubSecretHit> {
        let lines: Vec<&str> = text.split('\n').collect();
        let (mut hits, mut found_kinds) = (Vec::new(), HashSet::new());
        for (idx, raw) in lines.iter().enumerate() {
            let kinds: Vec<String> = PrivacyShield::detect_secrets(raw.strip_suffix('\r').unwrap_or(raw))
                .into_iter()
                .map(|f| f.kind)
                .collect();
            if !kinds.is_empty() {
                found_kinds.extend(kinds.iter().cloned());
                hits.push(ScrubSecretHit { file: filename.into(), line: idx + 1, kinds });
            }
        }
        let missing: Vec<String> = PrivacyShield::detect_secrets(text)
            .into_iter()
            .map(|f| f.kind)
            .filter(|k| !found_kinds.contains(k))
            .collect();
        if !missing.is_empty() {
            let start_line = lines.iter().position(|l| l.contains("BEGIN") && l.contains("PRIVATE KEY")).map_or(1, |i| i + 1);
            hits.push(ScrubSecretHit { file: filename.into(), line: start_line, kinds: missing });
        }
        hits
    }

    /// Scans added lines (`+...`) inside a `git diff --cached -U0` unified diff.
    pub fn scan_unified_diff(diff: &str) -> Vec<ScrubSecretHit> {
        let mut hits = Vec::new();
        let (mut current_file, mut current_line) = ("<staged>".to_string(), 0usize);
        let mut added_by_file: BTreeMap<String, (usize, String)> = BTreeMap::new();
        let mut found_kinds_by_file: BTreeMap<String, HashSet<String>> = BTreeMap::new();

        for raw in diff.split('\n') {
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            if let Some(path) = line.strip_prefix("+++ b/") { current_file = path.into(); continue; }
            if line.starts_with("+++ /dev/null") { current_file.clear(); continue; }
            if line.starts_with("@@ ") { current_line = parse_unified_hunk_new_start(line).unwrap_or(1); continue; }
            if current_file.is_empty() { continue; }
            if let Some(content) = line.strip_prefix('+') && !line.starts_with("+++") {
                let kinds: Vec<String> = PrivacyShield::detect_secrets(content).into_iter().map(|f| f.kind).collect();
                if !kinds.is_empty() {
                    found_kinds_by_file.entry(current_file.clone()).or_default().extend(kinds.iter().cloned());
                    hits.push(ScrubSecretHit { file: current_file.clone(), line: current_line.max(1), kinds });
                }
                added_by_file
                    .entry(current_file.clone())
                    .and_modify(|(_, t)| { t.push('\n'); t.push_str(content); })
                    .or_insert_with(|| (current_line.max(1), content.into()));
                current_line += 1;
            } else if line.starts_with(' ') {
                current_line += 1;
            }
        }

        for (file, (first_line, text)) in added_by_file {
            let already = found_kinds_by_file.get(&file);
            let missing: Vec<String> = PrivacyShield::detect_secrets(&text)
                .into_iter()
                .map(|f| f.kind)
                .filter(|k| !already.is_some_and(|s| s.contains(k)))
                .collect();
            if !missing.is_empty() {
                hits.push(ScrubSecretHit { file, line: first_line, kinds: missing });
            }
        }
        hits
    }

    /// Scrubs secrets (always) and optionally reversible private entities from `text`.
    pub fn scrub_text(text: &str, mask_entities: bool, private_terms: &[String]) -> ScrubTextResult {
        let (no_secrets, secret_count) = PrivacyShield::scrub_secrets(text);
        if !mask_entities {
            return ScrubTextResult { scrubbed: no_secrets, secret_count, entity_count: 0 };
        }
        let (scrubbed, entity_count) = RedactionMap::new().mask(&no_secrets, private_terms);
        ScrubTextResult { scrubbed, secret_count, entity_count }
    }

    /// Installs or appends a reversible `cloak scrub --staged` block in `.git/hooks/pre-commit`.
    pub fn install_git_pre_commit_hook(repo_root: &Path, cloak_executable: &str) -> Result<GitHookInstallResult, ScrubError> {
        let git_dir = repo_root.join(".git");
        if !git_dir.exists() {
            return Err(ScrubError::NotAGitRepository(repo_root.display().to_string()));
        }
        let hooks_dir = git_dir.join("hooks");
        fs::create_dir_all(&hooks_dir)?;
        let hook_path = hooks_dir.join("pre-commit");

        let bin = cloak_executable.replace('"', "\\\"");
        let block = format!(
            "{}\nif command -v \"{bin}\" >/dev/null 2>&1; then\n  \"{bin}\" scrub --staged || exit 2\nelif command -v cloak.exe >/dev/null 2>&1; then\n  cloak.exe scrub --staged || exit 2\nelif [ -x \"/Applications/Cloak.app/Contents/MacOS/cloak\" ]; then\n  \"/Applications/Cloak.app/Contents/MacOS/cloak\" scrub --staged || exit 2\nfi\n{}",
            Self::HOOK_MANAGED_START,
            Self::HOOK_MANAGED_END
        );

        let appended_to_existing = if hook_path.exists() {
            let existing = fs::read_to_string(&hook_path)?;
            if existing.contains(Self::HOOK_MANAGED_START) {
                return Ok(GitHookInstallResult { hook_path, already_installed: true, appended_to_existing: false });
            }
            let sep = if existing.ends_with('\n') { "\n" } else { "\n\n" };
            fs::write(&hook_path, format!("{existing}{sep}{block}\n"))?;
            true
        } else {
            fs::write(&hook_path, format!("#!/bin/sh\nset -e\n\n{block}\n"))?;
            false
        };

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&hook_path, fs::Permissions::from_mode(0o755))?;
        }
        Ok(GitHookInstallResult { hook_path, already_installed: false, appended_to_existing })
    }

    /// Reversibly removes Cloak's managed block from `.git/hooks/pre-commit`.
    pub fn uninstall_git_pre_commit_hook(repo_root: &Path) -> Result<bool, ScrubError> {
        let hook_path = repo_root.join(".git").join("hooks").join("pre-commit");
        if !hook_path.exists() { return Ok(false); }
        let existing = fs::read_to_string(&hook_path)?;
        let Some(start) = existing.find(Self::HOOK_MANAGED_START) else { return Ok(false) };
        let Some(end_rel) = existing[start..].find(Self::HOOK_MANAGED_END) else { return Ok(false) };
        let mut end = start + end_rel + Self::HOOK_MANAGED_END.len();
        if existing[end..].starts_with('\n') { end += 1; }
        let cleaned = format!("{}{}", &existing[..start], &existing[end..]);
        let trimmed = cleaned.trim();
        if trimmed.is_empty() || trimmed == "#!/bin/sh\nset -e" {
            let _ = fs::remove_file(&hook_path);
        } else {
            fs::write(&hook_path, format!("{trimmed}\n"))?;
        }
        Ok(true)
    }
}

fn parse_unified_hunk_new_start(header: &str) -> Option<usize> {
    let after = &header[header.find('+')? + 1..];
    after.chars().take_while(char::is_ascii_digit).collect::<String>().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_lines_diffs_scrubs_text_and_installs_reversible_hook() {
        let (aws, gh) = ("AKIAIOSFODNN7EXAMPLE", format!("ghp_{}", "Z".repeat(36)));
        let line_hits = ScrubEngine::scan_lines(&format!("let ok = 1\nlet leaked = \"{aws}\"\nlet fine = 2\n"), "App.rs");
        assert_eq!((line_hits.len(), line_hits[0].file.as_str(), line_hits[0].line), (1, "App.rs", 2));

        let diff = format!("diff --git a/src/config.ts b/src/config.ts\n--- a/src/config.ts\n+++ b/src/config.ts\n@@ -10,1 +10,0 @@\n-const oldSecret = \"{aws}\";\n@@ -24,0 +24,2 @@\n+const clean = \"hello\";\n+const newToken = \"{gh}\";\n");
        let diff_hits = ScrubEngine::scan_unified_diff(&diff);
        assert_eq!((diff_hits.len(), diff_hits[0].file.as_str(), diff_hits[0].line), (1, "src/config.ts", 25));

        let scrubbed = ScrubEngine::scrub_text(&format!("Key={aws} owner=bob@acme.io project=SecretCodename"), true, &["SecretCodename".into()]);
        assert!(!scrubbed.scrubbed.contains(aws) && !scrubbed.scrubbed.contains("bob@acme.io") && !scrubbed.scrubbed.contains("SecretCodename"));
        assert!(scrubbed.secret_count >= 1 && scrubbed.entity_count >= 2);

        let dir = tempfile::tempdir().unwrap();
        let hook_path = dir.path().join(".git").join("hooks").join("pre-commit");
        fs::create_dir_all(hook_path.parent().unwrap()).unwrap();
        fs::write(&hook_path, "#!/bin/sh\necho existing-check\n").unwrap();

        let first = ScrubEngine::install_git_pre_commit_hook(dir.path(), "cloak").unwrap();
        assert!(!first.already_installed && first.appended_to_existing);
        let content = fs::read_to_string(&hook_path).unwrap();
        assert!(content.contains("echo existing-check") && content.contains("scrub --staged"));
        assert!(ScrubEngine::install_git_pre_commit_hook(dir.path(), "cloak").unwrap().already_installed);

        assert!(ScrubEngine::uninstall_git_pre_commit_hook(dir.path()).unwrap());
        let restored = fs::read_to_string(&hook_path).unwrap();
        assert!(restored.contains("echo existing-check") && !restored.contains("cloak-scrub-hook"));
    }
}
