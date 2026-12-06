use cap_std::fs::Dir;
pub mod media;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

use chrono::{SecondsFormat, Utc};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::storage;

const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024; // 2 MiB
const MAX_FILES_PER_FOLDER: usize = 4_000;
const CHUNK_LINES: usize = 40;
const CHUNK_OVERLAP_LINES: usize = 6;
const MAX_CHUNKS_PER_FILE: usize = 128;

const EXCLUDED_DIRS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    ".obsidian",
    ".trash",
    "node_modules",
    ".build",
    "build",
    "target",
    "dist",
    ".next",
    ".nuxt",
    ".venv",
    "venv",
    "__pycache__",
    ".cache",
];

const SECRET_EXTENSIONS: &[&str] = &[
    "pem",
    "key",
    "p12",
    "pfx",
    "jks",
    "keystore",
    "cloakvault",
    "secret",
    "gpg",
    "asc",
    "kdbx",
    "age",
    "env",
];

const SECRET_FILENAMES: &[&str] = &[
    ".env",
    "id_rsa",
    "id_ed25519",
    "id_ecdsa",
    "id_dsa",
    ".netrc",
    ".npmrc",
    ".pypirc",
    "credentials",
    "credentials.json",
    "secrets.json",
    "secrets.yaml",
    "secrets.yml",
    "master.key",
    "auth.json",
    "token.json",
];

const INDEXABLE_EXTENSIONS: &[&str] = &[
    "md", "markdown", "txt", "rst", "rs", "ts", "tsx", "js", "jsx", "py", "swift", "go", "java",
    "c", "h", "cpp", "toml", "yaml", "yml", "json", "html", "css", "sql", "sh", "ps1", "pdf",
    "adoc", "org", "mjs", "cjs", "ex", "exs", "erl", "hrl", "rb", "kt", "kts", "scala", "cc",
    "hpp", "m", "mm", "zig", "sol", "vy", "tla", "ini", "cfg", "graphql", "proto", "scss", "xml",
    "csv", "tsv", "zsh", "bash", "makefile",
];

