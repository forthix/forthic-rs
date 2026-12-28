//! Local SQLite FTS5 word store for verified Forthic words and workflows.
//!
//! Stores verified `(intent, active_vocabularies, forthic_pipeline, verified_caps,
//! created_at, hits)` records in an embedded SQLite database with an FTS5 index
//! on `intent` (BM25 ranking + Porter stemming).
//!
//! On repeat runs, [`WordStore::lookup`] returns the highest-ranked verified
//! word/workflow whose `active_vocabularies` are a **strict subset** of the
//! caller's currently allowed vocabularies—enabling **0-token repeat runs**
//! without ever suggesting forbidden words.

use crate::policy::CapabilitySet;
use chrono::Utc;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;
use thiserror::Error;

/// Error returned by [`WordStore`] operations.
#[derive(Debug, Error)]
pub enum WordStoreError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("saved word id {0} not found")]
    NotFound(i64),
}

/// A verified, saved Forthic word or workflow persisted in SQLite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedWordEntry {
    pub id: i64,
    pub intent: String,
    pub active_vocabularies: BTreeSet<String>,
    pub forthic_pipeline: String,
    pub verified_caps: CapabilitySet,
    pub created_at: String,
    pub hits: u64,
}

/// Local SQLite FTS5 store for verified Forthic words and workflows.
pub struct WordStore {
    conn: Connection,
}

impl WordStore {
    /// Open (or create) a persistent SQLite word store at `path`.
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self, WordStoreError> {
        if let Some(parent) = path.as_ref().parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        let conn = Connection::open(path)?;
        let store = Self { conn };
        store.init_schema()?;
        Ok(store)
    }

    /// Open an ephemeral in-memory SQLite word store (ideal for tests).
    pub fn open_in_memory() -> Result<Self, WordStoreError> {
        let conn = Connection::open_in_memory()?;
        let store = Self { conn };
        store.init_schema()?;
        Ok(store)
    }

    fn init_schema(&self) -> Result<(), WordStoreError> {
        self.conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS saved_words (
                id                  INTEGER PRIMARY KEY AUTOINCREMENT,
                intent              TEXT NOT NULL,
                active_vocabularies TEXT NOT NULL,
                forthic_pipeline    TEXT NOT NULL,
                verified_caps       TEXT NOT NULL,
                created_at          TEXT NOT NULL,
                hits                INTEGER NOT NULL DEFAULT 1,
                UNIQUE(intent, active_vocabularies, forthic_pipeline)
            );

            CREATE VIRTUAL TABLE IF NOT EXISTS saved_words_fts USING fts5(
                intent,
                content='saved_words',
                content_rowid='id',
                tokenize='porter unicode61'
            );

            CREATE TRIGGER IF NOT EXISTS saved_words_ai
            AFTER INSERT ON saved_words BEGIN
                INSERT INTO saved_words_fts(rowid, intent)
                VALUES (new.id, new.intent);
            END;

            CREATE TRIGGER IF NOT EXISTS saved_words_ad
            AFTER DELETE ON saved_words BEGIN
                INSERT INTO saved_words_fts(saved_words_fts, rowid, intent)
                VALUES ('delete', old.id, old.intent);
            END;

            CREATE TRIGGER IF NOT EXISTS saved_words_au
            AFTER UPDATE ON saved_words BEGIN
                INSERT INTO saved_words_fts(saved_words_fts, rowid, intent)
                VALUES ('delete', old.id, old.intent);
                INSERT INTO saved_words_fts(rowid, intent)
                VALUES (new.id, new.intent);
            END;
            "#,
        )?;

