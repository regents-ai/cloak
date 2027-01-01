use cap_std::fs::Dir;
pub mod media;
use std::collections::{BTreeSet, BinaryHeap, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH; use chrono::{SecondsFormat, Utc}; use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher}; use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize}; use thiserror::Error; use uuid::Uuid; use crate::storage; const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_FILES_PER_FOLDER: usize = 4_000; const MAX_WALK_DEPTH: usize = 32; const MAX_WALK_ENTRIES: usize = 40_000; const CHUNK_LINES: usize = 40; const CHUNK_OVERLAP_LINES: usize = 6; const MAX_CHUNKS_PER_FILE: usize = 128;
const EXCLUDED_DIRS: &[&str] = &[".git", ".hg", ".svn", ".obsidian", ".trash", "node_modules", ".build", "build", "target",
    "dist", ".next", ".nuxt", ".venv", "venv", "__pycache__", ".cache",]; const SECRET_EXTENSIONS: &[&str] = &[
    "pem", "key", "p12", "pfx", "jks", "keystore", "cloakvault", "secret", "gpg", "asc", "kdbx", "age", "env",]; const SECRET_FILENAMES: &[&str] = &[
    ".env", "id_rsa", "id_ed25519", "id_ecdsa", "id_dsa", ".netrc", ".npmrc", ".pypirc", "credentials", "credentials.json", "secrets.json", "secrets.yaml", "secrets.yml",
    "master.key", "auth.json", "token.json",]; const INDEXABLE_EXTENSIONS: &[&str] = &["md", "markdown", "txt", "rst", "rs", "ts", "tsx", "js", "jsx", "py", "swift", "go", "java",
    "c", "h", "cpp", "toml", "yaml", "yml", "json", "html", "css", "sql", "sh", "ps1", "pdf",
    "adoc", "org", "mjs", "cjs", "ex", "exs", "erl", "hrl", "rb", "kt", "kts", "scala", "cc",
    "hpp", "m", "mm", "zig", "sol", "vy", "tla", "ini", "cfg", "graphql", "proto", "scss", "xml", "csv", "tsv", "zsh", "bash", "makefile",];
#[derive(Debug, Error)] pub enum RagError { #[error("Cloak couldn't read the Library. Try again.")] Sqlite(#[from] rusqlite::Error),
    #[error("Cloak couldn't read a file in that folder. Try again.")] Io(#[from] std::io::Error), #[error("That folder doesn't exist. Choose another folder.")]
    InvalidFolder(String), #[error("That folder isn't in the Library anymore.")] FolderNotFound(String), #[error("The approved folder changed. Select the folder again.")]
    FolderChanged, #[error("Cloak couldn't watch that folder for changes. Try again.")] Watch(String), }
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct MarkdownNoteMetadata { pub title: Option<String>,
    pub tags: Vec<String>, pub aliases: Vec<String>, pub wikilinks: Vec<String>, }
impl MarkdownNoteMetadata {
    pub fn parse(markdown: &str) -> Self { let lines: Vec<&str> = markdown.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
        let (mut title, mut tags, mut aliases) = (None, Vec::new(), Vec::new()); let mut body_start = 0usize; if lines.first().is_some_and(|l| l.trim() == "---")
            && let Some(end_idx) = (1..lines.len().min(120)).find(|&i| matches!(lines[i].trim(), "---" | "...")) { body_start = end_idx + 1;
            let mut active_list: Option<&str> = None; for line in &lines[1..end_idx] { let trimmed = line.trim(); if trimmed.is_empty() || trimmed.starts_with('#') { continue; }
                if let Some(rest) = trimmed.strip_prefix("- ") && let Some(key) = active_list { let item = clean_yaml_value(rest); if key == "tags" {
                        let clean = item.trim_matches('#').trim(); if !clean.is_empty() { tags.push(clean.to_string()); }
                    } else if key == "aliases" && !item.is_empty() { aliases.push(item); } continue; } active_list = None;
                let Some((k, v)) = trimmed.split_once(':') else { continue }; let val = v.trim(); match k.trim().to_ascii_lowercase().as_str() { "title" => {
                        let clean = clean_yaml_value(val); if !clean.is_empty() { title = Some(clean); } } "tags" | "tag" => { if val.is_empty() { active_list = Some("tags"); }
                        else { tags.extend(parse_yaml_inline_list(val).into_iter().filter_map(|i| { let c = i.trim_matches('#').trim(); (!c.is_empty()).then(|| c.to_string()) }));
                        } } "aliases" | "alias" => { if val.is_empty() { active_list = Some("aliases"); } else { aliases.extend(parse_yaml_inline_list(val)); } } _ => {} } } }
        let mut seen_tags = HashSet::new(); tags.retain(|t| seen_tags.insert(t.to_lowercase()));
        let (mut wikilinks, mut seen_links, mut in_fence) = (Vec::new(), HashSet::new(), false); for line in lines.iter().skip(body_start) { let trimmed = line.trim();
            if trimmed.starts_with("```") || trimmed.starts_with("~~~") { in_fence = !in_fence; continue; }
            if in_fence { continue; } let mut pos = 0usize; while let Some(open_rel) = line[pos..].find("[[") { let open_end = pos + open_rel + 2;
                let Some(close_rel) = line[open_end..].find("]]") else { break }; let target = line[open_end..open_end + close_rel]
                    .split('|').next().unwrap_or("").split('#').next().unwrap_or("").trim();
                if !target.is_empty() && seen_links.insert(target.to_lowercase()) { wikilinks.push(target.to_string()); } pos = open_end + close_rel + 2; }
            let chars: Vec<char> = line.chars().collect(); let mut idx = 0usize; while idx < chars.len() { if chars[idx] == '#'
                    && (idx == 0 || chars[idx - 1].is_whitespace() || matches!(chars[idx - 1], '(' | '[')) && chars.get(idx + 1).is_some_and(|c| c.is_alphabetic()) {
                    let mut end = idx + 1; while end < chars.len() && (chars[end].is_alphanumeric() || matches!(chars[end], '_' | '-' | '/')) { end += 1; }
                    let tag: String = chars[idx + 1..end].iter().collect(); if tag.chars().count() >= 2 && seen_tags.insert(tag.to_lowercase()) { tags.push(tag); } idx = end;
                    continue; } idx += 1; } } Self { title, tags, aliases, wikilinks } } }