#[derive(Debug, Error)]
pub enum RagError {
    #[error("Cloak couldn't read the Library. Try again.")]
    Sqlite(#[from] rusqlite::Error),
    #[error("Cloak couldn't read a file in that folder. Try again.")]
    Io(#[from] std::io::Error),
    #[error("That folder doesn't exist. Choose another folder.")]
    InvalidFolder(String),
    #[error("That folder isn't in the Library anymore.")]
    FolderNotFound(String),
    /// The path Cloak was given no longer leads to the folder itself: a part
    /// of it is now a link or is gone.
    #[error("The approved folder changed. Select the folder again.")]
    FolderChanged,
    #[error("Cloak couldn't watch that folder for changes. Try again.")]
    Watch(String),
}

/// Extracted Obsidian / Markdown PKM metadata (YAML frontmatter `title`, `tags`, `aliases`,
/// inline `#tags`, and `[[wikilink]]` targets). Matches `LocalFolderRAGIndex.swift` 1:1.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkdownNoteMetadata {
    pub title: Option<String>,
    pub tags: Vec<String>,
    pub aliases: Vec<String>,
    pub wikilinks: Vec<String>,
}

impl MarkdownNoteMetadata {
    /// Parses YAML frontmatter (`title`, `tags`, `aliases`), inline `#tags`, and
    /// `[[Target#Heading|Display]]` wikilinks from a Markdown document while skipping
    /// fenced ``` and ~~~ code blocks.
    pub fn parse(markdown: &str) -> Self {
        let lines: Vec<&str> = markdown
            .split('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l))
            .collect();
        let mut title: Option<String> = None;
        let mut tags: Vec<String> = Vec::new();
        let mut aliases: Vec<String> = Vec::new();
        let mut body_start_line = 0usize;

        // 1. Optional YAML frontmatter fenced by `---` on line 0.
        if lines.first().is_some_and(|l| l.trim() == "---") {
            let max_scan = lines.len().min(120);
            let closing_idx = (1..max_scan).find(|&i| {
                let t = lines[i].trim();
                t == "---" || t == "..."
            });
            if let Some(end_idx) = closing_idx {
                body_start_line = end_idx + 1;
                let mut active_list_key: Option<&'static str> = None;
                for line in &lines[1..end_idx] {
                    let trimmed = line.trim();
                    if trimmed.is_empty() || trimmed.starts_with('#') {
                        continue;
                    }
                    if let Some(rest) = trimmed.strip_prefix("- ")
                        && let Some(key) = active_list_key
                    {
                        let item = clean_yaml_value(rest);
                        if !item.is_empty() {
                            if key == "tags" {
                                let clean = item.trim_matches('#').trim();
                                if !clean.is_empty() {
                                    tags.push(clean.to_string());
                                }
                            } else if key == "aliases" {
                                aliases.push(item);
                            }
                        }
                        continue;
                    }

                    active_list_key = None;
                    let Some((raw_key, raw_val)) = trimmed.split_once(':') else {
                        continue;
                    };
                    let key = raw_key.trim().to_ascii_lowercase();
                    let val_trimmed = raw_val.trim();
                    match key.as_str() {
                        "title" => {
                            let val = clean_yaml_value(val_trimmed);
                            if !val.is_empty() {
                                title = Some(val);
                            }
                        }
                        "tags" | "tag" => {
                            if val_trimmed.is_empty() {
                                active_list_key = Some("tags");
                            } else {
                                for item in parse_yaml_inline_list(val_trimmed) {
                                    let clean = item.trim_matches('#').trim();
                                    if !clean.is_empty() {
                                        tags.push(clean.to_string());
                                    }
                                }
                            }
                        }
                        "aliases" | "alias" => {
                            if val_trimmed.is_empty() {
                                active_list_key = Some("aliases");
                            } else {
                                aliases.extend(
                                    parse_yaml_inline_list(val_trimmed)
                                        .into_iter()
                                        .filter(|s| !s.is_empty()),
                                );
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        // Deduplicate frontmatter tags preserving order.
        let mut seen_tags: HashSet<String> = HashSet::new();
        tags.retain(|t| seen_tags.insert(t.to_lowercase()));

        // 2. Scan body for `[[wikilinks]]` and inline `#tags` (skipping fenced code blocks).
        let mut wikilinks: Vec<String> = Vec::new();
        let mut seen_links: HashSet<String> = HashSet::new();
        let mut in_code_fence = false;

        for line in lines.iter().skip(body_start_line) {
            let trimmed = line.trim();
            if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
                in_code_fence = !in_code_fence;
                continue;
            }
            if in_code_fence {
                continue;
            }

            // Extract `[[target#heading|alias]]`
            let mut search_from = 0usize;
            while let Some(open_rel) = line[search_from..].find("[[") {
                let open_end = search_from + open_rel + 2;
                let Some(close_rel) = line[open_end..].find("]]") else {
                    break;
                };
                let inner = &line[open_end..open_end + close_rel];
                let before_pipe = inner.split('|').next().unwrap_or(inner);
                let before_hash = before_pipe.split('#').next().unwrap_or(before_pipe);
                let target = before_hash.trim();
                if !target.is_empty() && seen_links.insert(target.to_lowercase()) {
                    wikilinks.push(target.to_string());
                }
                search_from = open_end + close_rel + 2;
            }

            // Extract inline `#tag` tokens preceded by start-of-line, whitespace, `(`, or `[`.
            let chars: Vec<char> = line.chars().collect();
            let mut idx = 0usize;
            while idx < chars.len() {
                if chars[idx] == '#' {
                    let preceded_by_boundary = idx == 0
                        || chars[idx - 1].is_whitespace()
                        || matches!(chars[idx - 1], '(' | '[');
                    if preceded_by_boundary
                        && idx + 1 < chars.len()
                        && chars[idx + 1].is_alphabetic()
                    {
                        let mut end = idx + 1;
                        while end < chars.len() {
                            let c = chars[end];
                            if c.is_alphanumeric() || matches!(c, '_' | '-' | '/') {
                                end += 1;
                            } else {
                                break;
                            }
                        }
                        let tag: String = chars[idx + 1..end].iter().collect();
                        if tag.chars().count() >= 2 && seen_tags.insert(tag.to_lowercase()) {
                            tags.push(tag);
                        }
                        idx = end;
                        continue;
                    }
                }
                idx += 1;
            }
        }

        Self {
            title,
            tags,
            aliases,
            wikilinks,
        }
    }
}

fn clean_yaml_value(raw: &str) -> String {
    raw.trim().trim_matches(['"', '\'']).trim().to_string()
}

fn parse_yaml_inline_list(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    let inner = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    inner
        .split(',')
        .map(clean_yaml_value)
        .filter(|s| !s.is_empty())
        .collect()
}

/// Summary of an indexed local folder in `LocalFolderRagIndex`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RagFolderSummary {
    pub id: String,
    pub path: String,
    pub name: String,
    pub file_count: usize,
    pub chunk_count: usize,
    pub tag_count: usize,
    pub wikilink_count: usize,
    pub last_indexed_at: String,
}

/// The whole index: files and passages across every folder, and its size on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RagIndexSize {
    pub file_count: usize,
    pub chunk_count: usize,
    /// The database with its `-wal` and `-shm` files, as the Mac counts it.
    pub bytes: u64,
}

/// Line-cited BM25 search hit returned by `LocalFolderRagIndex::search`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RagHit {
    pub folder_id: String,
    pub relative_path: String,
    pub citation: String,
    pub snippet: String,
    pub score: f64,
    pub title: Option<String>,
    pub tags: Vec<String>,
    pub wikilinks: Vec<String>,
}

/// Minimal citation DTO suitable for attaching to `ChatTurnResponse`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RagCitation {
    pub relative_path: String,
    pub citation: String,
    pub snippet: String,
}

impl From<&RagHit> for RagCitation {
    fn from(hit: &RagHit) -> Self {
        Self {
            relative_path: hit.relative_path.clone(),
            citation: hit.citation.clone(),
            snippet: hit.snippet.clone(),
        }
    }
}

/// Returns `true` when `path` is safe to ingest into the local RAG index.
/// Strictly rejects dotfiles, `.env` / `.env.*`, private key files, keystores,
/// `.cloakvault` files, `credentials.json`, and unsupported extensions.
pub fn is_allowed_rag_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    if lower.starts_with('.') {
        return false;
    }
    if lower.starts_with(".env") || lower == "env" || lower.contains(".env.") {
        return false;
    }
    if SECRET_FILENAMES.contains(&lower.as_str()) {
        return false;
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if SECRET_EXTENSIONS.contains(&ext.as_str()) {
        return false;
    }
    if lower.contains("secret") && matches!(ext.as_str(), "json" | "yaml" | "yml" | "txt") {
        return false;
    }
    INDEXABLE_EXTENSIONS.contains(&ext.as_str())
        || (ext.is_empty()
            && matches!(
                lower.as_str(),
                "readme" | "license" | "makefile" | "dockerfile" | "changelog"
            ))
}

fn is_excluded_dir_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with('.') || EXCLUDED_DIRS.contains(&lower.as_str())
}

/// Persistent, owner-only SQLite FTS5 local folder RAG index with Obsidian frontmatter,
/// inline `#tags`, `[[wikilinks]]`, BM25 ranking, and line-cited (`L1-L40`) chunking.
pub struct LocalFolderRagIndex {
    conn: Connection,
}

impl LocalFolderRagIndex {
    pub fn default_db_path() -> PathBuf {
        storage::default_data_dir().join("local-rag.sqlite3")
    }

    /// Opens or creates the SQLite FTS5 RAG database at `db_path` with owner-only permissions.
    pub fn open(db_path: &Path) -> Result<Self, RagError> {
        if let Some(parent) = db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            storage::make_owner_only_dir(parent)?;
        }
        let conn = Connection::open(db_path)?;
        let _ = storage::set_owner_only_file_permissions(db_path);
        let index = Self { conn };
        index.init_schema()?;
        Ok(index)
    }

