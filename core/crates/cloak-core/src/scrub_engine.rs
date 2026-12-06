use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::privacy_shield::{PrivacyShield, RedactionMap};

/// A single redacted secret hit discovered by `ScrubEngine`.
/// Structurally never retains or prints the raw secret value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScrubSecretHit {
    pub file: String,
    pub line: usize,
    pub kinds: Vec<String>,
}

/// Result of installing or checking the reversible `cloak scrub --staged` Git pre-commit hook.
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

/// Pure, zero-network secret/PII scanner, staged Git diff scanner, and Git pre-commit
/// hook helper powered by Cloak's deterministic `PrivacyShield`.
/// Matches `ScrubEngine.swift` 1:1.
pub struct ScrubEngine;

impl ScrubEngine {
    pub const HOOK_MANAGED_START: &'static str = "# >>> cloak-scrub-hook >>>";
    pub const HOOK_MANAGED_END: &'static str = "# <<< cloak-scrub-hook <<<";

    /// Scans `text` line-by-line (plus multi-line PEM blocks) for secrets without ever
    /// retaining raw secret values.
    pub fn scan_lines(text: &str, filename: &str) -> Vec<ScrubSecretHit> {
        let mut hits = Vec::new();
        let lines: Vec<&str> = text.split('\n').collect();
        let mut found_kinds = HashSet::new();

        for (idx, raw_line) in lines.iter().enumerate() {
            let line_text = raw_line.strip_suffix('\r').unwrap_or(raw_line);
            let findings = PrivacyShield::detect_secrets(line_text);
            if !findings.is_empty() {
                let kinds: Vec<String> = findings.into_iter().map(|f| f.kind).collect();
                for k in &kinds {
                    found_kinds.insert(k.clone());
                }
                hits.push(ScrubSecretHit {
                    file: filename.to_string(),
                    line: idx + 1,
                    kinds,
                });
            }
        }

        // Catch multi-line secrets (such as PEM private keys split across lines) if missed per-line.
        let whole_findings = PrivacyShield::detect_secrets(text);
        let missing: Vec<String> = whole_findings
            .into_iter()
            .map(|f| f.kind)
            .filter(|k| !found_kinds.contains(k))
            .collect();
        if !missing.is_empty() {
            let start_line = lines
                .iter()
                .position(|l| l.contains("BEGIN") && l.contains("PRIVATE KEY"))
                .map(|i| i + 1)
                .unwrap_or(1);
            hits.push(ScrubSecretHit {
                file: filename.to_string(),
                line: start_line,
                kinds: missing,
            });
        }
        hits
    }

    /// Scans added lines (`+...`) inside a `git diff --cached -U0` unified diff, reporting
    /// exact destination file paths and 1-based line numbers while ignoring removed lines.
    pub fn scan_unified_diff(diff: &str) -> Vec<ScrubSecretHit> {
        let mut hits = Vec::new();
        let mut current_file = "<staged>".to_string();
        let mut current_line = 0usize;
        let mut added_by_file: BTreeMap<String, (usize, String)> = BTreeMap::new();
        let mut found_kinds_by_file: BTreeMap<String, HashSet<String>> = BTreeMap::new();

        for raw_line in diff.split('\n') {
            let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
            if let Some(path) = line.strip_prefix("+++ b/") {
                current_file = path.to_string();
                continue;
            }
            if line.starts_with("+++ /dev/null") {
                current_file.clear();
                continue;
            }
            if line.starts_with("@@ ") {
                current_line = parse_unified_hunk_new_start(line).unwrap_or(1);
                continue;
            }
            if current_file.is_empty() {
                continue;
            }
            if let Some(content) = line.strip_prefix('+')
                && !line.starts_with("+++")
            {
                let findings = PrivacyShield::detect_secrets(content);
                if !findings.is_empty() {
                    let kinds: Vec<String> = findings.into_iter().map(|f| f.kind).collect();
                    let entry = found_kinds_by_file
                        .entry(current_file.clone())
                        .or_default();
                    for k in &kinds {
                        entry.insert(k.clone());
                    }
                    hits.push(ScrubSecretHit {
                        file: current_file.clone(),
                        line: current_line.max(1),
                        kinds,
                    });
                }
                added_by_file
                    .entry(current_file.clone())
                    .and_modify(|(_, text)| {
                        text.push('\n');
                        text.push_str(content);
                    })
                    .or_insert_with(|| (current_line.max(1), content.to_string()));
                current_line += 1;
            } else if line.starts_with(' ') {
                current_line += 1;
            }
        }

        // Catch multi-line secrets added across consecutive staged `+` lines.
        for (file, (first_line, text)) in added_by_file {
            let already = found_kinds_by_file.get(&file);
            let missing: Vec<String> = PrivacyShield::detect_secrets(&text)
                .into_iter()
                .map(|f| f.kind)
                .filter(|k| !already.is_some_and(|set| set.contains(k)))
                .collect();
            if !missing.is_empty() {
                hits.push(ScrubSecretHit {
                    file,
                    line: first_line,
                    kinds: missing,
                });
            }
        }
        hits
    }