fn clean_yaml_value(raw: &str) -> String { raw.trim().trim_matches(['"', '\'']).trim().to_string() }
fn parse_yaml_inline_list(raw: &str) -> Vec<String> { let t = raw.trim(); t.strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or(t)
        .split(',').map(clean_yaml_value).filter(|s| !s.is_empty()).collect() }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct RagFolderSummary { pub id: String, pub path: String, pub name: String,
    pub file_count: usize, pub chunk_count: usize, pub tag_count: usize, pub wikilink_count: usize, pub last_indexed_at: String, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct RagIndexSize { pub file_count: usize, pub chunk_count: usize, pub bytes: u64 }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct RagHit { pub folder_id: String, pub relative_path: String,
    pub citation: String, pub snippet: String, pub score: f64, pub title: Option<String>, pub tags: Vec<String>, pub wikilinks: Vec<String>, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct RagCitation { pub relative_path: String, pub citation: String, pub snippet: String }
impl From<&RagHit> for RagCitation {
    fn from(hit: &RagHit) -> Self { Self { relative_path: hit.relative_path.clone(), citation: hit.citation.clone(), snippet: hit.snippet.clone() } } }
pub fn is_allowed_rag_file(path: &Path) -> bool { let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false }; let lower = name.to_ascii_lowercase();
    if lower.starts_with('.') || lower == "env" || lower.contains(".env.") || SECRET_FILENAMES.contains(&lower.as_str()) { return false; }
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default(); if SECRET_EXTENSIONS.contains(&ext.as_str())
        || (lower.contains("secret") && matches!(ext.as_str(), "json" | "yaml" | "yml" | "txt")) { return false; } INDEXABLE_EXTENSIONS.contains(&ext.as_str())
        || (ext.is_empty() && matches!(lower.as_str(), "readme" | "license" | "makefile" | "dockerfile" | "changelog")) }
fn is_excluded_dir_name(name: &str) -> bool { let lower = name.to_ascii_lowercase(); lower.starts_with('.') || EXCLUDED_DIRS.contains(&lower.as_str()) }
pub struct LocalFolderRagIndex {
    conn: Connection,
    vector_cache: Mutex<Option<VectorSlabCache>>,
}
impl LocalFolderRagIndex {
    pub fn default_db_path() -> PathBuf { storage::default_data_dir().join("local-rag.sqlite3") }
    pub fn open(db_path: &Path) -> Result<Self, RagError> {
        if let Some(parent) = db_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            storage::make_owner_only_dir(parent)?;
        }
        let conn = Connection::open(db_path)?;
        let _ = storage::set_owner_only_file_permissions(db_path);
        let index = Self { conn, vector_cache: Mutex::new(None) };
        index.init_schema()?;
        Ok(index)
    }
    pub fn in_memory() -> Result<Self, RagError> {
        let index = Self {
            conn: Connection::open_in_memory()?,
            vector_cache: Mutex::new(None),
        };
        index.init_schema()?;
        Ok(index)
    }
    fn init_schema(&self) -> Result<(), RagError> {
        self.conn.execute_batch(
            "PRAGMA busy_timeout = 5000;
             PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA temp_store = MEMORY;
             CREATE TABLE IF NOT EXISTS folders (
                 id TEXT PRIMARY KEY, path TEXT NOT NULL UNIQUE, name TEXT NOT NULL, last_indexed_at TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS files (
                 id INTEGER PRIMARY KEY AUTOINCREMENT, folder_id TEXT NOT NULL, relative_path TEXT NOT NULL,
                 mtime_secs INTEGER NOT NULL, byte_size INTEGER NOT NULL, title TEXT,
                 tags_json TEXT NOT NULL, wikilinks_json TEXT NOT NULL,
                 UNIQUE(folder_id, relative_path),
                 FOREIGN KEY(folder_id) REFERENCES folders(id) ON DELETE CASCADE
             );
             CREATE TABLE IF NOT EXISTS chunks (
                 id INTEGER PRIMARY KEY AUTOINCREMENT, file_id INTEGER NOT NULL, folder_id TEXT NOT NULL,
                 relative_path TEXT NOT NULL, start_line INTEGER NOT NULL, end_line INTEGER NOT NULL,
                 title TEXT, tags TEXT NOT NULL, wikilinks TEXT NOT NULL, content TEXT NOT NULL,
                 FOREIGN KEY(file_id) REFERENCES files(id) ON DELETE CASCADE
             );
             CREATE INDEX IF NOT EXISTS idx_files_folder ON files(folder_id);
             CREATE INDEX IF NOT EXISTS idx_chunks_file ON chunks(file_id);
             CREATE INDEX IF NOT EXISTS idx_chunks_folder ON chunks(folder_id);
             CREATE VIRTUAL TABLE IF NOT EXISTS chunks_fts USING fts5(
                 relative_path, title, tags, wikilinks, content,
                 content='chunks', content_rowid='id', tokenize='porter unicode61'
             );
             CREATE TABLE IF NOT EXISTS chunk_vectors (
                 chunk_id INTEGER PRIMARY KEY,
                 dim INTEGER NOT NULL,
                 scale REAL NOT NULL,
                 vec_i8 BLOB NOT NULL,
                 FOREIGN KEY(chunk_id) REFERENCES chunks(id) ON DELETE CASCADE
             );",
        )?;
        self.upgrade_search_tokens()
    }

    // Only the derived postings change. Keep original excerpts, citations, grants and vector IDs intact.
    fn upgrade_search_tokens(&self) -> Result<(), RagError> {
        let version: i32 = self.conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version >= SCRIPT_TOKENS {
            return Ok(());
        }
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, rusqlite::TransactionBehavior::Immediate)?;
        let version: i32 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version < SCRIPT_TOKENS {
            let mut old = tx.prepare("SELECT id, relative_path, COALESCE(title,''), tags, wikilinks, content FROM chunks")?;
            let mut rows = old.query([])?;
            let mut delete = tx.prepare(DELETE_SEARCH_ROW)?;
            let mut insert = tx.prepare(INSERT_SEARCH_ROW)?;
            while let Some(row) = rows.next()? {
                let id = row.get::<_, i64>(0)?;
                let fields: [String; 5] = [row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?];
                if fields.iter().any(|text| text.contains(unspaced_letter)) {
                    delete.execute(params![id, fields[0], fields[1], fields[2], fields[3], fields[4]])?;
                    index_search_row(&mut insert, id, fields.each_ref().map(String::as_str))?;
                }
            }
            tx.pragma_update(None, "user_version", SCRIPT_TOKENS)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn add_and_index_folder(&mut self, folder_path: &Path) -> Result<RagFolderSummary, RagError> {
        let canonical = fs::canonicalize(folder_path).map_err(|_| RagError::InvalidFolder(folder_path.display().to_string()))?;
        if !canonical.is_dir() { return Err(RagError::InvalidFolder(canonical.display().to_string())); } let path_str = canonical.to_string_lossy().to_string();
        let name = canonical.file_name().and_then(|n| n.to_str()).filter(|s| !s.is_empty()).unwrap_or("Folder"); let existing: Option<String> = self
            .conn.query_row("SELECT id FROM folders WHERE path = ?1", params![path_str], |r| r.get(0)).optional()?; let folder_id = match existing { Some(id) => id, None => {
                let id = Uuid::new_v4().to_string(); let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true); self.conn.execute(
                    "INSERT INTO folders(id, path, name, last_indexed_at) VALUES (?1, ?2, ?3, ?4)", params![id, path_str, name, now],)?; id } }; self.reindex_folder(&folder_id) }
    pub fn reindex_folder(&mut self, folder_id: &str) -> Result<RagFolderSummary, RagError> { let folder_path_str: String = self.conn
            .query_row("SELECT path FROM folders WHERE id = ?1", params![folder_id], |r| r.get(0)).optional()?.ok_or_else(|| RagError::FolderNotFound(folder_id.into()))?;
        let directory = open_approved_folder(Path::new(&folder_path_str))?; let cached_files: HashMap<String, (i64, i64, i64)> = {
            let mut stmt = self.conn.prepare("SELECT id, relative_path, mtime_secs, byte_size FROM files WHERE folder_id = ?1")?;
            let rows = stmt.query_map(params![folder_id], |r| Ok((r.get::<_, String>(1)?, (r.get(0)?, r.get(2)?, r.get(3)?))))?; rows.collect::<Result<_, _>>()? };
        let discovered = walk_safe_files(&directory);
        let mut seen_rel = HashSet::new();
        let mut vectors_dirty = false;
        let tx = self.conn.transaction()?;
        for (rel_path, mtime_secs, byte_size) in discovered {
            seen_rel.insert(rel_path.clone());
            if let Some(&(old_id, prev_m, prev_s)) = cached_files.get(&rel_path) {
                if prev_m == mtime_secs && prev_s == byte_size {
                    continue;
                }
                delete_file_and_fts_in_tx(&tx, old_id)?;
                vectors_dirty = true;
            }
            let Ok(bytes) = read_source(&directory, &rel_path) else { continue };
            let (meta, chunks) = document_chunks(Path::new(&rel_path), &bytes); let tags_json = serde_json::to_string(&meta.tags).unwrap_or_else(|_| "[]".into());
            let links_json = serde_json::to_string(&meta.wikilinks).unwrap_or_else(|_| "[]".into()); let (tags_flat, links_flat) = (meta.tags.join(" "), meta.wikilinks.join(" "));
            tx.execute("INSERT INTO files(folder_id, relative_path, mtime_secs, byte_size, title, tags_json, wikilinks_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![folder_id, rel_path, mtime_secs, byte_size, meta.title, tags_json, links_json],)?; let file_id = tx.last_insert_rowid();
            let mut ins_chunk = tx.prepare_cached(
                "INSERT INTO chunks(file_id, folder_id, relative_path, start_line, end_line, title, tags, wikilinks, content) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",)?;
            let mut ins_fts = tx.prepare_cached(INSERT_SEARCH_ROW)?;
            let title_str = meta.title.as_deref().unwrap_or(""); for (start_line, end_line, content) in chunks {
                ins_chunk.execute(params![file_id, folder_id, rel_path, start_line as i64, end_line as i64, meta.title, tags_flat, links_flat, content])?;
                index_search_row(&mut ins_fts, tx.last_insert_rowid(), [&rel_path, title_str, &tags_flat, &links_flat, &content])?;
            }
        }
        for (rel, &(file_id, _, _)) in &cached_files {
            if !seen_rel.contains(rel) {
                delete_file_and_fts_in_tx(&tx, file_id)?;
                vectors_dirty = true;
            }
        }
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        tx.execute("UPDATE folders SET last_indexed_at = ?1 WHERE id = ?2", params![now, folder_id])?;
        tx.commit()?;
        if vectors_dirty {
            self.invalidate_vector_cache();
        }
        self.folder_summary(folder_id)?.ok_or_else(|| RagError::FolderNotFound(folder_id.into())) }
    pub fn remove_folder(&mut self, folder_id: &str) -> Result<bool, RagError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO chunks_fts(
                 chunks_fts, rowid, relative_path, title, tags, wikilinks, content
             )
             SELECT 'delete', id, relative_path, COALESCE(title, ''), tags, wikilinks, content
             FROM chunks
             WHERE folder_id = ?1",
            params![folder_id],
        )?;
        tx.execute(
            "DELETE FROM chunk_vectors
             WHERE chunk_id IN (SELECT id FROM chunks WHERE folder_id = ?1)",
            params![folder_id],
        )?;
        tx.execute("DELETE FROM chunks WHERE folder_id = ?1", params![folder_id])?;
        tx.execute("DELETE FROM files WHERE folder_id = ?1", params![folder_id])?;
        let deleted = tx.execute("DELETE FROM folders WHERE id = ?1", params![folder_id])?;
        tx.commit()?;
        self.invalidate_vector_cache();
        Ok(deleted > 0)
    }
    pub fn index_size(&self) -> Result<RagIndexSize, RagError> { let file_count: i64 = self.conn.query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0))?;
        let chunk_count: i64 = self.conn.query_row("SELECT COUNT(*) FROM chunks", [], |r| r.get(0))?; let bytes = self.conn.path().filter(|p| !p.is_empty()).map_or(0, |path| {
            ["", "-wal", "-shm"].iter().filter_map(|s| fs::metadata(format!("{path}{s}")).ok()).map(|m| m.len()).sum() });
        Ok(RagIndexSize { file_count: file_count.max(0) as usize, chunk_count: chunk_count.max(0) as usize, bytes }) }
    pub fn clear(&mut self) -> Result<(), RagError> {
        let tx = self.conn.transaction()?;
        tx.execute("INSERT INTO chunks_fts(chunks_fts) VALUES ('delete-all')", [])?;
        tx.execute("DELETE FROM chunk_vectors", [])?;
        tx.execute("DELETE FROM chunks", [])?;
        tx.execute("DELETE FROM files", [])?;
        tx.execute("UPDATE folders SET last_indexed_at = ''", [])?;
        tx.commit()?;
        self.invalidate_vector_cache();
        self.conn.execute("VACUUM", [])?;
        self.conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(())
    }
    pub fn list_folders(&self) -> Result<Vec<RagFolderSummary>, RagError> {
        let mut stmt = self.conn.prepare(
            "SELECT f.id, f.path, f.name, f.last_indexed_at,
                    (SELECT COUNT(*) FROM files WHERE folder_id = f.id),
                    (SELECT COUNT(*) FROM chunks WHERE folder_id = f.id)
             FROM folders f
             ORDER BY f.name COLLATE NOCASE ASC, f.path ASC",
        )?;
        let mut summaries: Vec<RagFolderSummary> = stmt
            .query_map([], |r| {
                let file_count: i64 = r.get(4)?;
                let chunk_count: i64 = r.get(5)?;
                Ok(RagFolderSummary {
                    id: r.get(0)?,
                    path: r.get(1)?,
                    name: r.get(2)?,
                    file_count: file_count.max(0) as usize,
                    chunk_count: chunk_count.max(0) as usize,
                    tag_count: 0,
                    wikilink_count: 0,
                    last_indexed_at: r.get(3)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        if summaries.is_empty() {
            return Ok(summaries);
        }
        let idx_by_id: HashMap<&str, usize> = summaries
            .iter()
            .enumerate()
            .map(|(idx, summary)| (summary.id.as_str(), idx))
            .collect();
        let mut meta_sets: Vec<(HashSet<String>, HashSet<String>)> =
            (0..summaries.len()).map(|_| (HashSet::new(), HashSet::new())).collect();
        let mut meta_stmt = self.conn.prepare(
            "SELECT folder_id, tags_json, wikilinks_json
             FROM files
             WHERE tags_json != '[]' OR wikilinks_json != '[]'",
        )?;
        let mut rows = meta_stmt.query([])?;
        while let Some(row) = rows.next()? {
            let folder_id = row_str(row, 0)?;
            let Some(&idx) = idx_by_id.get(folder_id) else {
                continue;
            };
            let tags_json = row_str(row, 1)?;
            let links_json = row_str(row, 2)?;
            let (ref mut distinct_tags, ref mut distinct_links) = meta_sets[idx];
            if tags_json != "[]"
                && let Ok(tags) = serde_json::from_str::<Vec<String>>(tags_json)
            {
                distinct_tags.extend(tags.into_iter().map(|t| t.to_lowercase()));
            }
            if links_json != "[]"
                && let Ok(links) = serde_json::from_str::<Vec<String>>(links_json)
            {
                distinct_links.extend(links.into_iter().map(|l| l.to_lowercase()));
            }
        }
        for (summary, (tags, links)) in summaries.iter_mut().zip(meta_sets) {
            summary.tag_count = tags.len();
            summary.wikilink_count = links.len();
        }
        Ok(summaries)
    }
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<RagHit>, RagError> { self.scoped_search(None, query, limit) }
    pub fn scoped_search(&self, folder: Option<&str>, query: &str, limit: usize) -> Result<Vec<RagHit>, RagError> { let terms = extract_safe_query_terms(query);
        if limit == 0 || terms.is_empty() { return Ok(Vec::new()); } let fts_match = search_expression(&terms);
        let candidate_limit = (limit.saturating_mul(4)).max(24) as i64; let mut stmt = self.conn.prepare(
            "SELECT c.folder_id, c.relative_path, c.start_line, c.end_line, c.title,
                    f.tags_json, f.wikilinks_json, c.content, bm25(chunks_fts, 2.5, 2.0, 1.5, 1.5, 1.0) AS rank
             FROM chunks_fts JOIN chunks c ON c.id = chunks_fts.rowid JOIN files f ON f.id = c.file_id
             WHERE chunks_fts MATCH ?1 AND (?3 IS NULL OR c.folder_id = ?3)
             ORDER BY rank ASC LIMIT ?2",
        )?; let rows = stmt.query_map(params![fts_match, candidate_limit, folder], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)) })?; let mut hits = Vec::new(); for row in rows {
            let (folder_id, relative_path, start_line, end_line, title, tags_json, links_json, content, bm25_raw): (
                String, String, i64, i64, Option<String>, String, String, String, f64,) = row?; let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
            let wikilinks: Vec<String> = serde_json::from_str(&links_json).unwrap_or_default(); let mut score = (-bm25_raw).max(0.05);
            let lower_path = relative_path.to_lowercase();
            let lower_title = title.as_deref().map(str::to_lowercase);
            let lower_tags: Vec<_> = tags.iter().map(|tag| tag.to_lowercase()).collect();
            for term in &terms {
                if lower_path.contains(term) { score += 0.75; }
                if lower_title.as_deref().is_some_and(|t| t.contains(term)) { score += 0.6; }
                if lower_tags.iter().any(|t| t.contains(term)) { score += 0.5; }
            }
            let citation = document_citation(&relative_path, start_line as usize, end_line as usize);
            let snippet = if folder.is_some() { content } else { make_focused_snippet(&content, &terms, 720) };
            hits.push(RagHit { folder_id, relative_path, citation, snippet, score, title, tags, wikilinks }); }
        hits.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.relative_path.cmp(&b.relative_path))); hits.truncate(limit); Ok(hits)
    }
    fn invalidate_vector_cache(&mut self) {
        *self
            .vector_cache
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    fn db_data_version(&self) -> Result<i64, RagError> {
        self.conn
            .pragma_query_value(None, "data_version", |row| row.get(0))
            .map_err(RagError::from)
    }

    fn load_vector_slab(&self, dim: usize, db_data_version: i64) -> Result<VectorSlabCache, RagError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM chunk_vectors WHERE dim = ?1",
            params![dim as i64],
            |row| row.get(0),
        )?;
        let cap = count.max(0) as usize;
        let mut slab = VectorSlabCache::with_capacity(dim, db_data_version, cap);
        if cap == 0 {
            return Ok(slab);
        }
        let mut stmt = self.conn.prepare(
            "SELECT v.chunk_id, c.folder_id, v.scale, v.vec_i8
             FROM chunk_vectors v
             JOIN chunks c ON c.id = v.chunk_id
             WHERE v.dim = ?1",
        )?;
        let mut rows = stmt.query(params![dim as i64])?;
        while let Some(row) = rows.next()? {
            let chunk_id: i64 = row.get(0)?;
            let folder_id = row_str(row, 1)?;
            let scale = row.get::<_, f64>(2)? as f32;
            let raw = row_blob(row, 3)?;
            if raw.len() == dim {
                slab.push_raw(chunk_id, folder_id, scale, raw);
            }
        }
        Ok(slab)
    }

    fn search_vector_slab(
        &self,
        folder: Option<&str>,
        qvec: &[f32],
        cand_limit: usize,
    ) -> Result<BinaryHeap<TopVecCandidate>, RagError> {
        let version = self.db_data_version()?;
        let mut guard = self
            .vector_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let needs_reload = guard
            .as_ref()
            .is_none_or(|slab| slab.dim != qvec.len() || slab.db_data_version != version);
        if needs_reload {
            *guard = Some(self.load_vector_slab(qvec.len(), version)?);
        }
        Ok(guard
            .as_ref()
            .map_or_else(BinaryHeap::new, |slab| slab.search(folder, qvec, cand_limit)))
    }

    fn sync_cache_after_upsert(
        &mut self,
        chunk_id: i64,
        dim: usize,
        scale: f32,
        quantized: &[u8],
    ) -> Result<(), RagError> {
        let cache_slot = self
            .vector_cache
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (cached_ver, cached_dim, has_chunk) = match cache_slot.as_ref() {
            Some(slab) => (
                slab.db_data_version,
                slab.dim,
                slab.chunk_slots.contains_key(&chunk_id),
            ),
            None => return Ok(()),
        };
        let version: i64 = self
            .conn
            .pragma_query_value(None, "data_version", |row| row.get(0))?;
        if cached_ver != version {
            *cache_slot = None;
            return Ok(());
        }
        if cached_dim != dim {
            if has_chunk {
                *cache_slot = None;
            }
            return Ok(());
        }
        if let Some(slab) = cache_slot.as_mut()
            && slab.update_existing(chunk_id, scale, quantized)
        {
            return Ok(());
        }
        let folder_id: Option<String> = self
            .conn
            .query_row(
                "SELECT folder_id FROM chunks WHERE id = ?1",
                params![chunk_id],
                |row| row.get(0),
            )
            .optional()?;
        match folder_id {
            Some(fid) => {
                if let Some(slab) = cache_slot.as_mut() {
                    slab.push_raw(chunk_id, &fid, scale, quantized);
                }
            }
            None => *cache_slot = None,
        }
        Ok(())
    }

    pub fn upsert_chunk_embedding(&mut self, chunk_id: i64, embedding: &[f32]) -> Result<(), RagError> {
        if embedding.is_empty() {
            return Ok(());
        }
        let (scale, quantized) = quantize_f32_to_i8(embedding);
        self.conn.execute(
            "INSERT INTO chunk_vectors(chunk_id, dim, scale, vec_i8) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(chunk_id) DO UPDATE SET dim = excluded.dim, scale = excluded.scale, vec_i8 = excluded.vec_i8",
            params![chunk_id, embedding.len() as i64, f64::from(scale), quantized],
        )?;
        self.sync_cache_after_upsert(chunk_id, embedding.len(), scale, &quantized)?;
        Ok(())
    }
    pub fn chunks_missing_embeddings(&self, limit: usize) -> Result<Vec<(i64, String)>, RagError> {
        let mut stmt = self.conn.prepare("SELECT c.id, c.content FROM chunks c LEFT JOIN chunk_vectors v ON v.chunk_id = c.id WHERE v.chunk_id IS NULL ORDER BY c.id ASC LIMIT ?1")?;
        stmt.query_map(params![limit as i64], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<Vec<_>, _>>().map_err(RagError::from) }
    pub fn hybrid_search(
        &self,
        folder: Option<&str>,
        query: &str,
        query_embedding: Option<&[f32]>,
        limit: usize,
    ) -> Result<Vec<RagHit>, RagError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let Some(qvec) = query_embedding.filter(|v| !v.is_empty()) else {
            return self.scoped_search(folder, query, limit);
        };
        let (terms, cand) = (
            extract_safe_query_terms(query),
            (limit.saturating_mul(6)).max(32) as i64,
        );
        let top_vecs = self.search_vector_slab(folder, qvec, cand as usize)?;
        if top_vecs.is_empty() {
            return self.scoped_search(folder, query, limit);
        }
        let mut bm25_ranks = HashMap::new();
        if !terms.is_empty() {
            let fts = search_expression(&terms);
            let mut stmt = self.conn.prepare(
                "SELECT c.id FROM chunks_fts JOIN chunks c ON c.id = chunks_fts.rowid \
                 WHERE chunks_fts MATCH ?1 AND (?3 IS NULL OR c.folder_id = ?3) \
                 ORDER BY bm25(chunks_fts, 2.5, 2.0, 1.5, 1.5, 1.0) ASC LIMIT ?2",
            )?;
            for (rank, id) in stmt
                .query_map(params![fts, cand, folder], |r| r.get::<_, i64>(0))?
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .enumerate()
            {
                bm25_ranks.insert(id, rank + 1);
            }
        }
        let vec_ranks: HashMap<i64, usize> = top_vecs
            .into_sorted_vec()
            .into_iter()
            .enumerate()
            .map(|(r, c)| (c.chunk_id, r + 1))
            .collect();
        let all_ids: HashSet<i64> = bm25_ranks.keys().chain(vec_ranks.keys()).copied().collect();
        let mut fused: Vec<(i64, f64)> = all_ids
            .into_iter()
            .map(|id| {
                let bm25_rrf = bm25_ranks.get(&id).map_or(0.0, |&r| 1.0 / (60.0 + r as f64));
                let vec_rrf = vec_ranks.get(&id).map_or(0.0, |&r| 1.0 / (60.0 + r as f64));
                (id, bm25_rrf + vec_rrf)
            })
            .collect();
        fused.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        fused.truncate(limit);
        let mut stmt = self.conn.prepare(
            "SELECT c.folder_id, c.relative_path, c.start_line, c.end_line, c.title, \
                    f.tags_json, f.wikilinks_json, c.content \
             FROM chunks c JOIN files f ON f.id = c.file_id WHERE c.id = ?1",
        )?;
        let mut hits = Vec::with_capacity(fused.len());
        for (cid, score) in fused {
            if let Some(h) = stmt
                .query_row(params![cid], |r| {
                    let (rel, sl, el, content): (String, i64, i64, String) =
                        (r.get(1)?, r.get(2)?, r.get(3)?, r.get(7)?);
                    let citation = document_citation(&rel, sl as usize, el as usize);
                    let snippet = if folder.is_some() {
                        content
                    } else {
                        make_focused_snippet(&content, &terms, 720)
                    };
                    Ok(RagHit {
                        folder_id: r.get(0)?,
                        relative_path: rel,
                        citation,
                        snippet,
                        score,
                        title: r.get(4)?,
                        tags: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(),
                        wikilinks: serde_json::from_str(&r.get::<_, String>(6)?)
                            .unwrap_or_default(),
                    })
                })
                .optional()?
            {
                hits.push(h);
            }
        }
        Ok(hits)
    }
    pub fn format_context_block(hits: &[RagHit], max_chars: usize) -> String { if hits.is_empty() || max_chars == 0 { return String::new(); }
        let mut out = String::from("Local Workspace Context (cited snippets):\n"); for hit in hits {
            let mut block = format!("\n--- {} ({}) ---\n", hit.relative_path, hit.citation); if let Some(ref title) = hit.title { block.push_str(&format!("Title: {title}\n")); }
            if !hit.tags.is_empty() { block.push_str(&format!("Tags: {}\n", hit.tags.join(", "))); } block.push_str(hit.snippet.trim()); block.push('\n');
            if out.chars().count() + block.chars().count() > max_chars { let rem = max_chars.saturating_sub(out.chars().count());
                if rem > 32 { out.extend(block.chars().take(rem.saturating_sub(3))); out.push_str("..."); } break; } out.push_str(&block); } out }
    pub fn library_documents(&self, folder: &str) -> Result<Vec<LibraryDocument>, RagError> { let mut stmt = self.conn.prepare(
            "SELECT f.relative_path, c.start_line, c.end_line, c.content FROM files f LEFT JOIN chunks c ON c.file_id = f.id WHERE f.folder_id = ?1 ORDER BY f.relative_path, c.id",
        )?; let mut rows = stmt.query([folder])?; let mut docs: Vec<LibraryDocument> = Vec::new(); while let Some(row) = rows.next()? { let path: String = row.get(0)?;
            if docs.last().is_none_or(|d| d.relative_path != path) { docs.push(LibraryDocument { relative_path: path.clone(), passages: Vec::new() }); }
            if let Some(text) = row.get::<_, Option<String>>(3)? { let citation = document_citation(&path, row.get(1)?, row.get(2)?);
                docs.last_mut().unwrap().passages.push(LibraryPassage { citation, text }); } } Ok(docs) }
    pub fn library_documents_limited(
        &self,
        folder_id: &str,
        max_passages: usize,
    ) -> Result<Vec<LibraryDocument>, RagError> {
        if max_passages == 0 {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT f.relative_path, c.start_line, c.end_line, c.content
             FROM files f
             INNER JOIN chunks c ON c.file_id = f.id
             WHERE f.folder_id = ?1
             ORDER BY f.relative_path, c.id
             LIMIT ?2",
        )?;
        let mut rows = stmt.query(params![folder_id, max_passages.min(i64::MAX as usize) as i64])?;
        let mut docs: Vec<LibraryDocument> = Vec::new();
        while let Some(row) = rows.next()? {
            let path: String = row.get(0)?;
            if docs.last().is_none_or(|d| d.relative_path != path) {
                docs.push(LibraryDocument {
                    relative_path: path.clone(),
                    passages: Vec::new(),
                });
            }
            let citation = document_citation(&path, row.get(1)?, row.get(2)?);
            let text: String = row.get(3)?;
            docs.last_mut()
                .unwrap()
                .passages
                .push(LibraryPassage { citation, text });
        }
        Ok(docs)
    }
    pub fn folder_summary(&self, folder_id: &str) -> Result<Option<RagFolderSummary>, RagError> { let Some((path, name, last_indexed_at)): Option<(String, String, String)> = self
            .conn.query_row("SELECT path, name, last_indexed_at FROM folders WHERE id = ?1", params![folder_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?
        else { return Ok(None); }; let file_count: i64 = self.conn.query_row("SELECT COUNT(*) FROM files WHERE folder_id = ?1", params![folder_id], |r| r.get(0))?;
        let chunk_count: i64 = self.conn.query_row("SELECT COUNT(*) FROM chunks WHERE folder_id = ?1", params![folder_id], |r| r.get(0))?;
        let (mut distinct_tags, mut distinct_links) = (BTreeSet::new(), BTreeSet::new());
        let mut stmt = self.conn.prepare(
            "SELECT tags_json, wikilinks_json FROM files
             WHERE folder_id = ?1 AND (tags_json != '[]' OR wikilinks_json != '[]')",
        )?;
        for row in stmt.query_map(params![folder_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? { let (tags_json, links_json) = row?;
            if let Ok(tags) = serde_json::from_str::<Vec<String>>(&tags_json) { distinct_tags.extend(tags.into_iter().map(|t| t.to_lowercase())); }
            if let Ok(links) = serde_json::from_str::<Vec<String>>(&links_json) { distinct_links.extend(links.into_iter().map(|l| l.to_lowercase())); } } Ok(Some(RagFolderSummary {
            id: folder_id.into(), path, name, file_count: file_count.max(0) as usize, chunk_count: chunk_count.max(0) as usize, tag_count: distinct_tags.len(),
            wikilink_count: distinct_links.len(), last_indexed_at, })) } }
fn delete_file_and_fts_in_tx(tx: &rusqlite::Transaction<'_>, file_id: i64) -> Result<(), RagError> { let old_chunks: Vec<(i64, String, String, String, String, String)> = {
        let mut stmt = tx.prepare_cached("SELECT id, relative_path, COALESCE(title, ''), tags, wikilinks, content FROM chunks WHERE file_id = ?1")?;
        let mapped = stmt.query_map(params![file_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?; mapped.collect::<Result<_, _>>()? }; {
        let mut del_fts = tx.prepare_cached(DELETE_SEARCH_ROW)?;
        for (id, rel, title, tags, links, content) in old_chunks {
            index_search_row(&mut del_fts, id, [&rel, &title, &tags, &links, &content])?;
        }
    }
    tx.execute("DELETE FROM chunk_vectors WHERE chunk_id IN (SELECT id FROM chunks WHERE file_id = ?1)", params![file_id])?;
    tx.execute("DELETE FROM chunks WHERE file_id = ?1", params![file_id])?; tx.execute("DELETE FROM files WHERE id = ?1", params![file_id])?; Ok(()) }
#[derive(Clone, Copy)]
struct TopVecCandidate {
    chunk_id: i64,
    score: f64,
}
impl PartialEq for TopVecCandidate {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == std::cmp::Ordering::Equal
    }
}
impl Eq for TopVecCandidate {}
impl PartialOrd for TopVecCandidate {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for TopVecCandidate {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other
            .score
            .total_cmp(&self.score)
            .then_with(|| self.chunk_id.cmp(&other.chunk_id))
    }
}
fn row_str<'a>(row: &'a rusqlite::Row<'_>, idx: usize) -> rusqlite::Result<&'a str> {
    let val = row.get_ref(idx)?;
    val.as_str().map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(idx, val.data_type(), Box::new(e))
    })
}
fn row_blob<'a>(row: &'a rusqlite::Row<'_>, idx: usize) -> rusqlite::Result<&'a [u8]> {
    let val = row.get_ref(idx)?;
    val.as_blob().map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(idx, val.data_type(), Box::new(e))
    })
}
#[derive(Debug, Serialize)] #[serde(rename_all = "camelCase")] pub struct LibraryDocument { pub relative_path: String, pub passages: Vec<LibraryPassage> }
#[derive(Debug, Serialize)] pub struct LibraryPassage { pub citation: String, pub text: String }
fn document_citation(path: &str, start: usize, end: usize) -> String { if path.to_ascii_lowercase().ends_with(".pdf") { format!("p. {start}") } else {
        let (s, e) = (start.max(1), end.max(1)); if s >= e { format!("L{s}") } else { format!("L{s}-L{e}") } } }
