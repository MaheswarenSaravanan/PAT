# Plan — Todo & Notes pages + semantic search (web dashboard only)

**Repo:** `/Users/mahes/Documents/Projects/PAT` (Rust single binary: ratatui TUI + axum server + rust-embed frontend, embedded SQLite via rusqlite + sqlite-vec).
**Branch:** `main`. **Effort estimate:** 10 tasks, ≈ 4–6 hours focused work (backend ≈ 2h, frontend ≈ 2h, verification ≈ 1h). All tasks are bite-sized and independently committable.

## Goal

Add two web-dashboard-only pages — **Todo** and **Notes** — where todos log their add time and completion time, and the existing semantic search (`/api/search`) returns activities, todos, and notes together. No CLI/TUI changes (the feature is UI-only by request).

## Current context / assumptions (verified against the code on 2026-12-19)

Read these files first if you have no context; every fact below was verified, not assumed:

| Fact | Where |
|---|---|
| Schema is at `PRAGMA user_version = 1`: table `activities` + vec0 virtual table `activity_embeddings(activity_id INTEGER PRIMARY KEY, embedding float[384] distance_metric=cosine)` | `src/db/mod.rs` (`migrate()`, lines 43–73) |
| Migrations are version-gated `if version < N` blocks with `CREATE ... IF NOT EXISTS`, idempotent, run by `db::open()` on every process start (server AND TUI) | `src/db/mod.rs` |
| Embeddings: all-MiniLM-L6-v2, 384-dim, downloaded on first use (~80 MB). A background worker in `src/server/mod.rs` (lines 135–148) calls `embedding::process_pending()` every 30 s; rows carry `embedding_status` `'pending'` → `'indexed'` | `src/embedding.rs`, `src/server/mod.rs` |
| Search = pure vector search (NO FTS5 despite older notes): embed query → `WHERE embedding MATCH ? AND k = ?` → `score = 1 - cosine_distance`, best first | `src/embedding.rs::search()` (lines 72–89) |
| API pattern: axum 0.8, `Router::new().route(...)`, handlers take `State(s): State<Arc<AppState>>` with `s.db` a `tokio::sync::Mutex<rusqlite::Connection>`; mutations return `204`, lists return JSON; errors → `INTERNAL_SERVER_ERROR` + message text | `src/server/api.rs` |
| API tests use `tower::ServiceExt::oneshot` against an in-memory DB — exact pattern in `src/server/api.rs` tests (lines 290–457) | same |
| DB unit tests use in-memory conn + `crate::db::init_vec()` + `crate::db::migrate()` (helper `mem_db()` in `src/db/activities.rs` tests, lines 293–298) | same |
| Frontend: vanilla JS, no build step. `VIEWS = ["dashboard","analytics","search"]` (app.js line 8); hash-routed tabs; each view is `<div class="view" id="view-NAME">`; `showView()` dispatches loaders (lines 48–57); `renderSearch()` builds a 5-column row list (lines 483–510) | `src/frontend/app.js`, `src/frontend/index.html` |
| Frontend assets are **embedded at compile time** — every HTML/CSS/JS edit requires `cargo build --release` + `pat server stop` / `server start --no-browser` before it is visible. Asset responses send `Cache-Control: no-store`; give the user a `?v=N` cache-buster URL | `src/server/api.rs::asset()` |
| Timestamps are RFC-3339 **local** strings (`to_rfc3339()`), parsed back with `DateTime::parse_from_rfc3339` | `src/db/activities.rs` |
| Default DB file (macOS): `~/Library/Application Support/pat/pat.db` | `src/config.rs` (data_dir via `dirs`, `db_path()` line 89) |
| Existing model-dependent tests are marked `#[ignore = "downloads ~80MB model on first run; run with --ignored to verify"]` | `src/embedding.rs` line 96 |

**Assumptions / constraints (from the user):**
- UI-only: do NOT touch `src/tui/mod.rs`, `src/cli.rs`, `src/config.rs`, `tests/cli_parse.rs`. No new CLI commands.
- Completed todos must log: start time (when added) and end time (when marked completed).
- Semantic search must cover todos and notes alongside activities.
- Notes: add / list / edit / delete. Todos: add / toggle-complete / delete. No priorities, due dates, or categories (YAGNI — follow-ups possible).
- Keep the existing design language (raised-tile surfaces, CSS tokens like `var(--surface-2)`, `var(--accent)`, `.empty`, `.stat-card` etc. all exist in `src/frontend/style.css`).

## Architecture / proposed approach

Two new tables (`todos`, `notes`) plus one vec0 embedding table each (`todo_embeddings`, `note_embeddings`), added as a `user_version = 2` migration block mirroring the v1 block exactly. A new `src/db/items.rs` module holds both models and CRUD (mirroring `src/db/activities.rs` function-for-function); the embedding worker and search are generalized to three kinds via a small `Kind` enum, and `/api/search` returns tagged results `{kind, score, activity|todo|note}`. The frontend gains two tabs/views wired to new REST endpoints (`/api/todos`, `/api/notes`), and `renderSearch` branches on `kind`.