    /// Creates an isolated in-memory SQLite FTS5 RAG index for tests.
    pub fn in_memory() -> Result<Self, RagError> {
        let conn = Connection::open_in_memory()?;
        let index = Self { conn };
        index.init_schema()?;
        Ok(index)
    }

    fn init_schema(&self) -> Result<(), RagError> {
        self.conn.execute_batch(
            r#"
            PRAGMA foreign_keys = ON;
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;

            CREATE TABLE IF NOT EXISTS folders (
                id TEXT PRIMARY KEY,
                path TEXT NOT NULL UNIQUE,
                name TEXT NOT NULL,
                last_indexed_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS files (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                folder_id TEXT NOT NULL,
                relative_path TEXT NOT NULL,
                mtime_secs INTEGER NOT NULL,
                byte_size INTEGER NOT NULL,
                title TEXT,
                tags_json TEXT NOT NULL,
                wikilinks_json TEXT NOT NULL,
                UNIQUE(folder_id, relative_path),
                FOREIGN KEY(folder_id) REFERENCES folders(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS chunks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                file_id INTEGER NOT NULL,
                folder_id TEXT NOT NULL,
                relative_path TEXT NOT NULL,
                start_line INTEGER NOT NULL,
                end_line INTEGER NOT NULL,
                title TEXT,
                tags TEXT NOT NULL,
                wikilinks TEXT NOT NULL,
                content TEXT NOT NULL,
                FOREIGN KEY(file_id) REFERENCES files(id) ON DELETE CASCADE
            );

            CREATE INDEX IF NOT EXISTS idx_files_folder ON files(folder_id);
            CREATE INDEX IF NOT EXISTS idx_chunks_file ON chunks(file_id);
            CREATE INDEX IF NOT EXISTS idx_chunks_folder ON chunks(folder_id);

            CREATE VIRTUAL TABLE IF NOT EXISTS chunks_fts USING fts5(
                relative_path,
                title,
                tags,
                wikilinks,
                content,
                content='chunks',
                content_rowid='id',
                tokenize='porter unicode61'
            );
            "#,
        )?;
        Ok(())
    }

    /// Registers `folder_path` (or reuses its existing folder ID if already registered)
    /// and indexes all safe text/code/markdown files incrementally.
    pub fn add_and_index_folder(
        &mut self,
        folder_path: &Path,
    ) -> Result<RagFolderSummary, RagError> {
        let canonical = fs::canonicalize(folder_path)
            .map_err(|_| RagError::InvalidFolder(folder_path.display().to_string()))?;
        if !canonical.is_dir() {
            return Err(RagError::InvalidFolder(canonical.display().to_string()));
        }
        let path_str = canonical.to_string_lossy().to_string();
        let name = canonical
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Folder")
            .to_string();
        let now_str = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);

        let existing_id: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM folders WHERE path = ?1",
                params![path_str],
                |row| row.get(0),
            )
            .optional()?;

        let folder_id = match existing_id {
            Some(id) => id,
            None => {
                let id = Uuid::new_v4().to_string();
                self.conn.execute(
                    "INSERT INTO folders(id, path, name, last_indexed_at) VALUES (?1, ?2, ?3, ?4)",
                    params![id, path_str, name, now_str],
                )?;
                id
            }
        };

        self.reindex_folder(&folder_id)
    }

    /// Incrementally reindexes a registered folder by `folder_id`, updating changed files
    /// and pruning deleted files without losing untouched rows.
    pub fn reindex_folder(&mut self, folder_id: &str) -> Result<RagFolderSummary, RagError> {
        let folder_row: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT path, name FROM folders WHERE id = ?1",
                params![folder_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;

        let Some((folder_path_str, _name)) = folder_row else {
            return Err(RagError::FolderNotFound(folder_id.to_string()));
        };
        let directory = open_approved_folder(Path::new(&folder_path_str))?;

        // Load existing file cache for incremental mtime/size comparison.
        let mut cached_files: HashMap<String, (i64, i64, i64)> = HashMap::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT id, relative_path, mtime_secs, byte_size FROM files WHERE folder_id = ?1",
            )?;
            let rows = stmt.query_map(params![folder_id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })?;
            for row in rows {
                let (id, rel, mtime, size) = row?;
                cached_files.insert(rel, (id, mtime, size));
            }
        }

        let discovered = walk_safe_files(&directory);
        let mut seen_rel: HashSet<String> = HashSet::new();

        let tx = self.conn.transaction()?;
        for (rel_path, mtime_secs, byte_size) in discovered {
            seen_rel.insert(rel_path.clone());
            if let Some(&(_file_id, prev_mtime, prev_size)) = cached_files.get(&rel_path)
                && prev_mtime == mtime_secs
                && prev_size == byte_size
            {
                continue;
            }

            if let Some(&(old_file_id, _, _)) = cached_files.get(&rel_path) {
                delete_file_and_fts_in_tx(&tx, old_file_id)?;
            }
            let Ok(bytes) = read_source(&directory, &rel_path) else {
                continue;
            };
            let (meta, chunks) = document_chunks(Path::new(&rel_path), &bytes);
            let tags_json = serde_json::to_string(&meta.tags).unwrap_or_else(|_| "[]".to_string());
            let wikilinks_json =
                serde_json::to_string(&meta.wikilinks).unwrap_or_else(|_| "[]".to_string());
            let tags_flat = meta.tags.join(" ");
            let wikilinks_flat = meta.wikilinks.join(" ");

            tx.execute(
                "INSERT INTO files(folder_id, relative_path, mtime_secs, byte_size, title, tags_json, wikilinks_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    folder_id,
                    rel_path,
                    mtime_secs,
                    byte_size,
                    meta.title,
                    tags_json,
                    wikilinks_json
                ],
            )?;
            let file_id = tx.last_insert_rowid();