pub(crate) fn open_approved_folder(path: &Path) -> Result<Dir, RagError> { let invalid = || RagError::FolderChanged;
    let root = path.ancestors().last().filter(|r| r.is_absolute()).ok_or_else(invalid)?;
    let mut handle = Dir::open_ambient_dir(root, cap_std::ambient_authority())?.into_std_file(); for component in path.strip_prefix(root).map_err(|_| invalid())?.components() {
        let Component::Normal(name) = component else { return Err(invalid()) }; handle = cap_primitives::fs::open_dir_nofollow(&handle, Path::new(name)).map_err(|_| invalid())?;
        #[cfg(windows)] if std::os::windows::fs::MetadataExt::file_attributes(&handle.metadata()?) & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT != 0
        { return Err(invalid()); } } Ok(Dir::from_std_file(handle)) }
pub fn read_source(directory: &Dir, path: &str) -> std::io::Result<Vec<u8>> { let file = directory.open(path)?; let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES { return Err(std::io::Error::other("Source is unavailable or exceeds the indexing size limit.")); }
    let mut bytes = Vec::new(); file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != metadata.len() { return Err(std::io::Error::other("Source changed.")); }
    if !path.to_ascii_lowercase().ends_with(".pdf") && (bytes.contains(&0) || std::str::from_utf8(&bytes).is_err()) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "This source is not a text document.")); } Ok(bytes) }
