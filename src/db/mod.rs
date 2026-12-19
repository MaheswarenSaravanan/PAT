// spec §5: Database & Semantic Search Architecture — embedded SQLite (rusqlite,
// bundled) + sqlite-vec extension, logical year/month partitioning.
use std::fs;
use std::path::Path;
use std::sync::Once;

use anyhow::{Context, Result};
use rusqlite::Connection;

pub mod activities;
pub mod items;

static VEC_INIT: Once = Once::new();

/// Register the sqlite-vec extension for every SQLite connection.
/// Must run before the first Connection::open anywhere in the process.
pub fn init_vec() {
    VEC_INIT.call_once(|| {
        unsafe {
            // Mirrors the sqlite-vec rust docs: register the C init entrypoint
            // as a global SQLite auto-extension (annotation per clippy).
            let init: unsafe extern "C" fn(
                *mut rusqlite::ffi::sqlite3,
                *mut *mut i8,
                *const rusqlite::ffi::sqlite3_api_routines,
            ) -> i32 = std::mem::transmute(sqlite_vec::sqlite3_vec_init as *const ());
            rusqlite::ffi::sqlite3_auto_extension(Some(init));
        }
    });
}

pub fn open(db_path: &Path) -> Result<Connection> {
    if let Some(parent) = db_path.parent() {
        fs::create_dir_all(parent)?;
    }
    init_vec();
    let conn = Connection::open(db_path)
        .with_context(|| format!("opening database {}", db_path.display()))?;
    conn.execute_batch("PRAGMA journal_mode=WAL;")?;
    migrate(&conn)?;
    Ok(conn)
}

pub fn migrate(conn: &Connection) -> Result<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version < 1 {
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS activities (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                year INTEGER NOT NULL,
                month INTEGER NOT NULL,
                category TEXT NOT NULL,
                participants TEXT NOT NULL DEFAULT '',
                description TEXT,
                start_time TEXT NOT NULL,
                end_time TEXT,
                is_day_start INTEGER NOT NULL DEFAULT 0,
                is_day_end INTEGER NOT NULL DEFAULT 0,
                embedding_status TEXT NOT NULL DEFAULT 'pending'
            );
            CREATE INDEX IF NOT EXISTS idx_activities_ym ON activities(year, month);
            CREATE INDEX IF NOT EXISTS idx_activities_start ON activities(start_time);
            CREATE INDEX IF NOT EXISTS idx_activities_open ON activities(end_time) WHERE end_time IS NULL;
            CREATE VIRTUAL TABLE IF NOT EXISTS activity_embeddings USING vec0(
                activity_id INTEGER PRIMARY KEY,
                embedding float[384] distance_metric=cosine
            );
            "#,
        )?;
        conn.execute_batch("PRAGMA user_version = 1;")?;
    }
    if version < 2 {
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS todos (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                content TEXT NOT NULL,
                created_at TEXT NOT NULL,
                completed_at TEXT,
                embedding_status TEXT NOT NULL DEFAULT 'pending'
            );
            CREATE INDEX IF NOT EXISTS idx_todos_created ON todos(created_at);
            CREATE VIRTUAL TABLE IF NOT EXISTS todo_embeddings USING vec0(
                todo_id INTEGER PRIMARY KEY,
                embedding float[384] distance_metric=cosine
            );
            CREATE TABLE IF NOT EXISTS notes (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                content TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT,
                embedding_status TEXT NOT NULL DEFAULT 'pending'
            );
            CREATE INDEX IF NOT EXISTS idx_notes_created ON notes(created_at);
            CREATE VIRTUAL TABLE IF NOT EXISTS note_embeddings USING vec0(
                note_id INTEGER PRIMARY KEY,
                embedding float[384] distance_metric=cosine
            );
            "#,
        )?;
        conn.execute_batch("PRAGMA user_version = 2;")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrate_creates_schema_idempotently() {
        init_vec();
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        migrate(&conn).unwrap(); // must not error the second time
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 2);
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='activities'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn migrate_v2_creates_todo_and_note_tables() {
        init_vec();
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        for t in ["todos", "notes", "todo_embeddings", "note_embeddings"] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE name=?1",
                    [t],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "missing {t}");
        }
        // todos carry the completion-time pair the feature is about
        let mut stmt = conn.prepare("PRAGMA table_info(todos)").unwrap();
        let cols: Vec<String> = stmt
            .query_map([], |r| r.get(1))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        for expected in ["id", "content", "created_at", "completed_at", "embedding_status"] {
            assert!(cols.contains(&expected.to_string()), "missing column {expected}");
        }
    }

    #[test]
    fn schema_has_all_spec_columns() {
        // spec §5.B: every column in the core schema table
        init_vec();
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        let mut stmt = conn.prepare("PRAGMA table_info(activities)").unwrap();
        let cols: Vec<String> = stmt
            .query_map([], |r| r.get(1))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        for expected in [
            "id",
            "year",
            "month",
            "category",
            "participants",
            "description",
            "start_time",
            "end_time",
            "is_day_start",
            "is_day_end",
            "embedding_status",
        ] {
            assert!(cols.contains(&expected.to_string()), "missing column {expected}");
        }
        // spec §5.A: year/month partitioning is indexed
        let mut stmt = conn.prepare("PRAGMA index_list(activities)").unwrap();
        let idx: Vec<String> = stmt
            .query_map([], |r| r.get(1))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert!(idx.iter().any(|i| i.contains("ym")), "missing (year, month) index");
    }

    #[test]
    fn open_creates_file_and_parent_dir() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("pat.db");
        let _conn = open(&path).unwrap();
        assert!(path.exists());
    }
}
