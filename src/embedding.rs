// spec §5.C: Lazy local embeddings. The save path never blocks on the model;
// the server's background worker embeds pending descriptions and stores them
// in sqlite-vec. Model: all-MiniLM-L6-v2 (384-dim), downloaded on first use.
use std::sync::OnceLock;

use anyhow::{Context, Result};
use fastembed::{EmbeddingModel, TextEmbedding, TextInitOptions};
use rusqlite::Connection;

use crate::db::{activities, items::{self, Kind}};

pub const EMBED_DIM: usize = 384;

static MODEL: OnceLock<std::sync::Mutex<TextEmbedding>> = OnceLock::new();

fn model() -> Result<&'static std::sync::Mutex<TextEmbedding>> {
    Ok(MODEL.get_or_init(|| {
        std::sync::Mutex::new(
            TextEmbedding::try_new(
                TextInitOptions::new(EmbeddingModel::AllMiniLML6V2)
                    .with_show_download_progress(true),
            )
            .expect("failed to init embedding model (first run downloads ~80MB)"),
        )
    }))
}

pub fn embed_texts(texts: &[String]) -> Result<Vec<Vec<f32>>> {
    // embed() takes &mut self; the mutex serializes model use across worker/search.
    let mut guard = model()?
        .lock()
        .map_err(|e| anyhow::anyhow!("embedding model lock poisoned: {e}"))?;
    Ok(guard.embed(texts, None)?)
}

/// f32 slice -> little-endian byte blob for sqlite-vec (no extra crates).
fn f32s_to_bytes(v: &[f32]) -> Vec<u8> {
    let mut b = Vec::with_capacity(v.len() * 4);
    for x in v {
        b.extend_from_slice(&x.to_le_bytes());
    }
    b
}

/// One pending row across all three searchable tables.
pub struct PendingItem {
    pub kind: Kind,
    pub id: i64,
    pub text: String,
}

/// Collect pending rows from activities, todos, and notes.
pub fn pending_items(conn: &Connection) -> Result<Vec<PendingItem>> {
    let mut out = Vec::new();
    for (id, text) in activities::pending_descriptions(conn)? {
        out.push(PendingItem { kind: Kind::Activity, id, text });
    }
    for (id, text) in items::pending_todos(conn)? {
        out.push(PendingItem { kind: Kind::Todo, id, text });
    }
    for (id, text) in items::pending_notes(conn)? {
        out.push(PendingItem { kind: Kind::Note, id, text });
    }
    Ok(out)
}

/// Worker pass: embed every pending row (activities + todos + notes), store
/// vectors in the matching vec0 table, mark indexed. Returns rows processed.
pub fn process_pending(conn: &mut Connection) -> Result<usize> {
    let pending = pending_items(conn)?;
    if pending.is_empty() {
        return Ok(0);
    }
    let texts: Vec<String> = pending.iter().map(|p| p.text.clone()).collect();
    let vecs = embed_texts(&texts)?;
    for (p, vec) in pending.iter().zip(vecs) {
        let blob = f32s_to_bytes(&vec);
        match p.kind {
            Kind::Activity => {
                conn.execute(
                    "DELETE FROM activity_embeddings WHERE activity_id=?1",
                    [p.id],
                )?;
                conn.execute(
                    "INSERT INTO activity_embeddings(activity_id, embedding) VALUES (?1, ?2)",
                    rusqlite::params![p.id, blob],
                )?;
            }
            Kind::Todo => {
                conn.execute("DELETE FROM todo_embeddings WHERE todo_id=?1", [p.id])?;
                conn.execute(
                    "INSERT INTO todo_embeddings(todo_id, embedding) VALUES (?1, ?2)",
                    rusqlite::params![p.id, blob],
                )?;
            }
            Kind::Note => {
                conn.execute("DELETE FROM note_embeddings WHERE note_id=?1", [p.id])?;
                conn.execute(
                    "INSERT INTO note_embeddings(note_id, embedding) VALUES (?1, ?2)",
                    rusqlite::params![p.id, blob],
                )?;
            }
        }
    }
    let mut act_ids = Vec::new();
    let mut todo_ids = Vec::new();
    let mut note_ids = Vec::new();
    for p in &pending {
        match p.kind {
            Kind::Activity => act_ids.push(p.id),
            Kind::Todo => todo_ids.push(p.id),
            Kind::Note => note_ids.push(p.id),
        }
    }
    activities::mark_indexed(conn, &act_ids)?;
    items::mark_todos_indexed(conn, &todo_ids)?;
    items::mark_notes_indexed(conn, &note_ids)?;
    Ok(pending.len())
}

#[derive(Debug)]
pub struct SearchHit {
    pub kind: Kind,
    pub id: i64,
    pub score: f64,
}

/// Semantic search across activities + todos + notes (spec §6.4, generalized).
/// Fetches up to `limit` hits per table, merges by score (same model and
/// metric across tables, so scores are comparable), truncates to `limit`.
pub fn search_all(conn: &Connection, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
    let qvec = embed_texts(&[query.to_string()])?
        .into_iter()
        .next()
        .context("embedding produced no vector")?;
    let blob = f32s_to_bytes(&qvec);
    let mut hits = Vec::new();
    let tables: [(&str, &str, Kind); 3] = [
        ("activity_embeddings", "activity_id", Kind::Activity),
        ("todo_embeddings", "todo_id", Kind::Todo),
        ("note_embeddings", "note_id", Kind::Note),
    ];
    for (table, id_col, kind) in tables {
        let sql = format!(
            "SELECT {id_col}, distance FROM {table} WHERE embedding MATCH ?1 AND k = ?2 ORDER BY distance"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params![blob, limit as i64], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?))
        })?;
        for (id, dist) in rows.collect::<rusqlite::Result<Vec<_>>>()? {
            hits.push(SearchHit { kind, id, score: 1.0 - dist });
        }
    }
    hits.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    hits.truncate(limit);
    Ok(hits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "downloads ~80MB model on first run; run with --ignored to verify"]
    fn model_embeds_384_dim() {
        let v = embed_texts(&["hello world".to_string()]).unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].len(), EMBED_DIM);
    }

    #[test]
    fn f32s_to_bytes_roundtrip() {
        let v = vec![1.0f32, -2.5, 3.25];
        let b = f32s_to_bytes(&v);
        assert_eq!(b.len(), 12);
        assert_eq!(f32::from_le_bytes([b[0], b[1], b[2], b[3]]), 1.0);
    }

    #[test]
    #[ignore = "downloads ~80MB model on first run; run with --ignored to verify"]
    fn worker_and_search_cover_all_three_kinds() {
        crate::db::init_vec();
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrate(&mut conn).unwrap();
        let now = chrono::Local::now();
        let t: chrono::DateTime<chrono::Local> = chrono::Utc::now().into();
        crate::db::activities::insert_activity(&mut conn, "work", "", Some("refactor the billing module"), t).unwrap();
        items::create_todo(&mut conn, "refactor the billing module", now).unwrap();
        items::create_note(&mut conn, "billing module refactor ideas", now).unwrap();
        let n = process_pending(&mut conn).unwrap();
        assert_eq!(n, 3, "worker must process all three kinds");
        let hits = search_all(&conn, "refactor billing", 10).unwrap();
        assert_eq!(hits.len(), 3);
        let kinds: Vec<Kind> = hits.iter().map(|h| h.kind).collect();
        assert!(kinds.contains(&Kind::Activity));
        assert!(kinds.contains(&Kind::Todo));
        assert!(kinds.contains(&Kind::Note));
    }
}