fn document_chunks(path: &Path, bytes: &[u8]) -> (MarkdownNoteMetadata, Vec<(usize, usize, String)>) {
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase(); if ext == "pdf" { let mut chunks = Vec::new();
        if let Ok(doc) = crate::attachments::safe_load_pdf(bytes) { for (page, _) in doc.get_pages().into_iter().take(200) {
            if chunks.len() >= MAX_CHUNKS_PER_FILE { break; }
            if let Ok(text) = doc.extract_text(&[page]) {
                let chars: Vec<char> = text.trim().chars().collect();
                for passage in chars.chunks(1600) {
                    if chunks.len() >= MAX_CHUNKS_PER_FILE { break; }
                    chunks.push((page as usize, page as usize, passage.iter().collect()));
                }
            }
        } }
        return (MarkdownNoteMetadata::default(), chunks); } let text = std::str::from_utf8(bytes).ok().filter(|s| !s.contains('\0')).unwrap_or("");
    let meta = if matches!(ext.as_str(), "markdown" | "md") { MarkdownNoteMetadata::parse(text) } else { MarkdownNoteMetadata::default() }; (meta, chunk_text_lines(text)) }
pub fn verify_passage(root: &Path, path: &str, citation: &str, text: &str) -> Result<bool, RagError> { if !is_allowed_rag_file(Path::new(path)) { return Ok(false); }
    let dir = open_approved_folder(root)?; let bytes = read_source(&dir, path)?; let (_, chunks) = document_chunks(Path::new(path), &bytes);
    Ok(chunks.into_iter().any(|(s, e, content)| content == text && document_citation(path, s, e) == citation)) }