    /// Scrubs secrets (always) and optionally reversible private entities from `text`.
    pub fn scrub_text(
        text: &str,
        mask_entities: bool,
        private_terms: &[String],
    ) -> ScrubTextResult {
        let (no_secrets, secret_count) = PrivacyShield::scrub_secrets(text);
        if !mask_entities {
            return ScrubTextResult {
                scrubbed: no_secrets,
                secret_count,
                entity_count: 0,
            };
        }
        let mut map = RedactionMap::new();
        let (masked, entity_count) = map.mask(&no_secrets, private_terms);
        ScrubTextResult {
            scrubbed: masked,
            secret_count,
            entity_count,
        }
    }

    /// Installs or safely appends a reversible `cloak scrub --staged` block inside
    /// `<repo_root>/.git/hooks/pre-commit`, preserving any existing user hook content.
    pub fn install_git_pre_commit_hook(
        repo_root: &Path,
        cloak_executable: &str,
    ) -> Result<GitHookInstallResult, ScrubError> {
        let git_dir = repo_root.join(".git");
        if !git_dir.exists() {
            return Err(ScrubError::NotAGitRepository(
                repo_root.display().to_string(),
            ));
        }
        let hooks_dir = git_dir.join("hooks");
        fs::create_dir_all(&hooks_dir)?;
        let hook_path = hooks_dir.join("pre-commit");

        let escaped_bin = cloak_executable.replace('"', "\\\"");
        let managed_block = format!(
            "{start}\n\
if command -v \"{escaped_bin}\" >/dev/null 2>&1; then\n\
  \"{escaped_bin}\" scrub --staged || exit 2\n\
elif command -v cloak.exe >/dev/null 2>&1; then\n\
  cloak.exe scrub --staged || exit 2\n\
elif [ -x \"/Applications/Cloak.app/Contents/MacOS/cloak\" ]; then\n\
  \"/Applications/Cloak.app/Contents/MacOS/cloak\" scrub --staged || exit 2\n\
fi\n\
{end}",
            start = Self::HOOK_MANAGED_START,
            end = Self::HOOK_MANAGED_END,
        );

        let result = if hook_path.exists() {
            let existing = fs::read_to_string(&hook_path)?;
            if existing.contains(Self::HOOK_MANAGED_START) {
                return Ok(GitHookInstallResult {
                    hook_path,
                    already_installed: true,
                    appended_to_existing: false,
                });
            }
            let separator = if existing.ends_with('\n') { "\n" } else { "\n\n" };
            let combined = format!("{existing}{separator}{managed_block}\n");
            fs::write(&hook_path, combined.as_bytes())?;
            GitHookInstallResult {
                hook_path: hook_path.clone(),
                already_installed: false,
                appended_to_existing: true,
            }
        } else {
            let content = format!("#!/bin/sh\nset -e\n\n{managed_block}\n");
            fs::write(&hook_path, content.as_bytes())?;
            GitHookInstallResult {
                hook_path: hook_path.clone(),
                already_installed: false,
                appended_to_existing: false,
            }
        };

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&hook_path, fs::Permissions::from_mode(0o755))?;
        }
        Ok(result)
    }

    /// Reversibly removes Cloak's managed block from `<repo_root>/.git/hooks/pre-commit`.
    pub fn uninstall_git_pre_commit_hook(repo_root: &Path) -> Result<bool, ScrubError> {
        let hook_path = repo_root.join(".git").join("hooks").join("pre-commit");
        if !hook_path.exists() {
            return Ok(false);
        }
        let existing = fs::read_to_string(&hook_path)?;
        let Some(start) = existing.find(Self::HOOK_MANAGED_START) else {
            return Ok(false);
        };
        let Some(end_rel) = existing[start..].find(Self::HOOK_MANAGED_END) else {
            return Ok(false);
        };
        let mut end = start + end_rel + Self::HOOK_MANAGED_END.len();
        if existing[end..].starts_with('\n') {
            end += 1;
        }
        let mut cleaned = String::with_capacity(existing.len());
        cleaned.push_str(&existing[..start]);
        cleaned.push_str(&existing[end..]);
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
    let plus_idx = header.find('+')?;
    let after_plus = &header[plus_idx + 1..];
    let digits: String = after_plus
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_lines_diffs_scrubs_text_and_installs_reversible_hook() {
        let aws = "AKIAIOSFODNN7EXAMPLE";
        let gh = format!("ghp_{}", "Z".repeat(36));

        // 1. Line scan
        let sample = format!("let ok = 1\nlet leaked = \"{aws}\"\nlet fine = 2\n");
        let line_hits = ScrubEngine::scan_lines(&sample, "App.rs");
        assert_eq!(line_hits.len(), 1);
        assert_eq!(line_hits[0].file, "App.rs");
        assert_eq!(line_hits[0].line, 2);

        // 2. Unified diff ignores `-` lines and reports exact `+` line number
        let diff = format!(
            "diff --git a/src/config.ts b/src/config.ts\n\
--- a/src/config.ts\n\
+++ b/src/config.ts\n\
@@ -10,1 +10,0 @@\n\
-const oldSecret = \"{aws}\";\n\
@@ -24,0 +24,2 @@\n\
+const clean = \"hello\";\n\
+const newToken = \"{gh}\";\n"
        );
        let diff_hits = ScrubEngine::scan_unified_diff(&diff);
        assert_eq!(diff_hits.len(), 1);
        assert_eq!(diff_hits[0].file, "src/config.ts");
        assert_eq!(diff_hits[0].line, 25);

        // 3. Pipe scrubber
        let scrubbed = ScrubEngine::scrub_text(
            &format!("Key={aws} owner=bob@acme.io project=SecretCodename"),
            true,
            &["SecretCodename".to_string()],
        );
        assert!(!scrubbed.scrubbed.contains(aws));
        assert!(!scrubbed.scrubbed.contains("bob@acme.io"));
        assert!(!scrubbed.scrubbed.contains("SecretCodename"));
        assert!(scrubbed.secret_count >= 1);
        assert!(scrubbed.entity_count >= 2);

        // 4. Hook install is idempotent and reversible
        let dir = tempfile::tempdir().unwrap();
        let hooks = dir.path().join(".git").join("hooks");
        fs::create_dir_all(&hooks).unwrap();
        let hook_path = hooks.join("pre-commit");
        fs::write(&hook_path, "#!/bin/sh\necho existing-check\n").unwrap();

        let first = ScrubEngine::install_git_pre_commit_hook(dir.path(), "cloak").unwrap();
        assert!(!first.already_installed);
        assert!(first.appended_to_existing);
        let content = fs::read_to_string(&hook_path).unwrap();
        assert!(content.contains("echo existing-check"));
        assert!(content.contains("scrub --staged"));

        let second = ScrubEngine::install_git_pre_commit_hook(dir.path(), "cloak").unwrap();
        assert!(second.already_installed);

        assert!(ScrubEngine::uninstall_git_pre_commit_hook(dir.path()).unwrap());
        let restored = fs::read_to_string(&hook_path).unwrap();
        assert!(restored.contains("echo existing-check"));
        assert!(!restored.contains("cloak-scrub-hook"));
    }
}