**Deliberate decisions (don't re-litigate; implement as written):**
- Two tables, not one `items(kind, ...)`: each table carries exactly the columns it needs (`completed_at` is meaningless for notes), and every function has a direct template in `db/activities.rs`.
- Completing a todo stamps `completed_at = now` (overwrites any earlier stamp — the *latest* completion wins); un-completing clears it to NULL. Completion does NOT change content → no re-embedding.
- Deleting a todo/note MUST delete its vec0 row in the same function (no orphan vectors). This is tested.
- Note edits set `embedding_status='pending'` so the 30 s worker re-embeds (same lifecycle as activity description edits).
- Search limit semantics: fetch up to `limit` hits per table, merge by score, truncate to `limit` total (scores are comparable — same model, same metric).
- `POST /api/todos` / `POST /api/notes` return `201 Created` with the full item JSON (server-stamped timestamps); toggles/edits/deletes return `204`; the frontend refetches the list after every mutation (consistent with the existing `saveEditor` pattern).
- Mutating a non-existent id returns `204` (UPDATE affects 0 rows) — consistent with the existing `PUT /api/activities/{id}` behavior; don't add 404 handling.

---

## Task 1 — Schema migration v2 (todos, notes + embedding tables)

**File:** `src/db/mod.rs`

**TDD — RED first.** In the `#[cfg(test)] mod tests` of `src/db/mod.rs`, update the existing test `migrate_creates_schema_idempotently` (currently asserts `version == 1`): change `assert_eq!(version, 1);` to `assert_eq!(version, 2);` and append a new test:

```rust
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
```

Run: `cargo test migrate` → **expected: FAIL** (`assertion failed: version == 2`, and missing-table failures).

**GREEN.** In `migrate()`, after the `if version < 1 { ... }` block and before `Ok(())`, add:

```rust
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
```

Run: `cargo test` → **expected: all groups ok**, including `migrate_creates_schema_idempotently` (now version 2) and the new v2 test. The existing `schema_has_all_spec_columns` test must stay green (activities untouched).

**Commit:** `git add -A && git commit -m "feat(db): schema v2 — todos, notes + vec0 embedding tables"`

---

## Task 2 — DB module: todos + notes CRUD (`src/db/items.rs`)

**Files:** create `src/db/items.rs`; register in `src/db/mod.rs` (change `pub mod activities;` to `pub mod activities;\npub mod items;`).

This module mirrors `src/db/activities.rs` style exactly (same timestamp helpers, same chunked-mark-indexed pattern). Full file:

```rust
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
    let mut stmt =
        conn.prepare(&format!("SELECT {TODO_COLS} FROM todos WHERE id=?1"))?;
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
    let mut stmt =
        conn.prepare(&format!("SELECT {NOTE_COLS} FROM notes WHERE id=?1"))?;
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
```

**TDD — RED first.** Append this test module at the bottom of `src/db/items.rs`:

```rust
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
            .query_row("SELECT embedding_status FROM todos WHERE id=?1", [id], |r| r.get(0))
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
        set_todo_completed(&conn, id, true, at(12, 30)).unwrap();
        let t = get_todo_by_id(&conn, id).unwrap().unwrap();
        let stamp = t.completed_at.expect("completion must stamp a time");
        assert_eq!(stamp.format("%H:%M").to_string(), "12:30");
        // completing again overwrites with the latest stamp
        set_todo_completed(&conn, id, true, at(14, 0)).unwrap();
        let t = get_todo_by_id(&conn, id).unwrap().unwrap();
        assert_eq!(t.completed_at.unwrap().format("%H:%M").to_string(), "14:00");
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
            .query_row("SELECT COUNT(*) FROM todo_embeddings WHERE todo_id=?1", [id], |r| r.get(0))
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
            .query_row("SELECT embedding_status FROM notes WHERE id=?1", [id], |r| r.get(0))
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
```

Run: `cargo test items` → **expected: FAIL first** (won't compile until the file exists — that's the RED; if you created the file first, comment out the test module, run to see it fail on missing functions, then restore). Then ensure the implementation above is present → `cargo test` → **expected: all green**.

**Commit:** `git add -A && git commit -m "feat(db): items module — todo/note CRUD with embedding-lifecycle parity"`

---

## Task 3 — Generalize the embedding worker + search to three kinds

**File:** `src/embedding.rs`

Replace the imports line `use crate::db::activities;` with:

```rust
use crate::db::{activities, items::{self, Kind}};
```

Add above `process_pending` (replacing nothing — keep `f32s_to_bytes` and `model()` as-is):

```rust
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
```

Replace the whole existing `process_pending` with:

```rust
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
```

Replace the existing `search` function with (the old one is only used by the API handler, which Task 5 rewrites — delete it, no dead code):

```rust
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
```

Keep the existing tests (`f32s_to_bytes_roundtrip`, the `#[ignore]` model test). Add one more ignored end-to-end test at the bottom of the test module:

```rust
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
```

Run: `cargo test` → **expected: green** (the new e2e test is `#[ignore]`d; run it once manually later: `cargo test -- --ignored` — it downloads the model only if not cached; this machine already has it cached from prior runs).

**Commit:** `git add -A && git commit -m "feat(embedding): worker + search generalized to activities/todos/notes"`

---

## Task 4 — REST endpoints for todos and notes

**File:** `src/server/api.rs`

1. Change the routing import (line 7): `use axum::routing::{get, put};` → `use axum::routing::{delete, get, patch, post, put};`
2. Add the import: `use crate::db::items::{self, Kind};` (next to the existing `use crate::db::activities::{self, Activity};`)
3. Register routes in `router()` (after the `/api/activities/{id}` line):

```rust
        .route("/api/todos", get(list_todos).post(create_todo))
        .route("/api/todos/{id}", patch(set_todo_completed).delete(delete_todo))
        .route("/api/notes", get(list_notes).post(create_note))
        .route("/api/notes/{id}", put(update_note).delete(delete_note))
```

4. Add the JSON types + helpers + handlers (place after `update_activity`):

```rust
// ---- todos & notes (web-only feature; see src/db/items.rs) -------------------

#[derive(Serialize)]
pub struct TodoJson {
    pub id: i64,
    pub content: String,
    pub created_at: String,
    pub completed_at: Option<String>,
}

fn to_json_todo(t: &items::Todo) -> TodoJson {
    TodoJson {
        id: t.id,
        content: t.content.clone(),
        created_at: t.created_at.to_rfc3339(),
        completed_at: t.completed_at.map(|c| c.to_rfc3339()),
    }
}

#[derive(Serialize)]
pub struct NoteJson {
    pub id: i64,
    pub content: String,
    pub created_at: String,
    pub updated_at: Option<String>,
}

fn to_json_note(n: &items::Note) -> NoteJson {
    NoteJson {
        id: n.id,
        content: n.content.clone(),
        created_at: n.created_at.to_rfc3339(),
        updated_at: n.updated_at.map(|u| u.to_rfc3339()),
    }
}

#[derive(Deserialize)]
pub struct ContentPost {
    pub content: String,
}

#[derive(Deserialize)]
pub struct TodoPatch {
    pub completed: bool,
}

async fn list_todos(State(s): State<Arc<AppState>>) -> Response {
    let conn = s.db.lock().await;
    match items::list_todos(&conn) {
        Ok(rows) => Json(rows.iter().map(to_json_todo).collect::<Vec<_>>()).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn create_todo(State(s): State<Arc<AppState>>, Json(body): Json<ContentPost>) -> Response {
    let content = body.content.trim();
    if content.is_empty() {
        return (StatusCode::BAD_REQUEST, "content required".to_string()).into_response();
    }
    let conn = s.db.lock().await;
    match items::create_todo(&conn, content, chrono::Local::now()) {
        Ok(id) => match items::get_todo_by_id(&conn, id)? {
            Some(t) => (StatusCode::CREATED, Json(to_json_todo(&t))).into_response(),
            None => (StatusCode::INTERNAL_SERVER_ERROR, "insert vanished".to_string()).into_response(),
        },
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Toggle completion. completed=true stamps completed_at=now; false clears it.
async fn set_todo_completed(
    State(s): State<Arc<AppState>>,
    Path(id): Path<i64>,
    Json(body): Json<TodoPatch>,
) -> Response {
    let conn = s.db.lock().await;
    match items::set_todo_completed(&conn, id, body.completed, chrono::Local::now()) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn delete_todo(State(s): State<Arc<AppState>>, Path(id): Path<i64>) -> Response {
    let conn = s.db.lock().await;
    match items::delete_todo(&conn, id) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn list_notes(State(s): State<Arc<AppState>>) -> Response {
    let conn = s.db.lock().await;
    match items::list_notes(&conn) {
        Ok(rows) => Json(rows.iter().map(to_json_note).collect::<Vec<_>>()).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn create_note(State(s): State<Arc<AppState>>, Json(body): Json<ContentPost>) -> Response {
    let content = body.content.trim();
    if content.is_empty() {
        return (StatusCode::BAD_REQUEST, "content required".to_string()).into_response();
    }
    let conn = s.db.lock().await;
    match items::create_note(&conn, content, chrono::Local::now()) {
        Ok(id) => match items::get_note_by_id(&conn, id)? {
            Some(n) => (StatusCode::CREATED, Json(to_json_note(&n))).into_response(),
            None => (StatusCode::INTERNAL_SERVER_ERROR, "insert vanished".to_string()).into_response(),
        },
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn update_note(
    State(s): State<Arc<AppState>>,
    Path(id): Path<i64>,
    Json(body): Json<ContentPost>,
) -> Response {
    let content = body.content.trim();
    if content.is_empty() {
        return (StatusCode::BAD_REQUEST, "content required".to_string()).into_response();
    }
    let conn = s.db.lock().await;
    match items::update_note(&conn, id, content, chrono::Local::now()) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn delete_note(State(s): State<Arc<AppState>>, Path(id): Path<i64>) -> Response {
    let conn = s.db.lock().await;
    match items::delete_note(&conn, id) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}
```

**TDD — RED first.** In the `#[cfg(test)] mod tests` of `src/server/api.rs`:

(a) In `test_app()`, add the four new routes to the test Router (after the existing `.route(...)` lines, before `.with_state(...)`):

```rust
            .route("/api/todos", get(list_todos).post(create_todo))
            .route("/api/todos/{id}", patch(set_todo_completed).delete(delete_todo))
            .route("/api/notes", get(list_notes).post(create_note))
            .route("/api/notes/{id}", put(update_note).delete(delete_note))
```

(b) Add tests:

```rust
    #[tokio::test]
    async fn todo_create_complete_delete_via_api() {
        let app = test_app();
        // create
        let resp = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/todos")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"content":"ship the plan"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        let created = body_json(resp).await;
        let id = created["id"].as_i64().unwrap();
        assert!(created["completed_at"].is_null());
        assert!(created["created_at"].as_str().is_some());
        // list shows it
        let resp = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/todos")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body: Vec<serde_json::Value> =
            serde_json::from_slice(&to_bytes(resp.into_body(), usize::MAX).await.unwrap())
                .unwrap();
        assert_eq!(body.len(), 1);
        // complete -> 204, completed_at stamped
        let resp = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("PATCH")
                    .uri(format!("/api/todos/{id}"))
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"completed":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/todos")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body: Vec<serde_json::Value> =
            serde_json::from_slice(&to_bytes(resp.into_body(), usize::MAX).await.unwrap())
                .unwrap();
        assert!(
            body[0]["completed_at"].as_str().is_some(),
            "completed_at must be stamped on completion"
        );
        // delete -> 204, list empty again
        let resp = test_app_router_delete(&app, id).await;
        assert_eq!(resp, StatusCode::NO_CONTENT);
    }

    // helper: DELETE /api/todos/{id} against a running test app
    async fn test_app_router_delete(app: &Router, id: i64) -> StatusCode {
        let resp = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/todos/{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        resp.status()
    }

    #[tokio::test]
    async fn empty_content_rejected() {
        for uri in ["/api/todos", "/api/notes"] {
            let resp = test_app()
                .oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri(uri)
                        .header("content-type", "application/json")
                        .body(Body::from(r#"{"content":"   "}"#))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{uri} must reject empty");
        }
    }

    #[tokio::test]
    async fn note_edit_and_delete_via_api() {
        let app = test_app();
        let resp = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/notes")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"content":"idea: weekly review ritual"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        let created = body_json(resp).await;
        let id = created["id"].as_i64().unwrap();
        assert!(created["updated_at"].is_null());
        // edit -> 204, updated_at set
        let resp = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("PUT")
                    .uri(format!("/api/notes/{id}"))
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"content":"idea: weekly review, fridays"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/notes")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body: Vec<serde_json::Value> =
            serde_json::from_slice(&to_bytes(resp.into_body(), usize::MAX).await.unwrap())
                .unwrap();
        assert_eq!(body[0]["content"], "idea: weekly review, fridays");
        assert!(body[0]["updated_at"].as_str().is_some());
    }
```

Run: `cargo test` → **expected: FAIL** (routes/handlers missing → 404/405 or compile errors if you write tests before handlers). Implement steps 1–4 → `cargo test` → **expected: all green** (existing activity tests must stay green — they share `test_app()`).

**Commit:** `git add -A && git commit -m "feat(api): REST endpoints for todos and notes"`

---

## Task 5 — `/api/search` returns tagged results across all three kinds

**File:** `src/server/api.rs`

Replace `SearchResultJson` and the `search` handler:

```rust
#[derive(Serialize)]
pub struct SearchResultJson {
    pub kind: Kind, // "activity" | "todo" | "note" (serde lowercase)
    pub score: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity: Option<ActivityJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub todo: Option<TodoJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<NoteJson>,
}

/// spec §6.4 generalized: semantic search over activity descriptions, todos,
/// and notes. Results tagged by kind, best score first.
async fn search(State(s): State<Arc<AppState>>, Query(q): Query<SearchQuery>) -> Response {
    let st = s.clone();
    let query = q.q.clone();
    let limit = q.limit;
    let result = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<SearchResultJson>> {
        let conn = st.db.blocking_lock();
        let hits = crate::embedding::search_all(&conn, &query, limit)?;
        let mut out = Vec::new();
        for hit in hits {
            match hit.kind {
                Kind::Activity => {
                    if let Some(a) = activities::get_activity_by_id(&conn, hit.id)? {
                        out.push(SearchResultJson {
                            kind: hit.kind,
                            score: hit.score,
                            activity: Some(to_json(&a)),
                            todo: None,
                            note: None,
                        });
                    }
                }
                Kind::Todo => {
                    if let Some(t) = items::get_todo_by_id(&conn, hit.id)? {
                        out.push(SearchResultJson {
                            kind: hit.kind,
                            score: hit.score,
                            activity: None,
                            todo: Some(to_json_todo(&t)),
                            note: None,
                        });
                    }
                }
                Kind::Note => {
                    if let Some(n) = items::get_note_by_id(&conn, hit.id)? {
                        out.push(SearchResultJson {
                            kind: hit.kind,
                            score: hit.score,
                            activity: None,
                            todo: None,
                            note: Some(to_json_note(&n)),
                        });
                    }
                }
            }
        }
        Ok(out)
    })
    .await;
    match result {
        Ok(Ok(rows)) => Json(rows).into_response(),
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}
```

**This is a breaking response-shape change** — only `renderSearch` in app.js consumes it, and Task 8 updates that in the same branch. Keep Tasks 5–8 unpushed-until-green if you prefer atomicity; each still commits.

**TDD:** the model-dependent e2e test from Task 3 (`worker_and_search_cover_all_three_kinds`) covers the backend path when run with `--ignored`. Additionally add a shape test that doesn't need the model by asserting the JSON contract of the *other* endpoints is untouched (already covered) — for search itself, verification is the manual curl in Task 9 (this machine has the model cached).

Run: `cargo test` → green. Optional one-off: `cargo test -- --ignored embedding::tests::worker_and_search_cover_all_three_kinds` → **expected: ok** (model is cached locally).

**Commit:** `git add -A && git commit -m "feat(api): search returns tagged activity/todo/note hits"`

---

## Task 6 — Frontend: Todo + Notes pages (HTML + JS wiring)

**Files:** `src/frontend/index.html`, `src/frontend/app.js`

### index.html

1. Insert two tabs **between the Analytics tab and the Search tab** (keep existing tab order intact):

```html
      <button class="tab" data-view="todo">
        <span class="tab-name">Todo</span>
        <span class="tab-sub">Tasks &amp; checklists</span>
      </button>
      <button class="tab" data-view="notes">
        <span class="tab-name">Notes</span>
        <span class="tab-sub">Quick thoughts</span>
      </button>
```

2. Insert two views **before** `<div class="view" id="view-search">`:

```html
    <!-- Page · todo: add / complete / delete (web only) -->
    <div class="view" id="view-todo">
      <div class="page-head">
        <h2>Todo</h2>
        <span class="sec-note">completed items keep their add &amp; finish times</span>
      </div>
      <form class="add-form" id="todo-form">
        <input type="text" id="todo-input" placeholder="Add a todo…" autocomplete="off" maxlength="500">
        <button type="submit" class="primary">Add</button>
      </form>
      <section id="todo-list-sec">
        <div id="todo-list"></div>
      </section>
    </div>

    <!-- Page · notes -->
    <div class="view" id="view-notes">
      <div class="page-head">
        <h2>Notes</h2>
        <span class="sec-note">searchable with everything else</span>
      </div>
      <form class="add-form" id="note-form">
        <textarea id="note-input" rows="3" placeholder="Write a note…" maxlength="5000"></textarea>
        <button type="submit" class="primary">Save note</button>
      </form>
      <section id="notes-list-sec">
        <div id="notes-list"></div>
      </section>
    </div>
```

3. Update the search bar copy (inside `#view-search`):
   - `placeholder="Search activity descriptions"` → `placeholder="Search activities, todos &amp; notes"`
   - hint text `Type to search your activity history` → `Type to search activities, todos &amp; notes`

### app.js

1. Line 8: `const VIEWS = ["dashboard", "analytics", "search"];` → `const VIEWS = ["dashboard", "analytics", "todo", "notes", "search"];`
2. Update the file header comment (`3 pages` → `5 pages`).
3. In `showView()`, replace the dispatch tail:

```js
  if (name === "dashboard") loadDashboard();
  else if (name === "analytics") loadAnalytics();
  else if (name === "todo") loadTodos();
  else if (name === "notes") loadNotes();
  else $("#search-q").focus();
```

4. Add after `renderTodayList` (before the analytics section) — the two page loaders and mutations:

```js
// ---- page · todo ----------------------------------------------------------------
function fmtDateTime(iso) {
  return new Date(iso).toLocaleString(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
}

async function loadTodos() {
  const todos = await fetch("/api/todos").then((r) => r.json());
  const box = $("#todo-list");
  if (!Array.isArray(todos) || !todos.length) {
    box.innerHTML = '<div class="empty">No todos yet — add your first one above.</div>';
    return;
  }
  box.innerHTML = "";
  for (const t of todos) {
    const row = document.createElement("div");
    row.className = "todo-row" + (t.completed_at ? " done" : "");
    const cb = document.createElement("input");
    cb.type = "checkbox";
    cb.checked = !!t.completed_at;
    cb.title = t.completed_at ? "Reopen" : "Mark complete";
    cb.addEventListener("change", () => toggleTodo(t.id, cb.checked));
    const main = document.createElement("div");
    main.className = "todo-main";
    const meta = t.completed_at
      ? "added " + fmtDateTime(t.created_at) + " · completed " + fmtDateTime(t.completed_at) +
        " (took " + fmtDur((new Date(t.completed_at) - new Date(t.created_at)) / 60000) + ")"
      : "added " + fmtDateTime(t.created_at);
    main.innerHTML =
      '<div class="todo-text">' + escapeHtml(t.content) + "</div>" +
      '<div class="todo-meta">' + meta + "</div>";
    const del = document.createElement("button");
    del.className = "icon-btn";
    del.textContent = "×";
    del.title = "Delete todo";
    del.addEventListener("click", () => deleteTodo(t.id));
    row.appendChild(cb);
    row.appendChild(main);
    row.appendChild(del);
    box.appendChild(row);
  }
}

async function onAddTodo(e) {
  e.preventDefault();
  const input = $("#todo-input");
  const content = input.value.trim();
  if (!content) return;
  await fetch("/api/todos", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ content }),
  });
  input.value = "";
  loadTodos();
}
async function toggleTodo(id, completed) {
  await fetch("/api/todos/" + id, {
    method: "PATCH",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ completed }),
  });
  loadTodos();
}
async function deleteTodo(id) {
  await fetch("/api/todos/" + id, { method: "DELETE" });
  loadTodos();
}

// ---- page · notes ------------------------------------------------------------------
async function loadNotes() {
  const notes = await fetch("/api/notes").then((r) => r.json());
  const box = $("#notes-list");
  if (!Array.isArray(notes) || !notes.length) {
    box.innerHTML = '<div class="empty">No notes yet — write your first one above.</div>';
    return;
  }
  box.innerHTML = "";
  for (const n of notes) {
    const row = document.createElement("div");
    row.className = "note-row";
    const main = document.createElement("div");
    main.className = "note-main";
    const body = document.createElement("div");
    body.className = "note-body";
    body.textContent = n.content;
    const meta = document.createElement("div");
    meta.className = "note-meta";
    meta.textContent = "added " + fmtDateTime(n.created_at) + (n.updated_at ? " · edited " + fmtDateTime(n.updated_at) : "");
    main.appendChild(body);
    main.appendChild(meta);
    const actions = document.createElement("div");
    actions.className = "note-actions";
    const editBtn = document.createElement("button");
    editBtn.className = "icon-btn";
    editBtn.textContent = "✎";
    editBtn.title = "Edit note";
    editBtn.addEventListener("click", () => startNoteEdit(row, n));
    const delBtn = document.createElement("button");
    delBtn.className = "icon-btn";
    delBtn.textContent = "×";
    delBtn.title = "Delete note";
    delBtn.addEventListener("click", () => deleteNote(n.id));
    actions.appendChild(editBtn);
    actions.appendChild(delBtn);
    row.appendChild(main);
    row.appendChild(actions);
    box.appendChild(row);
  }
}

function startNoteEdit(row, n) {
  const body = row.querySelector(".note-body");
  const ta = document.createElement("textarea");
  ta.className = "note-edit";
  ta.rows = 3;
  ta.value = n.content;
  const save = document.createElement("button");
  save.className = "primary";
  save.textContent = "Save";
  save.addEventListener("click", async () => {
    const content = ta.value.trim();
    if (!content) return;
    await fetch("/api/notes/" + n.id, {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ content }),
    });
    loadNotes();
  });
  body.replaceWith(ta);
  row.querySelector(".note-actions").replaceChildren(save);
}

async function onAddNote(e) {
  e.preventDefault();
  const input = $("#note-input");
  const content = input.value.trim();
  if (!content) return;
  await fetch("/api/notes", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ content }),
  });
  input.value = "";
  loadNotes();
}
async function deleteNote(id) {
  await fetch("/api/notes/" + id, { method: "DELETE" });
  loadNotes();
}
```

5. In `init()`, add the form wiring (next to the `$("#search-q")` listener):

```js
  $("#todo-form").addEventListener("submit", onAddTodo);
  $("#note-form").addEventListener("submit", onAddNote);
```

**Verification (assets are compile-time embedded — rebuild + restart required):**

```bash
source ~/.cargo/env && cd /Users/mahes/Documents/Projects/PAT
cargo build --release 2>&1 | grep -cE '^error'          # expected: 0
./target/release/pat server stop; sleep 1
./target/release/pat server start --no-browser; sleep 3
curl -s http://127.0.0.1:3000/ | grep -c 'view-todo'    # expected: 1
curl -s http://127.0.0.1:3000/app.js | grep -c 'loadTodos'  # expected: >= 1
```

Then open `http://127.0.0.1:3000/?v=7#todo` — the Todo tab exists, the add form works, an added todo appears with "added …" meta. Same for `?v=7#notes` (add → edit ✎ → save → delete).

**Commit:** `git add -A && git commit -m "feat(dashboard): Todo and Notes pages"`

---

## Task 7 — CSS for the new pages

**File:** `src/frontend/style.css`

Append near the other component blocks (before the responsive media queries):

```css
/* ---------- todo & notes pages ---------- */
.add-form {
  display: flex;
  gap: 10px;
  margin-bottom: 18px;
  align-items: flex-start;
}
.add-form input,
.add-form textarea {
  flex: 1;
  margin-bottom: 0;
}
.add-form textarea {
  resize: vertical;
  min-height: 64px;
}
.todo-row,
.note-row {
  display: flex;
  align-items: flex-start;
  gap: 12px;
  padding: 12px 14px;
  background: var(--surface-2);
  border-radius: var(--radius);
  margin-bottom: 8px;
}
.todo-row input[type="checkbox"] {
  width: 18px;
  height: 18px;
  margin-top: 2px;
  accent-color: var(--accent);
  flex-shrink: 0;
}
.todo-main,
.note-main {
  flex: 1;
  min-width: 0;
}
.todo-text {
  font-weight: 500;
  word-break: break-word;
}
.todo-row.done .todo-text {
  text-decoration: line-through;
  color: var(--muted);
}
.todo-meta,
.note-meta {
  font-size: 12px;
  color: var(--faint);
  margin-top: 3px;
}
.note-body {
  white-space: pre-wrap;
  word-break: break-word;
}
.note-edit {
  width: 100%;
  margin-bottom: 6px;
}
.note-actions {
  display: flex;
  gap: 4px;
  flex-shrink: 0;
}
.icon-btn {
  background: none;
  border: none;
  color: var(--faint);
  font-size: 16px;
  line-height: 1;
  cursor: pointer;
  padding: 4px 8px;
  border-radius: 6px;
}
.icon-btn:hover {
  color: var(--danger);
  background: var(--surface);
}
```

Also, inside the existing `@media (max-width: 900px)` block, find `.tabs { flex-direction: row; margin-left: auto; }` and add wrapping so 5 tabs don't overflow narrow screens: `.tabs { flex-direction: row; margin-left: auto; flex-wrap: wrap; }`.

Rebuild + restart (same commands as Task 6), then visually check `?v=8#todo` / `?v=8#notes` in both light and dark mode (macOS: System Settings → Appearance, or the browser's `prefers-color-scheme` emulation). Rows should read as recessed panels (`--surface-2`) inside the raised tiles, checkboxes accent-tinted, done-todos struck through.

**Commit:** `git add -A && git commit -m "style(dashboard): todo/notes rows + mobile tab wrap"`

---

## Task 8 — Search results render all three kinds

**File:** `src/frontend/app.js` — replace `renderSearch` (and keep `scoreClass` as-is):

```js
function renderSearch(results) {
  $("#search-hint").style.display = "none";
  const box = $("#search-results");
  box.innerHTML = "";
  if (!results.length) {
    box.innerHTML = '<div class="empty">No matches — items may still be embedding (worker runs every 30s).</div>';
    return;
  }
  // Column header so every value has its own labeled column.
  const head = document.createElement("div");
  head.className = "search-head";
  head.innerHTML = "<span>Score</span><span>Kind</span><span>Content</span><span>When</span><span>Detail</span>";
  box.appendChild(head);
  for (const r of results) {
    let kindLabel, kindColor, content, when, detail, onClick;
    if (r.kind === "todo" && r.todo) {
      const t = r.todo;
      kindLabel = "Todo";
      kindColor = "var(--accent)";
      content = t.content;
      when = fmtDateTime(t.created_at);
      detail = t.completed_at ? "done " + fmtDateTime(t.completed_at) : "open";
      onClick = () => showView("todo");
    } else if (r.kind === "note" && r.note) {
      const n = r.note;
      kindLabel = "Note";
      kindColor = "#b07ce8";
      content = n.content;
      when = fmtDateTime(n.created_at);
      detail = n.updated_at ? "edited" : "—";
      onClick = () => showView("notes");
    } else {
      const a = r.activity;
      kindLabel = escapeHtml(a.category);
      kindColor = colorFor(a.category);
      content = a.description || "(no description)";
      when = new Date(a.start_time).toLocaleString(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
      detail = a.participants.length ? escapeHtml(a.participants.join(", ")) : "—";
      onClick = () => openEditor(a);
    }
    const row = document.createElement("div");
    row.className = "search-row";
    // Reuse the existing cell-cat class so no CSS changes are needed.
    row.innerHTML =
      '<span class="score-pill ' + scoreClass(r.score) + '">' + r.score.toFixed(2) + "</span>" +
      '<span class="cell-cat"><span class="dot" style="background:' + kindColor + '"></span>' + kindLabel + "</span>" +
      '<span class="cell-desc">' + escapeHtml(content) + "</span>" +
      '<span class="cell-when">' + when + "</span>" +
      '<span class="cell-with">' + detail + "</span>";
    row.addEventListener("click", onClick);
    box.appendChild(row);
  }
}
```

Notes for the implementer:
- `fmtDateTime` comes from Task 6 (same file) — no duplicate definition.
- Activity rows keep click-to-edit (`openEditor`); todo rows jump to `#todo`, note rows to `#notes`.
- The `.search-head` grid in style.css has 5 columns already — labels change text only, no CSS change.

Rebuild + restart, then verify end-to-end (model is cached on this machine):

```bash
# create searchable items via the API
curl -s -X POST http://127.0.0.1:3000/api/todos -H 'content-type: application/json' \
  -d '{"content":"refactor the billing module"}'
curl -s -X POST http://127.0.0.1:3000/api/notes -H 'content-type: application/json' \
  -d '{"content":"ideas for the billing module refactor"}'
# wait for the 30s worker tick, then search:
sleep 35
curl -s 'http://127.0.0.1:3000/api/search?q=refactor+the+billing+module&limit=10'
```

**Expected:** a JSON array containing hits with `"kind":"todo"` and `"kind":"note"` (plus any activity hits), each with `"score"` and exactly one of `activity`/`todo`/`note`. In the browser at `?v=9#search`, typing "billing" shows Todo/Note rows with their kind labels; clicking a todo row lands on the Todo page.

**Commit:** `git add -A && git commit -m "feat(dashboard): search results tagged activity/todo/note"`

---

## Task 9 — Full verification pass + docs touch

1. **Back up the live DB before the first run of the new binary against it** (migration is additive and idempotent, but insure anyway):

```bash
cp "$HOME/Library/Application Support/pat/pat.db" "$HOME/Desktop/pat-pre-v2-backup.db"
```

2. `cargo build --release` (0 errors) and `cargo test` (all groups ok; note the new test count vs. the old baseline of 4 groups).
3. `./target/release/pat server stop && ./target/release/pat server start --no-browser`
4. Served-bytes checks (per repo convention — assets are compile-time embedded):

```bash
curl -s http://127.0.0.1:3000/style.css | grep -c 'todo-row'   # >= 1
curl -s http://127.0.0.1:3000/app.js | grep -c 'search_all\|loadNotes'  # >= 1
curl -sI http://127.0.0.1:3000/style.css | grep -i cache       # no-store
```

5. Manual browser pass at `http://127.0.0.1:3000/?v=10`: all 5 tabs render; todo add/complete/reopen/delete stamps and clears times (check the meta line); note add/edit/delete; search returns mixed kinds; both light and dark themes; narrow window (mobile top-bar variant) doesn't overflow with 5 tabs.
6. **Docs (small):** in `README.md`, find the web-dashboard section and add: "The dashboard also has **Todo** and **Notes** pages (web-only): todos log their add and completion times; both are covered by semantic search. REST: `GET/POST /api/todos`, `PATCH/DELETE /api/todos/{id}`, `GET/POST /api/notes`, `PUT/DELETE /api/notes/{id}`; `/api/search` results are tagged `activity|todo|note`." Keep it to 2–3 sentences.
7. Final commit: `git add -A && git commit -m "docs: readme — todo/notes pages and endpoints"` (skip if the tree is already clean).

---

## Tests / validation summary

- **TDD per backend task:** RED (failing test run shown) → GREEN (implementation) → commit. Tasks 1, 2, 4 follow this strictly; Tasks 3 and 5's model-dependent paths use the repo's established `#[ignore]` convention + `cargo test -- --ignored` once.
- **Invariant tests that matter most:** `delete_todo_removes_embedding_row` (no orphan vectors), `complete_stamps_time_reopen_clears_it` (the user's core requirement), `note_crud_and_update_resets_embedding` (re-embedding lifecycle).
- **No JS test infrastructure exists** (vanilla JS, no package.json) — frontend verification is rebuild + restart + served-bytes grep + manual browser pass, matching how every prior dashboard change was verified.
- **Regression guard:** the existing 4 test groups + `tests/cli_parse.rs` must stay green untouched; TUI/CLI/config files must show zero diffs at the end (`git diff --stat` against the pre-work commit should list only `src/db/*`, `src/embedding.rs`, `src/server/api.rs`, `src/frontend/*`, `README.md`).

## Risks, tradeoffs, open questions

1. **Orphan vec0 rows** if delete cleanup is skipped — explicitly implemented + tested in `delete_todo`/`delete_note`. Don't "simplify" it away.
2. **Search latency for new items:** a newly added todo/note is only searchable after the worker's next 30 s tick (same as activities today). The UI hint copy already communicates this; no change needed.
3. **`completed_at` overwrite semantics:** re-completing a reopened todo stamps the *latest* completion time (earlier stamp lost). If the user later wants completion history, that's a follow-up table (`todo_completions`), not a change to this design.
4. **Migration on the live DB:** additive, `IF NOT EXISTS`, WAL — safe; the TUI process also runs migrations when it opens the DB (harmless, idempotent). Backup step in Task 9 covers the paranoid case.
5. **Breaking `/api/search` shape:** only the bundled frontend consumes it; Tasks 5 and 8 must land together before the user relies on search.
6. **Five tabs on mobile:** wrap rule added in Task 7, but visual check at ~375px is on the manual list.
7. **Out of scope (deliberate YAGNI):** todo priorities/due dates/recurring, note tags/folders, FTS5 keyword search alongside vectors, search filters by kind. Easy follow-ups if the user asks.
8. **Open question for the user (non-blocking):** should completed todos eventually sink out of the Todo page into an "archive" view, or stay listed (current plan: stay, sorted last)? Current behavior is reversible either way.