fn walk_safe_files(root: &Dir) -> Vec<(String, i64, i64)> { let (mut results, mut stack, mut visited) = (Vec::new(), vec![(PathBuf::from("."), 0usize)], 0usize); 'walk: while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = root.read_dir(&dir) else { continue }; for entry in entries.flatten() { visited += 1; if visited > MAX_WALK_ENTRIES || results.len() >= MAX_FILES_PER_FOLDER { break 'walk; }
            let path = dir.join(entry.file_name()); let Ok(meta) = root.symlink_metadata(&path) else { continue };
            #[cfg(windows)] if cap_std::fs::MetadataExt::file_attributes(&meta) & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT != 0 { continue; }
            if meta.file_type().is_symlink() { continue; }
            if meta.is_dir() { if depth < MAX_WALK_DEPTH && path.file_name().and_then(|n| n.to_str()).is_some_and(|n| !is_excluded_dir_name(n)) { stack.push((path, depth + 1)); } continue; } let size = meta.len();
            if !meta.is_file() || !is_allowed_rag_file(&path) || size == 0 || size > MAX_FILE_BYTES { continue; } let mtime = meta.modified().ok()
                .and_then(|t| t.into_std().duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos().min(i64::MAX as u128) as i64);
            let rel = path.strip_prefix(".").unwrap_or(&path).to_string_lossy().replace('\\', "/"); results.push((rel, mtime, size as i64)); } }
    results.sort_by(|a, b| a.0.cmp(&b.0)); results }