            let mut insert_chunk = tx.prepare_cached(
                "INSERT INTO chunks(file_id, folder_id, relative_path, start_line, end_line, title, tags, wikilinks, content)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?;
            let mut insert_fts = tx.prepare_cached(
                "INSERT INTO chunks_fts(rowid, relative_path, title, tags, wikilinks, content)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;

            let title_str = meta.title.as_deref().unwrap_or("");
            for (start_line, end_line, content) in chunks {
                insert_chunk.execute(params![
                    file_id,
                    folder_id,
                    rel_path,
                    start_line as i64,
                    end_line as i64,
                    meta.title,
                    tags_flat,
                    wikilinks_flat,
                    content
                ])?;
                let chunk_id = tx.last_insert_rowid();
                insert_fts.execute(params![
                    chunk_id,
                    rel_path,
                    title_str,
                    tags_flat,
                    wikilinks_flat,
                    content
                ])?;
            }
        }

        // Prune deleted files.
        for (rel, (file_id, _, _)) in &cached_files {
            if !seen_rel.contains(rel) {
                delete_file_and_fts_in_tx(&tx, *file_id)?;
            }
        }

        let now_str = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        tx.execute(
            "UPDATE folders SET last_indexed_at = ?1 WHERE id = ?2",
            params![now_str, folder_id],
        )?;
        tx.commit()?;

        self.folder_summary(folder_id)?
            .ok_or_else(|| RagError::FolderNotFound(folder_id.to_string()))
    }

    /// Removes a folder and all of its files, chunks, and FTS5 postings atomically.
    pub fn remove_folder(&mut self, folder_id: &str) -> Result<bool, RagError> {
        let tx = self.conn.transaction()?;
        let file_ids: Vec<i64> = {
            let mut stmt = tx.prepare("SELECT id FROM files WHERE folder_id = ?1")?;
            let mapped = stmt.query_map(params![folder_id], |row| row.get(0))?;
            mapped.collect::<Result<Vec<i64>, _>>()?
        };
        for file_id in file_ids {
            delete_file_and_fts_in_tx(&tx, file_id)?;
        }
        let deleted = tx.execute("DELETE FROM folders WHERE id = ?1", params![folder_id])?;
        tx.commit()?;
        Ok(deleted > 0)
    }