        // Seamlessly migrate any legacy `crystallized_pipelines` rows from older DBs.
        let has_legacy: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='crystallized_pipelines'",
            [],
            |row| row.get(0),
        )?;
        if has_legacy > 0 {
            self.conn.execute_batch(
                r#"
                INSERT OR IGNORE INTO saved_words
                    (intent, active_vocabularies, forthic_pipeline, verified_caps, created_at, hits)
                SELECT intent, active_vocabularies, forthic_pipeline, verified_caps, created_at, hits
                FROM crystallized_pipelines
                ORDER BY id ASC;
                "#,
            )?;
        }

        Ok(())
    }

    /// Save a newly verified Forthic word or workflow (or bump `hits` if the exact
    /// `(intent, active_vocabularies, forthic_pipeline)` triple already exists).
    ///
    /// Returns the row `id`.
    pub fn save(
        &self,
        intent: &str,
        active_vocabularies: &BTreeSet<String>,
        forthic_pipeline: &str,
        verified_caps: &CapabilitySet,
    ) -> Result<i64, WordStoreError> {
        let vocabs_json = serde_json::to_string(active_vocabularies)?;
        let caps_json = serde_json::to_string(verified_caps)?;
        let created_at = Utc::now().to_rfc3339();

        let id: i64 = self.conn.query_row(
            r#"
            INSERT INTO saved_words
                (intent, active_vocabularies, forthic_pipeline, verified_caps, created_at, hits)
            VALUES (?1, ?2, ?3, ?4, ?5, 1)
            ON CONFLICT(intent, active_vocabularies, forthic_pipeline)
            DO UPDATE SET
                hits = hits + 1,
                verified_caps = excluded.verified_caps
            RETURNING id
            "#,
            params![intent, vocabs_json, forthic_pipeline, caps_json, created_at],
            |row| row.get(0),
        )?;

        Ok(id)
    }

    /// Look up saved words/workflows matching `intent_query` via SQLite FTS5 BM25,
    /// **strictly filtered** so only entries whose `active_vocabularies` are a
    /// subset of `allowed_vocabularies` are returned.
    ///
    /// Hard capability pre-filtering ensures pipelines requiring forbidden host
    /// modules/vocabularies are never returned to the caller.
    pub fn lookup(
        &self,
        intent_query: &str,
        allowed_vocabularies: &BTreeSet<String>,
        limit: usize,
    ) -> Result<Vec<SavedWordEntry>, WordStoreError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let Some(fts_query) = build_fts5_query(intent_query) else {
            return Ok(Vec::new());
        };

        let mut stmt = self.conn.prepare(
            r#"
            SELECT
                p.id,
                p.intent,
                p.active_vocabularies,
                p.forthic_pipeline,
                p.verified_caps,
                p.created_at,
                p.hits
            FROM saved_words_fts f
            JOIN saved_words p ON p.id = f.rowid
            WHERE saved_words_fts MATCH ?1
            ORDER BY bm25(saved_words_fts) ASC, p.hits DESC, p.id DESC
            "#,
        )?;

        let rows = stmt.query_map(params![fts_query], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, i64>(6)?,
            ))
        })?;

        let mut results = Vec::new();
        for row_res in rows {
            let (id, intent, vocabs_json, forthic_pipeline, caps_json, created_at, hits) = row_res?;
            let entry_vocabs: BTreeSet<String> = serde_json::from_str(&vocabs_json)?;

            // Hard vocabulary pre-filter: entry's required vocabularies must be ⊆ allowed
            if !entry_vocabs.is_subset(allowed_vocabularies) {
                continue;
            }

            let verified_caps: CapabilitySet = serde_json::from_str(&caps_json)?;
            results.push(SavedWordEntry {
                id,
                intent,
                active_vocabularies: entry_vocabs,
                forthic_pipeline,
                verified_caps,
                created_at,
                hits: hits.max(0) as u64,
            });

            if results.len() >= limit {
                break;
            }
        }

        Ok(results)
    }

    /// List all saved entries whose `active_vocabularies` are a subset of
    /// `allowed_vocabularies`, ordered by hits descending.
    pub fn list_allowed(
        &self,
        allowed_vocabularies: &BTreeSet<String>,
    ) -> Result<Vec<SavedWordEntry>, WordStoreError> {
        let mut stmt = self.conn.prepare(
            r#"
            SELECT
                id,
                intent,
                active_vocabularies,
                forthic_pipeline,
                verified_caps,
                created_at,
                hits
            FROM saved_words
            ORDER BY hits DESC, id DESC
            "#,
        )?;
        let rows = stmt.query_map([], |row| {
            let id: i64 = row.get(0)?;
            let intent: String = row.get(1)?;
            let vocabs_raw: String = row.get(2)?;
            let forthic_pipeline: String = row.get(3)?;
            let caps_raw: String = row.get(4)?;
            let created_at: String = row.get(5)?;
            let hits: i64 = row.get(6)?;
            Ok((
                id,
                intent,
                vocabs_raw,
                forthic_pipeline,
                caps_raw,
                created_at,
                hits,
            ))
        })?;

        let mut results = Vec::new();
        for row_res in rows {
            let (id, intent, vocabs_raw, forthic_pipeline, caps_raw, created_at, hits) = row_res?;
            let active_vocabularies: BTreeSet<String> = serde_json::from_str(&vocabs_raw)?;
            if !active_vocabularies.is_subset(allowed_vocabularies) {
                continue;
            }
            let verified_caps: CapabilitySet = serde_json::from_str(&caps_raw)?;
            results.push(SavedWordEntry {
                id,
                intent,
                active_vocabularies,
                forthic_pipeline,
                verified_caps,
                created_at,
                hits: hits.max(0) as u64,
            });
        }
        Ok(results)
    }

    /// Increment the usage hit counter for saved word `id` and return
    /// the updated hit count.
    pub fn record_hit(&self, id: i64) -> Result<u64, WordStoreError> {
        let updated = self.conn.execute(
            "UPDATE saved_words SET hits = hits + 1 WHERE id = ?1",
            params![id],
        )?;
        if updated == 0 {
            return Err(WordStoreError::NotFound(id));
        }
        let hits: i64 = self.conn.query_row(
            "SELECT hits FROM saved_words WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )?;
        Ok(hits.max(0) as u64)
    }

    /// Fetch a single saved word entry by `id`.
    pub fn get(&self, id: i64) -> Result<Option<SavedWordEntry>, WordStoreError> {
        let mut stmt = self.conn.prepare(
            r#"
            SELECT id, intent, active_vocabularies, forthic_pipeline, verified_caps, created_at, hits
            FROM saved_words
            WHERE id = ?1
            "#,
        )?;
        let mut rows = stmt.query(params![id])?;
        if let Some(row) = rows.next()? {
            let vocabs_json: String = row.get(2)?;
            let caps_json: String = row.get(4)?;
            let hits: i64 = row.get(6)?;
            Ok(Some(SavedWordEntry {
                id: row.get(0)?,
                intent: row.get(1)?,
                active_vocabularies: serde_json::from_str(&vocabs_json)?,
                forthic_pipeline: row.get(3)?,
                verified_caps: serde_json::from_str(&caps_json)?,
                created_at: row.get(5)?,
                hits: hits.max(0) as u64,
            }))
        } else {
            Ok(None)
        }
    }
}

