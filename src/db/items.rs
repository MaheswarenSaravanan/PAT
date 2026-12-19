// Todo + note storage — web-dashboard only by design (the TUI stays untouched).
// Mirrors src/db/activities.rs: RFC-3339 local timestamps and the
// embedding_status lifecycle ('pending' -> 'indexed', worker re-embeds edits).
use anyhow::Result;
use chrono::{DateTime, Local};
use rusqlite::Connection;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Activity,
    Todo,
    Note,
}

#[derive(Debug, Clone)]
pub struct Todo {
    pub id: i64,
    pub content: String,
    pub created_at: DateTime<Local>,
    pub completed_at: Option<DateTime<Local>>,
}

#[derive(Debug, Clone)]
pub struct Note {
    pub id: i64,
    pub content: String,
    pub created_at: DateTime<Local>,
    pub updated_at: Option<DateTime<Local>>,
}

const TODO_COLS: &str = "id, content, created_at, completed_at";
const NOTE_COLS: &str = "id, content, created_at, updated_at";

fn parse_local(s: &str) -> DateTime<Local> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Local))
        .unwrap_or_else(|_| DateTime::from_timestamp(0, 0).unwrap().into())
}

fn row_to_todo(row: &rusqlite::Row) -> rusqlite::Result<Todo> {
    Ok(Todo {
        id: row.get(0)?,
        content: row.get(1)?,
        created_at: parse_local(&row.get::<_, String>(2)?),
        completed_at: row
            .get::<_, Option<String>>(3)?
            .map(|s| parse_local(&s)),
    })
}

fn row_to_note(row: &rusqlite::Row) -> rusqlite::Result<Note> {
    Ok(Note {
        id: row.get(0)?,
        content: row.get(1)?,
        created_at: parse_local(&row.get::<_, String>(2)?),
        updated_at: row
            .get::<_, Option<String>>(3)?
            .map(|s| parse_local(&s)),
    })
}

// ---- todos -------------------------------------------------------------------