    /// Counts every indexed file and passage and measures the database on disk.
    pub fn index_size(&self) -> Result<RagIndexSize, RagError> {
        let file_count: i64 = self.conn.query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0))?;
        let chunk_count: i64 = self.conn.query_row("SELECT COUNT(*) FROM chunks", [], |r| r.get(0))?;
        let bytes = match self.conn.path().filter(|p| !p.is_empty()) {
            Some(path) => ["", "-wal", "-shm"]
                .iter()
                .filter_map(|suffix| fs::metadata(format!("{path}{suffix}")).ok())
                .map(|meta| meta.len())
                .sum(),
            None => 0,
        };
        Ok(RagIndexSize {
            file_count: file_count.max(0) as usize,
            chunk_count: chunk_count.max(0) as usize,
            bytes,
        })
    }

    /// Deletes every indexed file and passage and gives the space back to the disk, as the
    /// Mac's Clear Index does. The approved folders stay, marked as not indexed, so each one's
    /// Reindex fills it again.
    pub fn clear(&mut self) -> Result<(), RagError> {
        let tx = self.conn.transaction()?;
        tx.execute("INSERT INTO chunks_fts(chunks_fts) VALUES ('delete-all')", [])?;
        tx.execute("DELETE FROM chunks", [])?;
        tx.execute("DELETE FROM files", [])?;
        tx.execute("UPDATE folders SET last_indexed_at = ''", [])?;
        tx.commit()?;
        self.conn.execute("VACUUM", [])?;
        self.conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(())
    }

    /// Lists all indexed folders with file, chunk, distinct tag, and distinct wikilink counts.
    pub fn list_folders(&self) -> Result<Vec<RagFolderSummary>, RagError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM folders ORDER BY name COLLATE NOCASE ASC, path ASC")?;
        let ids: Vec<String> = stmt
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(summary) = self.folder_summary(&id)? {
                out.push(summary);
            }
        }
        Ok(out)
    }

    /// Searches all indexed folders using SQLite FTS5 BM25 ranking with safe query sanitization.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<RagHit>, RagError> {
        self.scoped_search(None, query, limit)
    }

    pub fn scoped_search(
        &self,
        folder: Option<&str>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<RagHit>, RagError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let terms = extract_safe_query_terms(query);
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let fts_match = terms
            .iter()
            .map(|t| format!("\"{}\"", t.replace('"', "")))
            .collect::<Vec<_>>()
            .join(" OR ");

        let candidate_limit = (limit.saturating_mul(4)).max(24) as i64;
        let mut stmt = self.conn.prepare(
            "SELECT c.folder_id, c.relative_path, c.start_line, c.end_line,
                    c.title, f.tags_json, f.wikilinks_json, c.content,
                    bm25(chunks_fts, 2.5, 2.0, 1.5, 1.5, 1.0) AS rank
             FROM chunks_fts
             JOIN chunks c ON c.id = chunks_fts.rowid
             JOIN files f ON f.id = c.file_id
             WHERE chunks_fts MATCH ?1 AND (?3 IS NULL OR c.folder_id = ?3)
             ORDER BY rank ASC
             LIMIT ?2",
        )?;

        let rows = stmt.query_map(params![fts_match, candidate_limit, folder], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, f64>(8)?,
            ))
        })?;

        let mut hits = Vec::new();
        for row in rows {
            let (
                folder_id,
                relative_path,
                start_line,
                end_line,
                title,
                tags_json,
                wikilinks_json,
                content,
                bm25_raw,
            ) = row?;

            let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
            let wikilinks: Vec<String> = serde_json::from_str(&wikilinks_json).unwrap_or_default();

            // SQLite bm25() returns negative scores (more negative == better match).
            let mut score = (-bm25_raw).max(0.05);
            let lower_path = relative_path.to_ascii_lowercase();
            for term in &terms {
                if lower_path.contains(term) {
                    score += 0.75;
                }
                if title
                    .as_deref()
                    .is_some_and(|t| t.to_ascii_lowercase().contains(term))
                {
                    score += 0.6;
                }
                if tags.iter().any(|t| t.to_ascii_lowercase().contains(term)) {
                    score += 0.5;
                }
            }

            let citation =
                document_citation(&relative_path, start_line as usize, end_line as usize);
            let snippet = if folder.is_some() {
                content
            } else {
                make_focused_snippet(&content, &terms, 720)
            };
            hits.push(RagHit {
                folder_id,
                relative_path,
                citation,
                snippet,
                score,
                title,
                tags,
                wikilinks,
            });
        }

        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.relative_path.cmp(&b.relative_path))
        });
        hits.truncate(limit);
        Ok(hits)
    }

    /// Formats ranked `RagHit`s into a bounded, line-cited context block for prompt injection.
    pub fn format_context_block(hits: &[RagHit], max_chars: usize) -> String {
        if hits.is_empty() || max_chars == 0 {
            return String::new();
        }
        let mut out = String::from("Local Workspace Context (cited snippets):\n");
        for hit in hits {
            let mut header = format!("\n--- {} ({}) ---\n", hit.relative_path, hit.citation);
            if let Some(ref title) = hit.title {
                header.push_str(&format!("Title: {title}\n"));
            }
            if !hit.tags.is_empty() {
                header.push_str(&format!("Tags: {}\n", hit.tags.join(", ")));
            }
            let block = format!("{header}{}\n", hit.snippet.trim());
            if out.chars().count() + block.chars().count() > max_chars {
                let remaining = max_chars.saturating_sub(out.chars().count());
                if remaining > 32 {
                    let truncated: String =
                        block.chars().take(remaining.saturating_sub(3)).collect();
                    out.push_str(&truncated);
                    out.push_str("...");
                }
                break;
            }
            out.push_str(&block);
        }
        out
    }

    pub fn library_documents(&self, folder: &str) -> Result<Vec<LibraryDocument>, RagError> {
        let mut stmt = self.conn.prepare("SELECT f.relative_path, c.start_line, c.end_line, c.content FROM files f LEFT JOIN chunks c ON c.file_id = f.id WHERE f.folder_id = ?1 ORDER BY f.relative_path, c.id")?;
        let mut rows = stmt.query([folder])?;
        let mut docs: Vec<LibraryDocument> = Vec::new();
        while let Some(row) = rows.next()? {
            let path: String = row.get(0)?;
            if docs.last().is_none_or(|doc| doc.relative_path != path) {
                docs.push(LibraryDocument {
                    relative_path: path.clone(),
                    passages: Vec::new(),
                });
            }
            if let Some(text) = row.get::<_, Option<String>>(3)? {
                let citation = document_citation(&path, row.get(1)?, row.get(2)?);
                docs.last_mut()
                    .unwrap()
                    .passages
                    .push(LibraryPassage { citation, text });
            }
        }
        Ok(docs)
    }

    pub fn folder_summary(&self, folder_id: &str) -> Result<Option<RagFolderSummary>, RagError> {
        let row: Option<(String, String, String)> = self
            .conn
            .query_row(
                "SELECT path, name, last_indexed_at FROM folders WHERE id = ?1",
                params![folder_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((path, name, last_indexed_at)) = row else {
            return Ok(None);
        };

        let file_count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM files WHERE folder_id = ?1",
            params![folder_id],
            |r| r.get(0),
        )?;
        let chunk_count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM chunks WHERE folder_id = ?1",
            params![folder_id],
            |r| r.get(0),
        )?;

        let mut distinct_tags = BTreeSet::new();
        let mut distinct_links = BTreeSet::new();
        {
            let mut stmt = self
                .conn
                .prepare("SELECT tags_json, wikilinks_json FROM files WHERE folder_id = ?1")?;
            let rows = stmt.query_map(params![folder_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (tags_json, links_json) = row?;
                if let Ok(tags) = serde_json::from_str::<Vec<String>>(&tags_json) {
                    for t in tags {
                        distinct_tags.insert(t.to_lowercase());
                    }
                }
                if let Ok(links) = serde_json::from_str::<Vec<String>>(&links_json) {
                    for l in links {
                        distinct_links.insert(l.to_lowercase());
                    }
                }
            }
        }

        Ok(Some(RagFolderSummary {
            id: folder_id.to_string(),
            path,
            name,
            file_count: file_count.max(0) as usize,
            chunk_count: chunk_count.max(0) as usize,
            tag_count: distinct_tags.len(),
            wikilink_count: distinct_links.len(),
            last_indexed_at,
        }))
    }
}

fn delete_file_and_fts_in_tx(tx: &rusqlite::Transaction<'_>, file_id: i64) -> Result<(), RagError> {
    let old_chunks: Vec<(i64, String, String, String, String, String)> = {
        let mut stmt = tx.prepare_cached(
            "SELECT id, relative_path, COALESCE(title, ''), tags, wikilinks, content
             FROM chunks WHERE file_id = ?1",
        )?;
        let mapped = stmt.query_map(params![file_id], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })?;
        mapped.collect::<Result<Vec<_>, _>>()?
    };

    {
        let mut del_fts = tx.prepare_cached(
            "INSERT INTO chunks_fts(chunks_fts, rowid, relative_path, title, tags, wikilinks, content)
             VALUES ('delete', ?1, ?2, ?3, ?4, ?5, ?6)",
        )?;
        for (id, rel, title, tags, links, content) in old_chunks {
            del_fts.execute(params![id, rel, title, tags, links, content])?;
        }
    }

    tx.execute("DELETE FROM chunks WHERE file_id = ?1", params![file_id])?;
    tx.execute("DELETE FROM files WHERE id = ?1", params![file_id])?;
    Ok(())
}

