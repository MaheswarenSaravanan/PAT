// spec §3/§5: activity queries & mutations implementing the day/session rules.
// Decisions D1–D6 (see plan): end updates the open activity (no end row);
// new activity closes the previous one only if same local day; cross-day open
// rows are left for startup recovery.
use anyhow::Result;
use chrono::{DateTime, Datelike, Local};
use rusqlite::Connection;

#[derive(Debug, Clone)]
pub struct Activity {
    pub id: i64,
    pub category: String,
    pub participants: Vec<String>,
    pub description: Option<String>,
    pub start_time: DateTime<Local>,
    pub end_time: Option<DateTime<Local>>,
    pub is_day_start: bool,
    pub is_day_end: bool,
}

const COLS: &str =
    "id, year, month, category, participants, description, start_time, end_time, is_day_start, is_day_end";

fn parse_local(s: &str) -> DateTime<Local> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Local))
        .unwrap_or_else(|_| DateTime::from_timestamp(0, 0).unwrap().into())
}

fn row_to_activity(row: &rusqlite::Row) -> rusqlite::Result<Activity> {
    let participants: String = row.get(4)?;
    Ok(Activity {
        id: row.get(0)?,
        category: row.get(3)?,
        participants: participants
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        description: row.get(5)?,
        start_time: parse_local(&row.get::<_, String>(6)?),
        end_time: row
            .get::<_, Option<String>>(7)?
            .map(|s| parse_local(&s)),
        is_day_start: row.get::<_, i64>(8)? != 0,
        is_day_end: row.get::<_, i64>(9)? != 0,
    })
}

/// Insert a new activity.
/// D3: closes the most recent open activity ONLY if it starts on the same local
/// date as `start`. D4: is_day_start=1 when this is the first activity of the date.
pub fn insert_activity(
    conn: &Connection,
    category: &str,
    participants: &str,
    description: Option<&str>,
    start: DateTime<Local>,
) -> Result<i64> {
    let start_iso = start.to_rfc3339();
    let today = start_iso[..10].to_string();
    if let Some(open_id) = most_recent_open(conn)? {
        let open_start: String =
            conn.query_row("SELECT start_time FROM activities WHERE id=?1", [open_id], |r| r.get(0))?;
        if open_start[..10] == today {
            conn.execute(
                "UPDATE activities SET end_time=?2 WHERE id=?1",
                rusqlite::params![open_id, start_iso],
            )?;
        }
    }
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM activities WHERE substr(start_time,1,10)=?1",
        [&today],
        |r| r.get(0),
    )?;
    conn.execute(
        "INSERT INTO activities (year, month, category, participants, description, start_time, is_day_start, embedding_status)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'pending')",
        rusqlite::params![
            start.year(),
            start.month(),
            category,
            participants.trim(),
            description,
            start_iso,
            (count == 0) as i64
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn most_recent_open(conn: &Connection) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT id FROM activities WHERE end_time IS NULL ORDER BY id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .ok())
}

/// D1: close the day — update the open activity (same local day) with end_time
/// and is_day_end=1. Returns false when nothing is open.
pub fn end_day(conn: &Connection, now: DateTime<Local>) -> Result<bool> {
    let now_iso = now.to_rfc3339();
    if let Some(id) = most_recent_open(conn)? {
        let start: String =
            conn.query_row("SELECT start_time FROM activities WHERE id=?1", [id], |r| r.get(0))?;
        if start[..10] == now_iso[..10] {
            conn.execute(
                "UPDATE activities SET end_time=?2, is_day_end=1 WHERE id=?1",
                rusqlite::params![id, now_iso],
            )?;
            return Ok(true);
        }
    }
    Ok(false)
}

/// spec §3.A.1: most recent open activity from a previous day (recovery flow).
pub fn unfinished_previous_day(conn: &Connection, today: &str) -> Result<Option<Activity>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLS} FROM activities WHERE end_time IS NULL AND substr(start_time,1,10) < ?1 ORDER BY id DESC LIMIT 1"
    ))?;
    let mut rows = stmt.query_map([today], row_to_activity)?;
    Ok(rows.next().transpose()?)
}