pub fn create_todo(conn: &Connection, content: &str, now: DateTime<Local>) -> Result<i64> {
    conn.execute(
        "INSERT INTO todos (content, created_at, embedding_status) VALUES (?1, ?2, 'pending')",
        rusqlite::params![content.trim(), now.to_rfc3339()],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Open todos first (newest first), then completed ones (most recently
/// completed first).
pub fn list_todos(conn: &Connection) -> Result<Vec<Todo>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {TODO_COLS} FROM todos ORDER BY (completed_at IS NOT NULL), completed_at DESC, id DESC"
    ))?;
    let rows = stmt.query_map([], row_to_todo)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn get_todo_by_id(conn: &Connection, id: i64) -> Result<Option<Todo>> {
    let mut stmt = conn.prepare(&format!("SELECT {TODO_COLS} FROM todos WHERE id=?1"))?;
    let mut rows = stmt.query_map([id], row_to_todo)?;
    Ok(rows.next().transpose()?)
}

/// completed=true stamps completed_at=now (overwrites any earlier stamp);
/// completed=false clears it. Content never changes here, so the embedding
/// stays valid — no status reset.
pub fn set_todo_completed(
    conn: &Connection,
    id: i64,
    completed: bool,
    now: DateTime<Local>,
) -> Result<()> {
    let stamp: Option<String> = if completed {
        Some(now.to_rfc3339())
    } else {
        None
    };
    conn.execute(
        "UPDATE todos SET completed_at=?2 WHERE id=?1",
        rusqlite::params![id, stamp],
    )?;
    Ok(())
}

/// Deletes the row AND its embedding vector — never leave orphans behind.
pub fn delete_todo(conn: &Connection, id: i64) -> Result<()> {
    conn.execute("DELETE FROM todos WHERE id=?1", [id])?;
    conn.execute("DELETE FROM todo_embeddings WHERE todo_id=?1", [id])?;
    Ok(())
}

pub fn pending_todos(conn: &Connection) -> Result<Vec<(i64, String)>> {
    let mut stmt =
        conn.prepare("SELECT id, content FROM todos WHERE embedding_status='pending'")?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn mark_todos_indexed(conn: &Connection, ids: &[i64]) -> Result<()> {
    for chunk in ids.chunks(500) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        conn.execute(
            &format!("UPDATE todos SET embedding_status='indexed' WHERE id IN ({placeholders})"),
            rusqlite::params_from_iter(chunk),
        )?;
    }
    Ok(())
}

// ---- notes -------------------------------------------------------------------

pub fn create_note(conn: &Connection, content: &str, now: DateTime<Local>) -> Result<i64> {
    conn.execute(
        "INSERT INTO notes (content, created_at, embedding_status) VALUES (?1, ?2, 'pending')",
        rusqlite::params![content.trim(), now.to_rfc3339()],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Newest activity first (an edit bumps the note to the top).
pub fn list_notes(conn: &Connection) -> Result<Vec<Note>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {NOTE_COLS} FROM notes ORDER BY COALESCE(updated_at, created_at) DESC, id DESC"
    ))?;
    let rows = stmt.query_map([], row_to_note)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn get_note_by_id(conn: &Connection, id: i64) -> Result<Option<Note>> {
    let mut stmt = conn.prepare(&format!("SELECT {NOTE_COLS} FROM notes WHERE id=?1"))?;
    let mut rows = stmt.query_map([id], row_to_note)?;
    Ok(rows.next().transpose()?)
}

/// Content edits bump updated_at and reset the embedding (worker re-embeds).
pub fn update_note(conn: &Connection, id: i64, content: &str, now: DateTime<Local>) -> Result<()> {
    conn.execute(
        "UPDATE notes SET content=?2, updated_at=?3, embedding_status='pending' WHERE id=?1",
        rusqlite::params![id, content.trim(), now.to_rfc3339()],
    )?;
    Ok(())
}

pub fn delete_note(conn: &Connection, id: i64) -> Result<()> {
    conn.execute("DELETE FROM notes WHERE id=?1", [id])?;
    conn.execute("DELETE FROM note_embeddings WHERE note_id=?1", [id])?;
    Ok(())
}

pub fn pending_notes(conn: &Connection) -> Result<Vec<(i64, String)>> {
    let mut stmt =
        conn.prepare("SELECT id, content FROM notes WHERE embedding_status='pending'")?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn mark_notes_indexed(conn: &Connection, ids: &[i64]) -> Result<()> {
    for chunk in ids.chunks(500) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        conn.execute(
            &format!("UPDATE notes SET embedding_status='indexed' WHERE id IN ({placeholders})"),
            rusqlite::params_from_iter(chunk),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    fn mem_db() -> Connection {
        crate::db::init_vec();
        let conn = Connection::open_in_memory().unwrap();
        crate::db::migrate(&conn).unwrap();
        conn
    }

    // Fixed UTC times -> Local. Any host timezone UTC-8..UTC+14 keeps the
    // same calendar day, so assertions are host-TZ independent (same trick
    // as src/db/activities.rs tests).
    fn at(h: u32, mi: u32) -> DateTime<Local> {
        Utc.with_ymd_and_hms(2026, 12, 19, h, mi, 0).unwrap().into()
    }

    #[test]
    fn create_todo_trims_content_stamps_created_at_and_is_pending() {
        let conn = mem_db();
        let id = create_todo(&conn, "  buy milk  ", at(9, 0)).unwrap();
        let t = get_todo_by_id(&conn, id).unwrap().unwrap();
        assert_eq!(t.content, "buy milk");
        assert!(t.completed_at.is_none());
        let status: String = conn
            .query_row(
                "SELECT embedding_status FROM todos WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(status, "pending");
    }

    #[test]
    fn list_todos_open_first_then_completed_newest_first() {
        let conn = mem_db();
        let a = create_todo(&conn, "old open", at(9, 0)).unwrap();
        let b = create_todo(&conn, "new open", at(10, 0)).unwrap();
        let c = create_todo(&conn, "done thing", at(8, 0)).unwrap();
        set_todo_completed(&conn, c, true, at(11, 0)).unwrap();
        let ids: Vec<i64> = list_todos(&conn).unwrap().iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![b, a, c]);
    }

    #[test]
    fn complete_stamps_time_reopen_clears_it() {
        let conn = mem_db();
        let id = create_todo(&conn, "task", at(9, 0)).unwrap();
        // Compare instants, not local wall-clock strings: at() builds UTC
        // times, and the host TZ shifts the Local rendering (e.g. IST -> +5:30).
        let expected = Utc.with_ymd_and_hms(2026, 12, 19, 12, 30, 0).unwrap();
        set_todo_completed(&conn, id, true, expected.into()).unwrap();
        let t = get_todo_by_id(&conn, id).unwrap().unwrap();
        let stamp = t.completed_at.expect("completion must stamp a time");
        assert_eq!(stamp, expected.with_timezone(&Local));
        // completing again overwrites with the latest stamp
        let later = Utc.with_ymd_and_hms(2026, 12, 19, 14, 0, 0).unwrap();
        set_todo_completed(&conn, id, true, later.into()).unwrap();
        let t = get_todo_by_id(&conn, id).unwrap().unwrap();
        assert_eq!(t.completed_at.unwrap(), later.with_timezone(&Local));
        // reopening clears it
        set_todo_completed(&conn, id, false, at(15, 0)).unwrap();
        assert!(get_todo_by_id(&conn, id).unwrap().unwrap().completed_at.is_none());
    }

    #[test]
    fn delete_todo_removes_embedding_row() {
        let conn = mem_db();
        let id = create_todo(&conn, "task", at(9, 0)).unwrap();
        // 384 zero f32s = a valid blob for vec0 (we only test deletion)
        conn.execute(
            "INSERT INTO todo_embeddings(todo_id, embedding) VALUES (?1, ?2)",
            rusqlite::params![id, vec![0u8; 384 * 4]],
        )
        .unwrap();
        delete_todo(&conn, id).unwrap();
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM todo_embeddings WHERE todo_id=?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0, "orphan embedding left behind");
        assert!(get_todo_by_id(&conn, id).unwrap().is_none());
    }

    #[test]
    fn pending_todos_skips_indexed() {
        let conn = mem_db();
        let a = create_todo(&conn, "one", at(9, 0)).unwrap();
        let _b = create_todo(&conn, "two", at(10, 0)).unwrap();
        conn.execute("UPDATE todos SET embedding_status='indexed' WHERE id=?1", [a])
            .unwrap();
        let pending = pending_todos(&conn).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].1, "two");
    }

    #[test]
    fn note_crud_and_update_resets_embedding() {
        let conn = mem_db();
        let id = create_note(&conn, "first thought", at(9, 0)).unwrap();
        let n = get_note_by_id(&conn, id).unwrap().unwrap();
        assert_eq!(n.content, "first thought");
        assert!(n.updated_at.is_none());
        conn.execute("UPDATE notes SET embedding_status='indexed' WHERE id=?1", [id])
            .unwrap();
        update_note(&conn, id, "edited thought", at(11, 0)).unwrap();
        let n = get_note_by_id(&conn, id).unwrap().unwrap();
        assert_eq!(n.content, "edited thought");
        assert!(n.updated_at.is_some());
        let status: String = conn
            .query_row(
                "SELECT embedding_status FROM notes WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(status, "pending", "edits must be re-embedded");
        delete_note(&conn, id).unwrap();
        assert!(get_note_by_id(&conn, id).unwrap().is_none());
    }

    #[test]
    fn list_notes_newest_activity_first() {
        let conn = mem_db();
        let a = create_note(&conn, "older", at(9, 0)).unwrap();
        let b = create_note(&conn, "newer", at(10, 0)).unwrap();
        // editing the older note bumps it to the top
        update_note(&conn, a, "older, revised", at(12, 0)).unwrap();
        let ids: Vec<i64> = list_notes(&conn).unwrap().iter().map(|n| n.id).collect();
        assert_eq!(ids, vec![a, b]);
    }
}