/// Safe recursive directory walker: skips symlinks, excluded/hidden directories, secret files,
/// and files over `MAX_FILE_BYTES`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryDocument {
    pub relative_path: String,
    pub passages: Vec<LibraryPassage>,
}

#[derive(Debug, Serialize)]
pub struct LibraryPassage {
    pub citation: String,
    pub text: String,
}

fn document_citation(path: &str, start: usize, end: usize) -> String {
    if path.to_ascii_lowercase().ends_with(".pdf") {
        format!("p. {start}")
    } else {
        format_line_citation(start.max(1), end.max(1))
    }
}

/// A registered folder stores its canonical path. Open each component relative to the
/// previous handle so replacing an ancestor with a link cannot redirect the read.
pub(crate) fn open_approved_folder(path: &Path) -> Result<Dir, RagError> {
    let invalid = || RagError::FolderChanged;
    let root = path
        .ancestors()
        .last()
        .filter(|root| root.is_absolute())
        .ok_or_else(invalid)?;
    let mut handle = Dir::open_ambient_dir(root, cap_std::ambient_authority())?.into_std_file();
    for component in path.strip_prefix(root).map_err(|_| invalid())?.components() {
        let Component::Normal(name) = component else {
            return Err(invalid());
        };
        handle = cap_primitives::fs::open_dir_nofollow(&handle, Path::new(name))
            .map_err(|_| invalid())?;
        #[cfg(windows)]
        if std::os::windows::fs::MetadataExt::file_attributes(&handle.metadata()?)
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
        {
            return Err(invalid());
        }
    }
    Ok(Dir::from_std_file(handle))
}

pub fn read_source(directory: &Dir, path: &str) -> std::io::Result<Vec<u8>> {
    let file = directory.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return Err(std::io::Error::other(
            "Source is unavailable or exceeds the indexing size limit.",
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != metadata.len() {
        return Err(std::io::Error::other("Source changed."));
    }
    // PDFs can contain binary data, including scanned pages without extractable text.
    if !path.to_ascii_lowercase().ends_with(".pdf")
        && (bytes.contains(&0) || std::str::from_utf8(&bytes).is_err())
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "This source is not a text document.",
        ));
    }
    Ok(bytes)
}

fn document_chunks(
    path: &Path,
    bytes: &[u8],
) -> (MarkdownNoteMetadata, Vec<(usize, usize, String)>) {
    let extension = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if extension == "pdf" {
        let mut chunks = Vec::new();
        if let Ok(doc) = lopdf::Document::load_mem(bytes) {
            for (page, _) in doc.get_pages() {
                if let Ok(text) = doc.extract_text(&[page]) {
                    let chars: Vec<char> = text.trim().chars().collect();
                    for passage in chars.chunks(1600) {
                        chunks.push((page as usize, page as usize, passage.iter().collect()));
                    }
                }
            }
        }
        return (MarkdownNoteMetadata::default(), chunks);
    }
    let text = std::str::from_utf8(bytes)
        .ok()
        .filter(|s| !s.contains('\0'))
        .unwrap_or("");
    let meta = if matches!(extension.as_str(), "markdown" | "md") {
        MarkdownNoteMetadata::parse(text)
    } else {
        MarkdownNoteMetadata::default()
    };
    (meta, chunk_text_lines(text))
}

pub fn verify_passage(
    root: &Path,
    path: &str,
    citation: &str,
    text: &str,
) -> Result<bool, RagError> {
    if !is_allowed_rag_file(Path::new(path)) {
        return Ok(false);
    }
    let dir = open_approved_folder(root)?;
    let bytes = read_source(&dir, path)?;
    let (_, chunks) = document_chunks(Path::new(path), &bytes);
    Ok(chunks.into_iter().any(|(start, end, content)| {
        content == text && document_citation(path, start, end) == citation
    }))
}

fn walk_safe_files(root: &Dir) -> Vec<(String, i64, i64)> {
    let mut results = Vec::new();
    let mut stack = vec![PathBuf::from(".")];

    while let Some(dir) = stack.pop() {
        let Ok(entries) = root.read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if results.len() >= MAX_FILES_PER_FOLDER {
                return results;
            }
            let path = dir.join(entry.file_name());
            let Ok(meta) = root.symlink_metadata(&path) else {
                continue;
            };
            #[cfg(windows)]
            if cap_std::fs::MetadataExt::file_attributes(&meta)
                & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
                != 0
            {
                continue;
            }
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                if let Some(name) = path.file_name().and_then(|n| n.to_str())
                    && !is_excluded_dir_name(name)
                {
                    stack.push(path);
                }
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            if !is_allowed_rag_file(&path) {
                continue;
            }
            let size = meta.len();
            if size == 0 || size > MAX_FILE_BYTES {
                continue;
            }
            let mtime_secs = meta
                .modified()
                .ok()
                .and_then(|t| t.into_std().duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
                .unwrap_or(0);
            let rel = path
                .strip_prefix(".")
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            results.push((rel, mtime_secs, size as i64));
        }
    }

    results.sort_by(|a, b| a.0.cmp(&b.0));
    results
}

fn chunk_text_lines(text: &str) -> Vec<(usize, usize, String)> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return Vec::new();
    }
    let mut chunks = Vec::new();
    let mut idx = 0usize;
    let step = CHUNK_LINES.saturating_sub(CHUNK_OVERLAP_LINES).max(1);

    while idx < lines.len() && chunks.len() < MAX_CHUNKS_PER_FILE {
        let end = (idx + CHUNK_LINES).min(lines.len());
        let slice = lines[idx..end].join("\n");
        let trimmed = slice.trim();
        if !trimmed.is_empty() {
            chunks.push((idx + 1, end, trimmed.to_string()));
        }
        if end >= lines.len() {
            break;
        }
        idx += step;
    }
    chunks
}

fn format_line_citation(start_line: usize, end_line: usize) -> String {
    if start_line >= end_line {
        format!("L{start_line}")
    } else {
        format!("L{start_line}-L{end_line}")
    }
}