/// spec §3.A.2 / D6: latest activity today whose description is NULL/empty.
pub fn latest_today_without_description(conn: &Connection, today: &str) -> Result<Option<Activity>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLS} FROM activities WHERE substr(start_time,1,10)=?1 AND (description IS NULL OR description='') ORDER BY start_time DESC LIMIT 1"
    ))?;
    let mut rows = stmt.query_map([today], row_to_activity)?;
    Ok(rows.next().transpose()?)
}

pub fn update_description(conn: &Connection, id: i64, description: &str) -> Result<()> {
    conn.execute(
        "UPDATE activities SET description=?2 WHERE id=?1",
        rusqlite::params![id, description],
    )?;
    conn.execute(
        "UPDATE activities SET embedding_status='pending' WHERE id=?1",
        [id],
    )?;
    Ok(())
}

/// Set an explicit end time (recovery flow, D5).
pub fn set_end_time(conn: &Connection, id: i64, end: DateTime<Local>) -> Result<()> {
    conn.execute(
        "UPDATE activities SET end_time=?2 WHERE id=?1",
        rusqlite::params![id, end.to_rfc3339()],
    )?;
    Ok(())
}

pub fn count_today(conn: &Connection, today: &str) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM activities WHERE substr(start_time,1,10)=?1",
        [today],
        |r| r.get(0),
    )?)
}

/// All activities whose start date falls in [from, to] (inclusive, "YYYY-MM-DD"), oldest first.
pub fn list_between(conn: &Connection, from: &str, to: &str) -> Result<Vec<Activity>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLS} FROM activities WHERE substr(start_time,1,10) BETWEEN ?1 AND ?2 ORDER BY start_time ASC"
    ))?;
    let rows = stmt.query_map([from, to], row_to_activity)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn get_activity_by_id(conn: &Connection, id: i64) -> Result<Option<Activity>> {
    let mut stmt =
        conn.prepare(&format!("SELECT {COLS} FROM activities WHERE id=?1"))?;
    let mut rows = stmt.query_map([id], row_to_activity)?;
    Ok(rows.next().transpose()?)
}

/// Distinct participant names ever used (spec §3.B.2 autocomplete source).
/// Dedupe is case-insensitive so naming stays consistent for analytics; the
/// first-seen spelling wins. Result sorted case-insensitively.
pub fn distinct_participants(conn: &Connection) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT participants FROM activities WHERE participants != '' ORDER BY id",
    )?;
    let mut out: Vec<String> = Vec::new();
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    for row in rows {
        for name in row?.split(',') {
            let n = name.trim();
            if n.is_empty() {
                continue;
            }
            if !out.iter().any(|existing| existing.to_lowercase() == n.to_lowercase()) {
                out.push(n.to_string());
            }
        }
    }
    out.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()));
    Ok(out)
}

/// spec §6.5 independent editor: update any subset of fields; no cascading.
#[derive(Default)]
pub struct ActivityUpdate {
    pub category: Option<String>,
    pub participants: Option<String>,
    pub description: Option<String>,
    pub start_time: Option<DateTime<Local>>,
    /// Some(None) = clear end_time; Some(Some(s)) = set; None = leave untouched.
    pub end_time: Option<Option<String>>,
}