fn chunk_text_lines(text: &str) -> Vec<(usize, usize, String)> { let lines: Vec<&str> = text.lines().collect(); let (mut chunks, mut idx) = (Vec::new(), 0usize);
    let step = CHUNK_LINES.saturating_sub(CHUNK_OVERLAP_LINES).max(1); while idx < lines.len() && chunks.len() < MAX_CHUNKS_PER_FILE {
        let end = (idx + CHUNK_LINES).min(lines.len()); let slice = lines[idx..end].join("\n"); let trimmed = slice.trim();
        if !trimmed.is_empty() { chunks.push((idx + 1, end, trimmed.to_string())); }
        if end >= lines.len() { break; } idx += step; } chunks }
pub fn quantize_f32_to_i8(vec: &[f32]) -> (f32, Vec<u8>) { let max_abs = vec.iter().fold(0.0f32, |m, &v| m.max(v.abs()));
    if max_abs <= f32::EPSILON { return (1.0, vec![0u8; vec.len()]); } let scale = max_abs / 127.0;
    let bytes = vec.iter().map(|&v| ((v / scale).round().clamp(-127.0, 127.0) as i8) as u8).collect(); (scale, bytes) }
struct VectorSlabCache {
    dim: usize,
    db_data_version: i64,
    folder_ids: HashMap<String, u32>,
    chunk_ids: Vec<i64>,
    chunk_folder_idxs: Vec<u32>,
    scales: Vec<f32>,
    norms: Vec<f32>,
    chunk_slots: HashMap<i64, usize>,
    vectors: Vec<i8>,
}

impl VectorSlabCache {
    fn with_capacity(dim: usize, db_data_version: i64, cap: usize) -> Self {
        Self {
            dim,
            db_data_version,
            folder_ids: HashMap::new(),
            chunk_ids: Vec::with_capacity(cap),
            chunk_folder_idxs: Vec::with_capacity(cap),
            scales: Vec::with_capacity(cap),
            norms: Vec::with_capacity(cap),
            chunk_slots: HashMap::with_capacity(cap),
            vectors: Vec::with_capacity(cap.checked_mul(dim).unwrap_or(0)),
        }
    }

    fn intern_folder(&mut self, folder_id: &str) -> u32 {
        if let Some(&idx) = self.folder_ids.get(folder_id) {
            return idx;
        }
        let next = self.folder_ids.len() as u32;
        self.folder_ids.insert(folder_id.to_owned(), next);
        next
    }

    fn push_raw(&mut self, chunk_id: i64, folder_id: &str, scale: f32, raw: &[u8]) {
        if raw.len() != self.dim {
            return;
        }
        let folder_idx = self.intern_folder(folder_id);
        let start = self.vectors.len();
        self.vectors.extend(raw.iter().map(|&b| b as i8));
        let raw_norm = raw_norm_i8(&self.vectors[start..start + self.dim]);
        let slot = self.chunk_ids.len();
        self.chunk_ids.push(chunk_id);
        self.chunk_folder_idxs.push(folder_idx);
        self.scales.push(scale);
        self.norms.push(raw_norm);
        self.chunk_slots.insert(chunk_id, slot);
    }

    fn update_existing(&mut self, chunk_id: i64, scale: f32, raw: &[u8]) -> bool {
        let Some(&slot) = self.chunk_slots.get(&chunk_id) else {
            return false;
        };
        if raw.len() != self.dim {
            return false;
        }
        let start = slot * self.dim;
        let slice = &mut self.vectors[start..start + self.dim];
        for (dst, &b) in slice.iter_mut().zip(raw) {
            *dst = b as i8;
        }
        self.scales[slot] = scale;
        self.norms[slot] = raw_norm_i8(slice);
        true
    }

    fn search(
        &self,
        folder: Option<&str>,
        qvec: &[f32],
        cand_limit: usize,
    ) -> BinaryHeap<TopVecCandidate> {
        let mut top_vecs = BinaryHeap::with_capacity(cand_limit.min(256));
        if self.chunk_ids.is_empty() || self.dim == 0 || self.dim != qvec.len() || cand_limit == 0 {
            return top_vecs;
        }
        let target_folder = match folder {
            Some(fid) => {
                let Some(&idx) = self.folder_ids.get(fid) else {
                    return top_vecs;
                };
                Some(idx)
            }
            None => None,
        };
        let q_norm = l2_norm_f32(qvec);
        if !q_norm.is_finite() || q_norm <= f64::EPSILON {
            return top_vecs;
        }
        let inv_q = 1.0 / q_norm;
        let q_unit: Vec<f32> = qvec.iter().map(|&q| (f64::from(q) * inv_q) as f32).collect();
        let meta_iter = self
            .chunk_ids
            .iter()
            .zip(self.chunk_folder_idxs.iter())
            .zip(self.scales.iter().zip(self.norms.iter()));
        for (vec_slice, ((&chunk_id, &folder_idx), (&scale, &raw_norm))) in
            self.vectors.chunks_exact(self.dim).zip(meta_iter)
        {
            if target_folder.is_some_and(|want| folder_idx != want) {
                continue;
            }
            let (scale_f64, raw_norm_f64) = (f64::from(scale), f64::from(raw_norm));
            let denom = q_norm * raw_norm_f64 * scale_f64;
            if scale_f64 <= 0.0 || raw_norm_f64 <= 0.0 || !denom.is_finite() || denom <= f64::EPSILON {
                continue;
            }
            let score = dot_f32_i8(&q_unit, vec_slice) / raw_norm_f64;
            if score > 0.05 {
                push_top_candidate(&mut top_vecs, cand_limit, TopVecCandidate { chunk_id, score });
            }
        }
        top_vecs
    }
}

#[inline]
fn push_top_candidate(
    heap: &mut BinaryHeap<TopVecCandidate>,
    cand_limit: usize,
    candidate: TopVecCandidate,
) {
    if heap.len() < cand_limit {
        heap.push(candidate);
    } else if let Some(mut worst) = heap.peek_mut()
        && candidate < *worst
    {
        *worst = candidate;
    }
}

#[inline]
fn dot_f32_i8(query: &[f32], stored: &[i8]) -> f64 {
    let mut acc = [0.0f32; 16];
    let (q_chunks, q_rem) = query.as_chunks::<16>();
    let (s_chunks, s_rem) = stored.as_chunks::<16>();
    for (qc, sc) in q_chunks.iter().zip(s_chunks.iter()) {
        for ((a, &q), &s) in acc.iter_mut().zip(qc).zip(sc) {
            *a += q * f32::from(s);
        }
    }
    let mut sum: f64 = acc.into_iter().map(f64::from).sum();
    for (&q, &s) in q_rem.iter().zip(s_rem.iter()) {
        sum += f64::from(q) * f64::from(s);
    }
    sum
}

#[inline]
fn raw_norm_i8(stored: &[i8]) -> f32 {
    let mut acc = [0i64; 8];
    let (chunks, rem) = stored.as_chunks::<8>();
    for chunk in chunks {
        for (a, &b) in acc.iter_mut().zip(chunk) {
            let v = i64::from(b);
            *a += v * v;
        }
    }
    let mut sum: i64 = acc.into_iter().sum();
    for &b in rem {
        let v = i64::from(b);
        sum += v * v;
    }
    (sum as f64).sqrt() as f32
}