/// Sanitizes arbitrary user queries into safe FTS5 terms so punctuation, quotes,
/// wildcards, or SQLite FTS5 operators (`NEAR`, `NOT`, `AND`, `OR`, `:`, `^`, `*`)
/// can never cause a syntax error or crash.
pub fn extract_safe_query_terms(query: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut terms = Vec::new();
    let mut current = String::new();

    let flush = |buf: &mut String, seen: &mut HashSet<String>, out: &mut Vec<String>| {
        if !buf.is_empty() {
            let token = buf.to_lowercase();
            buf.clear();
            if token.chars().count() >= 2
                && !matches!(token.as_str(), "and" | "or" | "not" | "near")
                && seen.insert(token.clone())
            {
                out.push(token);
            }
        }
    };

    for ch in query.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            current.push(ch);
        } else {
            flush(&mut current, &mut seen, &mut terms);
        }
    }
    flush(&mut current, &mut seen, &mut terms);
    terms.truncate(16);
    terms
}

fn make_focused_snippet(content: &str, terms: &[String], max_chars: usize) -> String {
    if content.chars().count() <= max_chars {
        return content.to_string();
    }
    let lower = content.to_lowercase();
    let first_byte_hit = terms
        .iter()
        .filter_map(|t| lower.find(t))
        .min()
        .unwrap_or(0);

    let char_hit = lower[..first_byte_hit].chars().count();
    let start_char = char_hit.saturating_sub(max_chars / 4);
    let chars: Vec<char> = content.chars().collect();
    let end_char = (start_char + max_chars).min(chars.len());
    let mut out = String::new();
    if start_char > 0 {
        out.push_str("...");
    }
    out.extend(&chars[start_char..end_char]);
    if end_char < chars.len() {
        out.push_str("...");
    }
    out
}

/// Cross-platform live folder watcher backed by `notify` (`ReadDirectoryChangesW` on Windows,
/// `FSEvents` on macOS, `inotify` on Linux).
pub struct RagWatcher {
    watcher: RecommendedWatcher,
    watched: Arc<Mutex<HashMap<String, PathBuf>>>,
}