/// Convert a natural-language intent query into a safe FTS5 `MATCH` expression.
///
/// Extracts alphanumeric tokens, deduplicates them, quotes each token (so
/// punctuation or reserved words like `AND`/`OR`/`NOT` never cause syntax errors),
/// and joins with `OR` so BM25 ranks entries matching more terms highest.
fn build_fts5_query(raw: &str) -> Option<String> {
    let mut terms: Vec<String> = Vec::new();
    let mut current = String::new();

    let flush = |buf: &mut String, out: &mut Vec<String>| {
        if !buf.is_empty() {
            let lower = buf.to_ascii_lowercase();
            if !out.contains(&lower) {
                out.push(lower);
            }
            buf.clear();
        }
    };

    for ch in raw.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            current.push(ch);
        } else {
            flush(&mut current, &mut terms);
        }
    }
    flush(&mut current, &mut terms);

    if terms.is_empty() {
        return None;
    }

    let quoted: Vec<String> = terms.into_iter().map(|t| format!("\"{t}\"")).collect();
    Some(quoted.join(" OR "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_fts5_query_sanitizes_punctuation_and_keywords() {
        assert_eq!(
            build_fts5_query("Draft release notes & NOT open-risks!"),
            Some(
                "\"draft\" OR \"release\" OR \"notes\" OR \"not\" OR \"open\" OR \"risks\""
                    .to_string()
            )
        );
        assert_eq!(build_fts5_query("   !!!   "), None);
    }
}