pub fn update_activity(conn: &Connection, id: i64, u: &ActivityUpdate) -> Result<()> {
    let mut sets: Vec<String> = Vec::new();
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
    if let Some(v) = &u.category {
        params.push(Box::new(v.clone()));
        sets.push(format!("category=?{}", params.len()));
    }
    if let Some(v) = &u.participants {
        params.push(Box::new(v.clone()));
        sets.push(format!("participants=?{}", params.len()));
    }
    if let Some(v) = &u.description {
        params.push(Box::new(v.clone()));
        sets.push(format!("description=?{}", params.len()));
    }
    if let Some(v) = &u.start_time {
        params.push(Box::new(v.to_rfc3339()));
        sets.push(format!("start_time=?{}", params.len()));
        // keep partition columns in sync (spec §5.A)
        params.push(Box::new(v.year() as i64));
        sets.push(format!("year=?{}", params.len()));
        params.push(Box::new(v.month() as i64));
        sets.push(format!("month=?{}", params.len()));
    }
    match &u.end_time {
        Some(None) => sets.push("end_time=NULL".to_string()),
        Some(Some(v)) => {
            params.push(Box::new(v.clone()));
            sets.push(format!("end_time=?{}", params.len()));
        }
        None => {}
    }
    if sets.is_empty() {
        return Ok(());
    }
    params.push(Box::new(id));
    let sql = format!("UPDATE activities SET {} WHERE id=?{}", sets.join(", "), params.len());
    let refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|p| p.as_ref()).collect();
    conn.execute(&sql, refs.as_slice())?;
    // description edits must be re-embedded (spec §5.C)
    if u.description.is_some() || u.start_time.is_some() {
        conn.execute(
            "UPDATE activities SET embedding_status='pending' WHERE id=?1",
            [id],
        )?;
    }
    Ok(())
}