impl RagWatcher {
    /// Creates a new live folder watcher invoking `on_change(folder_id, changed_path)` whenever
    /// an indexable file inside a watched folder is created, modified, or removed.
    pub fn new<F>(on_change: F) -> Result<Self, RagError>
    where
        F: Fn(String, PathBuf) + Send + Sync + 'static,
    {
        let watched: Arc<Mutex<HashMap<String, PathBuf>>> = Arc::new(Mutex::new(HashMap::new()));
        let watched_cb = Arc::clone(&watched);
        let callback = Arc::new(on_change);

        let watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            let Ok(event) = res else {
                return;
            };
            if event.kind.is_access() {
                return;
            }
            let folders: Vec<(String, PathBuf)> = match watched_cb.lock() {
                Ok(guard) => guard.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
                Err(_) => return,
            };
            for changed_path in event.paths {
                // Skip excluded dirs cleanly without panicking if the path vanished.
                if changed_path
                    .components()
                    .any(|c| c.as_os_str().to_str().is_some_and(is_excluded_dir_name))
                {
                    continue;
                }
                for (folder_id, root) in &folders {
                    if changed_path.starts_with(root) {
                        callback(folder_id.clone(), changed_path.clone());
                        break;
                    }
                }
            }
        })
        .map_err(|e| RagError::Watch(e.to_string()))?;

        Ok(Self { watcher, watched })
    }

    /// Starts watching `path` recursively for `folder_id`. Fails cleanly if `path` does not exist.
    pub fn watch_folder(
        &mut self,
        folder_id: impl Into<String>,
        path: &Path,
    ) -> Result<(), RagError> {
        let canonical = fs::canonicalize(path)
            .map_err(|_| RagError::InvalidFolder(path.display().to_string()))?;
        if !canonical.is_dir() {
            return Err(RagError::InvalidFolder(canonical.display().to_string()));
        }
        let id = folder_id.into();
        self.watcher
            .watch(&canonical, RecursiveMode::Recursive)
            .map_err(|e| RagError::Watch(e.to_string()))?;
        if let Ok(mut guard) = self.watched.lock() {
            guard.insert(id, canonical);
        }
        Ok(())
    }

    /// Stops watching `folder_id` cleanly (never panics if the folder already vanished).
    pub fn unwatch_folder(&mut self, folder_id: &str) {
        let removed = self
            .watched
            .lock()
            .ok()
            .and_then(|mut guard| guard.remove(folder_id));
        if let Some(path) = removed {
            let _ = self.watcher.unwatch(&path);
        }
    }

    pub fn is_watching(&self, folder_id: &str) -> bool {
        self.watched
            .lock()
            .ok()
            .is_some_and(|guard| guard.contains_key(folder_id))
    }

    pub fn watched_folder_ids(&self) -> Vec<String> {
        self.watched
            .lock()
            .ok()
            .map(|guard| guard.keys().cloned().collect())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_obsidian_frontmatter_inline_tags_and_wikilinks_skipping_code_fences() {
        let md = r#"---
title: "Zero-Knowledge Architecture"
tags: [crypto, #privacy]
aliases:
  - ZK Spec
  - "Privacy Design"
---

See [[Threat Model#Network|our threat model]] and [[Payments]].
Discussed under #security/local-first and (#audit-2026).

```markdown
[[IgnoredLink]] #ignored_tag
```

~~~
[[AlsoIgnored]] #also_ignored
~~~

Final note linking [[Threat Model]] again with #privacy.
"#;

        let meta = MarkdownNoteMetadata::parse(md);
        assert_eq!(meta.title.as_deref(), Some("Zero-Knowledge Architecture"));
        assert_eq!(
            meta.tags,
            vec!["crypto", "privacy", "security/local-first", "audit-2026"]
        );
        assert_eq!(meta.aliases, vec!["ZK Spec", "Privacy Design"]);
        assert_eq!(meta.wikilinks, vec!["Threat Model", "Payments"]);
    }

    #[test]
    fn indexes_searches_cites_and_excludes_secrets_and_build_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        // Safe Obsidian note
        fs::write(
            root.join("architecture.md"),
            "---\ntitle: Cloak Gateway\ntags: [gateway, firewall]\n---\n\n\
             CloakDoor enforces loopback isolation and links [[SpendGuard]].\n\
             See #local-only mode for zero cloud egress.\n",
        )
        .unwrap();

        // Multi-line Rust file (>50 lines) to exercise 40-line chunking + 6-line overlap
        let mut long_rs = String::new();
        for i in 1..=65 {
            long_rs.push_str(&format!("// line {i}: loopback_firewall_marker_{i}\n"));
        }
        fs::write(root.join("firewall.rs"), long_rs).unwrap();

        // Secret files and excluded directories MUST be completely skipped!
        fs::write(root.join(".env"), "SECRET_KEY=AKIAIOSFODNN7EXAMPLE\n").unwrap();
        fs::write(
            root.join("prod.env.local"),
            "API_KEY=supersecretvalue12345\n",
        )
        .unwrap();
        fs::write(
            root.join("wallet.pem"),
            "-----BEGIN PRIVATE KEY-----\nabc\n",
        )
        .unwrap();
        fs::write(root.join("id_ed25519"), "openssh-private-key-material\n").unwrap();
        fs::write(
            root.join("backup.cloakvault"),
            "{\"format\":\"regents-cloak-wallet-vault\"}",
        )
        .unwrap();
        fs::write(root.join("credentials.json"), "{\"client_secret\":\"xyz\"}").unwrap();
        fs::write(root.join("binary.txt"), b"\x00\x01\x02not-utf8-binary").unwrap();

        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::write(
            root.join("node_modules/pkg/index.js"),
            "const ignored_nm = 1;",
        )
        .unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join(".git/config"), "ignored_git_config").unwrap();
        fs::create_dir_all(root.join("target")).unwrap();
        fs::write(root.join("target/out.rs"), "ignored_target_code").unwrap();

        let mut index = LocalFolderRagIndex::in_memory().unwrap();
        let summary = index.add_and_index_folder(root).unwrap();
        assert_eq!(summary.file_count, 2);
        assert!(summary.chunk_count >= 3); // 1 for architecture.md + 2 for 65-line firewall.rs
        assert_eq!(summary.tag_count, 3); // gateway, firewall, local-only
        assert_eq!(summary.wikilink_count, 1); // SpendGuard

        // Search finds markdown note with citation & metadata
        let hits = index.search("loopback isolation SpendGuard", 5).unwrap();
        assert!(!hits.is_empty());
        assert_eq!(hits[0].relative_path, "architecture.md");
        assert!(hits[0].citation.starts_with("L1"));
        assert_eq!(hits[0].title.as_deref(), Some("Cloak Gateway"));
        assert!(hits[0].wikilinks.contains(&"SpendGuard".to_string()));

        // Search finds line 60 in second overlapped chunk of firewall.rs
        let line_hits = index.search("loopback_firewall_marker_60", 5).unwrap();
        assert_eq!(line_hits.len(), 1);
        assert_eq!(line_hits[0].relative_path, "firewall.rs");
        assert_eq!(line_hits[0].citation, "L35-L65");

        // Secret files & excluded dirs are NEVER indexed
        assert!(index.search("AKIAIOSFODNN7EXAMPLE", 5).unwrap().is_empty());
        assert!(index.search("supersecretvalue12345", 5).unwrap().is_empty());
        assert!(index.search("ignored_nm", 5).unwrap().is_empty());
        assert!(index.search("ignored_git_config", 5).unwrap().is_empty());
        assert!(index.search("ignored_target_code", 5).unwrap().is_empty());

        // Punctuation & malicious FTS5 syntax NEVER crash SQLite
        let nasty = index
            .search(r#""unclosed (NEAR/0) ^* : NOT OR --"#, 5)
            .unwrap();
        assert!(nasty.is_empty());

        // Context block formatter respects max_chars
        let ctx = LocalFolderRagIndex::format_context_block(&hits, 500);
        assert!(ctx.contains("architecture.md"));
        assert!(ctx.chars().count() <= 500);

        // Incremental reindex picks up new content and prunes deleted files
        fs::write(
            root.join("added.md"),
            "---\ntitle: Incremental Note\n---\n\nFreshly added incremental_rag_token_99.\n",
        )
        .unwrap();
        fs::remove_file(root.join("firewall.rs")).unwrap();
        let reindexed = index.reindex_folder(&summary.id).unwrap();
        assert_eq!(reindexed.file_count, 2);
        assert_eq!(
            index.search("incremental_rag_token_99", 5).unwrap().len(),
            1
        );
        assert!(
            index
                .search("loopback_firewall_marker_60", 5)
                .unwrap()
                .is_empty()
        );

        // Removing folder cleans up cleanly
        assert!(index.remove_folder(&summary.id).unwrap());
        assert!(index.list_folders().unwrap().is_empty());
        assert!(index.search("loopback isolation", 5).unwrap().is_empty());
    }

    #[test]
    fn watcher_watches_and_unwatches_cleanly_even_if_folder_vanishes() {
        let dir = tempfile::tempdir().unwrap();
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_cb = Arc::clone(&seen);
        let mut watcher = RagWatcher::new(move |folder_id, _path| {
            if let Ok(mut guard) = seen_cb.lock() {
                guard.push(folder_id);
            }
        })
        .unwrap();

        watcher.watch_folder("folder-1", dir.path()).unwrap();
        assert!(watcher.is_watching("folder-1"));

        // Drop temp dir before unwatching to prove unwatch never panics on vanished folders.
        drop(dir);
        watcher.unwatch_folder("folder-1");
        assert!(!watcher.is_watching("folder-1"));
    }
}