#[inline]
fn l2_norm_f32(query: &[f32]) -> f64 {
    let mut acc = [0.0f64; 8];
    let (chunks, rem) = query.as_chunks::<8>();
    for chunk in chunks {
        for (a, &q) in acc.iter_mut().zip(chunk) {
            let qf = f64::from(q);
            *a += qf * qf;
        }
    }
    let mut sum: f64 = acc.into_iter().sum();
    for &q in rem {
        let qf = f64::from(q);
        sum += qf * qf;
    }
    sum.sqrt()
}

pub fn cosine_similarity_i8(query: &[f32], scale: f32, stored: &[u8]) -> f64 {
    if query.len() != stored.len() || query.is_empty() || scale <= 0.0 || !scale.is_finite() {
        return 0.0;
    }
    let (mut dot_acc, mut qn_acc, mut vn_acc) = ([0.0f64; 8], [0.0f64; 8], [0i64; 8]);
    let (q_chunks, q_rem) = query.as_chunks::<8>();
    let (s_chunks, s_rem) = stored.as_chunks::<8>();
    for (qc, sc) in q_chunks.iter().zip(s_chunks.iter()) {
        for (((d, qn), vn), (&q, &b)) in dot_acc
            .iter_mut()
            .zip(qn_acc.iter_mut())
            .zip(vn_acc.iter_mut())
            .zip(qc.iter().zip(sc.iter()))
        {
            let qf = f64::from(q);
            let bi = b as i8;
            let bv = i64::from(bi);
            *d += qf * f64::from(bi);
            *qn += qf * qf;
            *vn += bv * bv;
        }
    }
    let mut dot: f64 = dot_acc.into_iter().sum();
    let mut qn: f64 = qn_acc.into_iter().sum();
    let mut vn: i64 = vn_acc.into_iter().sum();
    for (&q, &b) in q_rem.iter().zip(s_rem.iter()) {
        let qf = f64::from(q);
        let bi = b as i8;
        let bv = i64::from(bi);
        dot += qf * f64::from(bi);
        qn += qf * qf;
        vn += bv * bv;
    }
    let scale_f64 = f64::from(scale);
    let denom = qn.sqrt() * ((vn as f64).sqrt() * scale_f64);
    if !denom.is_finite() || denom <= f64::EPSILON {
        0.0
    } else {
        (dot * scale_f64) / denom
    }
}
const INSERT_SEARCH_ROW: &str =
    "INSERT INTO chunks_fts(rowid, relative_path, title, tags, wikilinks, content) VALUES (?1, ?2, ?3, ?4, ?5, ?6)";
const DELETE_SEARCH_ROW: &str =
    "INSERT INTO chunks_fts(chunks_fts, rowid, relative_path, title, tags, wikilinks, content)
     VALUES ('delete', ?1, ?2, ?3, ?4, ?5, ?6)";

fn unspaced_letter(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3005..=0x3007
            | 0x3041..=0x3096
            | 0x309d..=0x309f
            | 0x30a1..=0x30fa
            | 0x30fc..=0x30ff
            | 0x31f0..=0x31ff
            | 0xff66..=0xff9f
            | 0x3400..=0x4dbf
            | 0x4e00..=0x9fff
            | 0xf900..=0xfaff
            | 0x20000..=0x2fa1f
            | 0x30000..=0x3347f
    )
}

// Keep words intact outside Han and kana. A quoted query matches adjacent tokens in order.
fn search_tokens(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains(unspaced_letter) {
        return text.into();
    }
    use unicode_normalization::UnicodeNormalization;
    let mut indexed = String::with_capacity(text.len());
    let mut previous: Option<bool> = None;
    let mut separated = false;
    for ch in text.nfc() {
        if !ch.is_alphanumeric() && !unspaced_letter(ch) {
            separated = true;
            indexed.push(ch);
            continue;
        }
        let single = unspaced_letter(ch);
        if let Some(was_single) = previous
            && (was_single || single)
        {
            // unicode61 keeps private-use tokens. Preserve boundaries so 合、同 and
            // 30、日 do not match contiguous 合同 and 30日.
            indexed.push_str(if separated { " \u{e000} " } else { " " });
        }
        indexed.push(ch);
        previous = Some(single);
        separated = false;
    }
    indexed.into()
}

fn index_search_row(stmt: &mut rusqlite::Statement<'_>, id: i64, fields: [&str; 5]) -> rusqlite::Result<usize> {
    let [path, title, tags, links, content] = fields.map(search_tokens);
    stmt.execute(params![id, path, title, tags, links, content])
}

const SCRIPT_TOKENS: i32 = 1;

/// Read-only callers can see an older library before its first writable open.
pub fn read_only_search_expression(db: &Connection, query: &str) -> rusqlite::Result<String> {
    let version: i32 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let terms = extract_safe_query_terms(query);
    if version < SCRIPT_TOKENS {
        return Ok(terms.iter().map(|term| format!("\"{term}\"")).collect::<Vec<_>>().join(" OR "));
    }
    Ok(search_expression(&terms))
}

fn search_expression(terms: &[String]) -> String {
    terms.iter().map(|term| format!("\"{}\"", search_tokens(term))).collect::<Vec<_>>().join(" OR ")
}

pub fn extract_safe_query_terms(query: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    query
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || matches!(c, '\u{3099}' | '\u{309a}')))
        .filter(|t| t.starts_with(unspaced_letter) || t.chars().filter(|c| c.is_alphanumeric()).nth(1).is_some())
        .map(str::to_lowercase)
        .filter(|t| !matches!(t.as_str(), "and" | "or" | "not" | "near") && seen.insert(t.clone()))
        .take(16)
        .collect()
}

fn make_focused_snippet(content: &str, terms: &[String], max_chars: usize) -> String { let chars: Vec<char> = content.chars().collect();
    if chars.len() <= max_chars { return content.to_string(); } let lower = content.to_lowercase();
    let first_byte = terms.iter().filter_map(|t| lower.find(t)).min().unwrap_or(0); let (mut acc, mut match_char) = (0usize, 0usize);
    for (idx, ch) in chars.iter().enumerate() { if acc >= first_byte { match_char = idx; break; } acc += ch.to_lowercase().map(char::len_utf8).sum::<usize>(); match_char = idx + 1; }
    let start = match_char.saturating_sub(max_chars / 4).min(chars.len()); let end = (start + max_chars).min(chars.len());
    let mut out = String::new(); if start > 0 { out.push_str("..."); } out.extend(&chars[start..end]); if end < chars.len() { out.push_str("..."); } out }
fn match_watched_folder<'a>(path: &Path, folders: &'a [(String, PathBuf)]) -> Option<&'a str> {
    for (id, root) in folders {
        if let Ok(rel) = path.strip_prefix(root) {
            if rel.components().any(|c| c.as_os_str().to_str().is_some_and(is_excluded_dir_name)) {
                continue;
            }
            return Some(id.as_str());
        }
    }
    None
}
pub struct RagWatcher { watcher: RecommendedWatcher, watched: Arc<Mutex<HashMap<String, PathBuf>>> }
impl RagWatcher {
    pub fn new<F: Fn(String, PathBuf) + Send + Sync + 'static>(on_change: F) -> Result<Self, RagError> {
        let watched: Arc<Mutex<HashMap<String, PathBuf>>> = Arc::new(Mutex::new(HashMap::new()));
        let watched_cb = Arc::clone(&watched);
        let callback = Arc::new(on_change);
        let watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            let Ok(event) = res else { return };
            if event.kind.is_access() { return; }
            let Ok(guard) = watched_cb.lock() else { return };
            let folders: Vec<(String, PathBuf)> = guard.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            drop(guard);
            for path in event.paths {
                if let Some(id) = match_watched_folder(&path, &folders) {
                    callback(id.to_string(), path);
                }
            }
        }).map_err(|e| RagError::Watch(e.to_string()))?;
        Ok(Self { watcher, watched })
    }
    pub fn watch_folder(&mut self, folder_id: impl Into<String>, path: &Path) -> Result<(), RagError> {
        let canonical = fs::canonicalize(path).map_err(|_| RagError::InvalidFolder(path.display().to_string()))?;
        if !canonical.is_dir() { return Err(RagError::InvalidFolder(canonical.display().to_string())); }
        let id = folder_id.into();
        let (prev_to_unwatch, already_watched_path) = {
            let guard = self.watched.lock().unwrap_or_else(|e| e.into_inner());
            let prev = guard.get(&id).cloned().filter(|p| p != &canonical);
            let already = guard.values().any(|p| p == &canonical);
            (prev, already)
        };
        if !already_watched_path {
            self.watcher.watch(&canonical, RecursiveMode::Recursive).map_err(|e| RagError::Watch(e.to_string()))?;
        }
        let unwatch_old = {
            let mut guard = self.watched.lock().unwrap_or_else(|e| e.into_inner());
            guard.insert(id, canonical);
            prev_to_unwatch.filter(|old| !guard.values().any(|p| p == old))
        };
        if let Some(old) = unwatch_old {
            let _ = self.watcher.unwatch(&old);
        }
        Ok(())
    }
    pub fn unwatch_folder(&mut self, folder_id: &str) {
        let unwatch_path = {
            let mut guard = self.watched.lock().unwrap_or_else(|e| e.into_inner());
            guard.remove(folder_id).filter(|old| !guard.values().any(|p| p == old))
        };
        if let Some(path) = unwatch_path { let _ = self.watcher.unwatch(&path); }
    }
    pub fn is_watching(&self, folder_id: &str) -> bool { self.watched.lock().ok().is_some_and(|g| g.contains_key(folder_id)) } }