/// Pending-embedding ids + texts (used by the server worker, spec §5.C).
pub fn pending_descriptions(conn: &Connection) -> Result<Vec<(i64, String)>> {
    let mut stmt = conn.prepare(
        "SELECT id, description FROM activities WHERE embedding_status='pending' AND description IS NOT NULL AND description != ''",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn mark_indexed(conn: &Connection, ids: &[i64]) -> Result<()> {
    for chunk in ids.chunks(500) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        conn.execute(
            &format!("UPDATE activities SET embedding_status='indexed' WHERE id IN ({placeholders})"),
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

    // Deterministic test times: build in UTC, convert to Local. For the
    // 09:00–18:00 UTC window used here, any timezone from UTC-8..UTC+14 keeps
    // the same calendar day, so date assertions are host-TZ independent.
    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Local> {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap().into()
    }

    #[test]
    fn insert_sets_year_month_and_day_start() {
        // spec §5.A/§3.A.3: partition columns + first activity of day starts it
        let conn = mem_db();
        let id = insert_activity(&conn, "work", "", None, at(2026, 12, 17, 9, 0)).unwrap();
        let (year, month, is_day_start): (i64, i64, i64) = conn
            .query_row(
                "SELECT year, month, is_day_start FROM activities WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!((year, month, is_day_start), (2026, 12, 1));
    }

    #[test]
    fn second_activity_same_day_closes_previous_and_is_not_day_start() {
        // spec §3.B.4 + D3/D4
        let conn = mem_db();
        let a = insert_activity(&conn, "work", "", None, at(2026, 12, 17, 9, 0)).unwrap();
        let b =
            insert_activity(&conn, "call", "Alice", Some("quick sync"), at(2026, 12, 17, 10, 30))
                .unwrap();
        let end_a: Option<String> = conn
            .query_row("SELECT end_time FROM activities WHERE id=?1", [a], |r| r.get(0))
            .unwrap();
        assert!(end_a.is_some(), "previous activity must be closed");
        let (istart_b,): (i64,) = conn
            .query_row("SELECT is_day_start FROM activities WHERE id=?1", [b], |r| Ok((r.get(0)?,)))
            .unwrap();
        assert_eq!(istart_b, 0);
        let (p, d): (String, Option<String>) = conn
            .query_row(
                "SELECT participants, description FROM activities WHERE id=?1",
                [b],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(p, "Alice");
        assert_eq!(d.as_deref(), Some("quick sync"));
    }

    #[test]
    fn cross_day_open_activity_is_not_closed_by_new_day() {
        // D3: yesterday's open row stays open for the recovery flow.
        // Today's new activity is (correctly) itself open — it has no end yet.
        let conn = mem_db();
        insert_activity(&conn, "work", "", None, at(2026, 12, 17, 17, 30)).unwrap();
        insert_activity(&conn, "work", "", None, at(2026, 12, 18, 9, 0)).unwrap();
        let open: Vec<i64> = conn
            .prepare("SELECT id FROM activities WHERE end_time IS NULL ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(
            open,
            vec![1, 2],
            "yesterday's row must stay open (recovery) alongside today's active row"
        );
        let end1: Option<String> = conn
            .query_row("SELECT end_time FROM activities WHERE id=1", [], |r| r.get(0))
            .unwrap();
        assert!(end1.is_none(), "yesterday's session was NOT closed by today's insert");
    }

    #[test]
    fn end_day_closes_open_activity_and_flags_it() {
        // spec §3.B.1 built-in end + D1
        let conn = mem_db();
        insert_activity(&conn, "work", "", None, at(2026, 12, 17, 9, 0)).unwrap();
        assert!(end_day(&conn, at(2026, 12, 17, 18, 0)).unwrap());
        let (end, ide): (Option<String>, i64) = conn
            .query_row("SELECT end_time, is_day_end FROM activities WHERE id=1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert!(end.is_some());
        assert_eq!(ide, 1);
        assert!(!end_day(&conn, at(2026, 12, 17, 19, 0)).unwrap(), "nothing left to end");
    }

    #[test]
    fn end_day_closes_todays_session_not_yesterdays() {
        // D1+D3: ending today closes TODAY's session (the most recent open row);
        // yesterday's unfinished row stays open for the recovery flow.
        let conn = mem_db();
        insert_activity(&conn, "work", "", None, at(2026, 12, 17, 17, 30)).unwrap(); // left open
        insert_activity(&conn, "work", "", None, at(2026, 12, 18, 9, 0)).unwrap();
        assert!(end_day(&conn, at(2026, 12, 18, 18, 0)).unwrap());
        let (end2, ide2): (Option<String>, i64) = conn
            .query_row("SELECT end_time, is_day_end FROM activities WHERE id=2", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert!(end2.is_some(), "today's session must be closed");
        assert_eq!(ide2, 1);
        let open: Vec<i64> = conn
            .prepare("SELECT id FROM activities WHERE end_time IS NULL ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(open, vec![1], "yesterday's unfinished row stays for recovery");
    }

    #[test]
    fn single_activity_model_holds() {
        // spec §1: at most one open activity per same-day sequence
        let conn = mem_db();
        insert_activity(&conn, "work", "", None, at(2026, 12, 17, 9, 0)).unwrap();
        insert_activity(&conn, "call", "", None, at(2026, 12, 17, 10, 0)).unwrap();
        insert_activity(&conn, "gym", "", None, at(2026, 12, 17, 17, 0)).unwrap();
        let open: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM activities WHERE end_time IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(open, 1);
        end_day(&conn, at(2026, 12, 17, 18, 0)).unwrap();
        let open: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM activities WHERE end_time IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(open, 0);
    }

    #[test]
    fn unfinished_previous_day_detection() {
        // spec §3.A.1
        let conn = mem_db();
        insert_activity(&conn, "work", "", None, at(2026, 12, 17, 17, 30)).unwrap();
        let found = unfinished_previous_day(&conn, "2026-12-18").unwrap();
        assert!(found.is_some());
        assert_eq!(found.unwrap().category, "work");
        assert!(unfinished_previous_day(&conn, "2026-12-17").unwrap().is_none());
    }

    #[test]
    fn latest_today_without_description_detection() {
        // spec §3.A.2 / D6
        let conn = mem_db();
        let today = "2026-12-18";
        insert_activity(&conn, "call", "", Some("had a note"), at(2026, 12, 18, 9, 0)).unwrap();
        assert!(latest_today_without_description(&conn, today).unwrap().is_none());
        insert_activity(&conn, "work", "", None, at(2026, 12, 18, 10, 0)).unwrap();
        let act = latest_today_without_description(&conn, today).unwrap().unwrap();
        assert_eq!(act.category, "work");
    }

    #[test]
    fn update_description_marks_pending_again() {
        let conn = mem_db();
        let id = insert_activity(&conn, "call", "", None, at(2026, 12, 18, 9, 0)).unwrap();
        conn.execute(
            "UPDATE activities SET embedding_status='indexed' WHERE id=?1",
            [id],
        )
        .unwrap();
        update_description(&conn, id, "backfilled note").unwrap();
        let status: String = conn
            .query_row("SELECT embedding_status FROM activities WHERE id=?1", [id], |r| r.get(0))
            .unwrap();
        assert_eq!(status, "pending");
    }

    #[test]
    fn list_between_orders_and_includes_range() {
        let conn = mem_db();
        insert_activity(&conn, "work", "", None, at(2026, 12, 16, 9, 0)).unwrap();
        insert_activity(&conn, "call", "", None, at(2026, 12, 17, 9, 0)).unwrap();
        insert_activity(&conn, "gym", "", None, at(2026, 12, 18, 9, 0)).unwrap();
        let rows = list_between(&conn, "2026-12-17", "2026-12-18").unwrap();
        let cats: Vec<&str> = rows.iter().map(|a| a.category.as_str()).collect();
        assert_eq!(cats, vec!["call", "gym"]);
    }

    #[test]
    fn distinct_participants_splits_dedupes_case_insensitively() {
        // spec §3.B.2: consistent naming for analytics — "alice" merges into "Alice"
        let conn = mem_db();
        insert_activity(&conn, "call", "Alice, Bob", None, at(2026, 12, 17, 9, 0)).unwrap();
        insert_activity(&conn, "meeting", "alice, Carol", None, at(2026, 12, 17, 10, 0)).unwrap();
        let names = distinct_participants(&conn).unwrap();
        assert_eq!(names, vec!["Alice", "Bob", "Carol"]);
    }

    #[test]
    fn update_activity_changes_fields_and_resets_embedding() {
        // spec §6.5: independent edits
        let conn = mem_db();
        let id = insert_activity(&conn, "work", "Alice", Some("old"), at(2026, 12, 17, 9, 0))
            .unwrap();
        conn.execute(
            "UPDATE activities SET embedding_status='indexed' WHERE id=?1",
            [id],
        )
        .unwrap();
        let u = ActivityUpdate {
            description: Some("new note".to_string()),
            participants: Some("Alice, Dave".to_string()),
            ..Default::default()
        };
        update_activity(&conn, id, &u).unwrap();
        let (d, p, status): (Option<String>, String, String) = conn
            .query_row(
                "SELECT description, participants, embedding_status FROM activities WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(d.as_deref(), Some("new note"));
        assert_eq!(p, "Alice, Dave");
        assert_eq!(status, "pending");
        // category untouched
        let cat: String = conn
            .query_row("SELECT category FROM activities WHERE id=?1", [id], |r| r.get(0))
            .unwrap();
        assert_eq!(cat, "work");
    }

    #[test]
    fn update_activity_can_clear_end_time() {
        let conn = mem_db();
        let id = insert_activity(&conn, "work", "", None, at(2026, 12, 17, 9, 0)).unwrap();
        end_day(&conn, at(2026, 12, 17, 18, 0)).unwrap();
        update_activity(
            &conn,
            id,
            &ActivityUpdate {
                end_time: Some(None),
                ..Default::default()
            },
        )
        .unwrap();
        let end: Option<String> = conn
            .query_row("SELECT end_time FROM activities WHERE id=?1", [id], |r| r.get(0))
            .unwrap();
        assert!(end.is_none());
    }

    #[test]
    fn pending_descriptions_skips_empty_and_indexed() {
        let conn = mem_db();
        insert_activity(&conn, "call", "", None, at(2026, 12, 17, 9, 0)).unwrap(); // no desc
        insert_activity(&conn, "work", "", Some("note"), at(2026, 12, 17, 10, 0)).unwrap();
        let pending = pending_descriptions(&conn).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].1, "note");
    }
}
