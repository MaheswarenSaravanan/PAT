// spec §5.C: Lazy local embeddings. The save path never blocks on the model;
// the server's background worker embeds pending descriptions and stores them
// in sqlite-vec. Model: all-MiniLM-L6-v2 (384-dim), downloaded on first use.
use std::sync::OnceLock;

use anyhow::{Context, Result};
use fastembed::{EmbeddingModel, TextEmbedding, TextInitOptions};
use rusqlite::Connection;

use crate::db::activities;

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

/// Worker pass: embed every pending description, store vectors, mark indexed.
/// Returns number of activities processed.
pub fn process_pending(conn: &mut Connection) -> Result<usize> {
    let pending = activities::pending_descriptions(conn)?;
    if pending.is_empty() {
        return Ok(0);
    }
    let texts: Vec<String> = pending.iter().map(|(_, t)| t.clone()).collect();
    let vecs = embed_texts(&texts)?;
    for ((id, _), vec) in pending.iter().zip(vecs) {
        let blob = f32s_to_bytes(&vec);
        conn.execute(
            "DELETE FROM activity_embeddings WHERE activity_id=?1",
            [*id],
        )?;
        conn.execute(
            "INSERT INTO activity_embeddings(activity_id, embedding) VALUES (?1, ?2)",
            rusqlite::params![*id, blob],
        )?;
    }
    let ids: Vec<i64> = pending.iter().map(|(id, _)| *id).collect();
    activities::mark_indexed(conn, &ids)?;
    Ok(pending.len())
}

/// Semantic search (spec §6.4). Returns (activity_id, similarity) where
/// similarity = 1 - cosine distance, best first.
pub fn search(conn: &Connection, query: &str, limit: usize) -> Result<Vec<(i64, f64)>> {
    let qvec = embed_texts(&[query.to_string()])?
        .into_iter()
        .next()
        .context("embedding produced no vector")?;
    let blob = f32s_to_bytes(&qvec);
    let mut stmt = conn.prepare(
        "SELECT activity_id, distance FROM activity_embeddings WHERE embedding MATCH ?1 AND k = ?2 ORDER BY distance",
    )?;
    let rows = stmt.query_map(rusqlite::params![blob, limit as i64], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?))
    })?;
    Ok(rows
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .map(|(id, dist)| (id, 1.0 - dist as f64))
        .collect())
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
}