#[cfg(test)]
mod tests { use super::*;
    #[test]
    fn parses_obsidian_frontmatter_inline_tags_and_wikilinks_skipping_code_fences() {
        let md = "---\ntitle: \"Zero-Knowledge Architecture\"\ntags: [crypto, #privacy]\naliases:\n  - ZK Spec\n  - \"Privacy Design\"\n---\n\n\
            See [[Threat Model#Network|our threat model]] and [[Payments]].\n\
            Discussed under #security/local-first and (#audit-2026).\n\n\
            ```markdown\n[[IgnoredLink]] #ignored_tag\n```\n\n\
            ~~~\n[[AlsoIgnored]] #also_ignored\n~~~\n\n\
            Final note linking [[Threat Model]] again with #privacy.\n";
        let meta = MarkdownNoteMetadata::parse(md); assert_eq!(meta.title.as_deref(), Some("Zero-Knowledge Architecture"));
        assert_eq!(meta.tags, vec!["crypto", "privacy", "security/local-first", "audit-2026"]); assert_eq!(meta.aliases, vec!["ZK Spec", "Privacy Design"]);
        assert_eq!(meta.wikilinks, vec!["Threat Model", "Payments"]); }
    #[test]
    fn indexes_searches_cites_and_excludes_secrets_and_build_dirs() { let dir = tempfile::tempdir().unwrap(); let root = dir.path();
        let long_rs: String = (1..=65).map(|i| format!("// line {i}: loopback_firewall_marker_{i}\n")).collect(); let fixtures: &[(&str, &[u8])] = &[
            ("architecture.md", b"---\ntitle: Cloak Gateway\ntags: [gateway, firewall]\n---\n\nCloak Incognito enforces loopback isolation and links [[SpendGuard]].\nSee #local-only mode for zero cloud egress.\n"),
            ("firewall.rs", long_rs.as_bytes()), (".env", b"SECRET_KEY=AKIAIOSFODNN7EXAMPLE\n"), ("prod.env.local", b"API_KEY=supersecretvalue12345\n"),
            ("wallet.pem", b"-----BEGIN PRIVATE KEY-----\nabc\n"), ("id_ed25519", b"openssh-private-key-material\n"),
            ("backup.cloakvault", b"{\"format\":\"regents-cloak-wallet-vault\"}"), ("credentials.json", b"{\"client_secret\":\"xyz\"}"),
            ("binary.txt", b"\x00\x01\x02not-utf8-binary"), ("node_modules/pkg/index.js", b"const ignored_nm = 1;"), (".git/config", b"ignored_git_config"),
            ("target/out.rs", b"ignored_target_code"),]; for (rel, data) in fixtures { let p = root.join(rel);
            if let Some(parent) = p.parent() { fs::create_dir_all(parent).unwrap(); } fs::write(p, data).unwrap(); } let mut index = LocalFolderRagIndex::in_memory().unwrap();
        let summary = index.add_and_index_folder(root).unwrap(); assert_eq!((summary.file_count, summary.tag_count, summary.wikilink_count), (2, 3, 1));
        assert!(summary.chunk_count >= 3); let hits = index.search("loopback isolation SpendGuard", 5).unwrap();
        assert!(!hits.is_empty() && hits[0].relative_path == "architecture.md" && hits[0].citation.starts_with("L1")); assert_eq!(hits[0].title.as_deref(), Some("Cloak Gateway"));
        assert!(hits[0].wikilinks.contains(&"SpendGuard".to_string())); let line_hits = index.search("loopback_firewall_marker_60", 5).unwrap();
        assert_eq!((line_hits.len(), line_hits[0].relative_path.as_str(), line_hits[0].citation.as_str()), (1, "firewall.rs", "L35-L65"));
        for blocked in ["AKIAIOSFODNN7EXAMPLE", "supersecretvalue12345", "ignored_nm", "ignored_git_config", "ignored_target_code"] {
            assert!(index.search(blocked, 5).unwrap().is_empty()); } assert!(index.search(r#""unclosed (NEAR/0) ^* : NOT OR --"#, 5).unwrap().is_empty());
        let ctx = LocalFolderRagIndex::format_context_block(&hits, 500); assert!(ctx.contains("architecture.md") && ctx.chars().count() <= 500);
        fs::write(root.join("added.md"), "---\ntitle: Incremental Note\n---\n\nFreshly added incremental_rag_token_99.\n").unwrap();
        fs::remove_file(root.join("firewall.rs")).unwrap(); assert_eq!(index.reindex_folder(&summary.id).unwrap().file_count, 2);
        assert_eq!(index.search("incremental_rag_token_99", 5).unwrap().len(), 1); assert!(index.search("loopback_firewall_marker_60", 5).unwrap().is_empty());
        assert!(index.remove_folder(&summary.id).unwrap()); assert!(index.list_folders().unwrap().is_empty() && index.search("loopback isolation", 5).unwrap().is_empty()); }
    #[test]
    fn watcher_watches_and_unwatches_cleanly_even_if_folder_vanishes() {
        let dir = tempfile::tempdir().unwrap();
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_cb = Arc::clone(&seen);
        let mut watcher = RagWatcher::new(move |id, _| {
            if let Ok(mut g) = seen_cb.lock() { g.push(id); }
        }).unwrap();
        watcher.watch_folder("folder-1", dir.path()).unwrap();
        assert!(watcher.is_watching("folder-1"));
        let dir2 = tempfile::tempdir().unwrap();
        watcher.watch_folder("folder-1", dir2.path()).unwrap();
        assert!(watcher.is_watching("folder-1"));
        drop(dir);
        drop(dir2);
        watcher.unwatch_folder("folder-1");
        assert!(!watcher.is_watching("folder-1"));

        // Excluded dir check applies only to components relative to the watched folder root.
        let folders = vec![("f1".to_string(), PathBuf::from("/tmp/.hidden/target/notes"))];
        assert_eq!(match_watched_folder(Path::new("/tmp/.hidden/target/notes/spec.md"), &folders), Some("f1"));
        assert_eq!(match_watched_folder(Path::new("/tmp/.hidden/target/notes/node_modules/a.md"), &folders), None);
        assert_eq!(match_watched_folder(Path::new("/tmp/.hidden/target/notes/.git/HEAD"), &folders), None);
    }
    #[test]
    fn hybrid_rrf_rag_ranks_semantic_vector_matches_and_falls_back_cleanly() { let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("crypto.md"), "Zero-knowledge proof circuits and shielded notes.\n").unwrap();
        fs::write(dir.path().join("cooking.md"), "Sourdough bread fermentation and baking schedule.\n").unwrap(); let mut idx = LocalFolderRagIndex::in_memory().unwrap();
        idx.add_and_index_folder(dir.path()).unwrap();
        // Fallback to BM25 before any vectors exist.
        let bm25 = idx.hybrid_search(None, "sourdough", Some(&[1.0, 0.0, 0.0, 0.0]), 5).unwrap(); assert_eq!(bm25.len(), 1); assert_eq!(bm25[0].relative_path, "cooking.md");
        let missing = idx.chunks_missing_embeddings(10).unwrap(); assert_eq!(missing.len(), 2); for (cid, text) in missing {
            let emb = if text.contains("Zero-knowledge") { [0.95, 0.05, 0.0, 0.0] } else { [0.0, 0.05, 0.95, 0.0] }; idx.upsert_chunk_embedding(cid, &emb).unwrap(); }
        assert!(idx.chunks_missing_embeddings(10).unwrap().is_empty());
        // Pure semantic query with no lexical overlap still finds `crypto.md` via dense int8 RRF!
        let sem = idx.hybrid_search(None, "privacy cryptography", Some(&[1.0, 0.0, 0.0, 0.0]), 5).unwrap(); assert!(!sem.is_empty() && sem[0].relative_path == "crypto.md");
        assert!(make_focused_snippet(&format!("{} budget", "İ".repeat(1000)), &["budget".into()], 60).contains("budget")); } }
