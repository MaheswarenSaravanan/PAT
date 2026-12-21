// spec §6: Web dashboard REST API + embedded frontend (single binary, §7).
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, patch, put};
use axum::{Json, Router};
use rust_embed::RustEmbed;
use serde::{Deserialize, Serialize};

use super::AppState;
use crate::config::RESERVED_CATEGORIES;
use crate::db::activities::{self, Activity};
use crate::db::items::{self, Kind};

#[derive(RustEmbed)]
#[folder = "src/frontend"]
struct Assets;

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/style.css", get(css_asset))
        .route("/app.js", get(js_asset))
        .route("/star-border.js", get(star_border_asset))
        .route("/api/activities", get(list_activities))
        .route("/api/activities/{id}", put(update_activity))
        .route("/api/todos", get(list_todos).post(create_todo))
        .route("/api/todos/{id}", patch(set_todo_completed).delete(delete_todo))
        .route("/api/notes", get(list_notes).post(create_note))
        .route("/api/notes/{id}", put(update_note).delete(delete_note))
        .route("/api/categories", get(list_categories))
        .route("/api/participants", get(list_participants))
        .route("/api/stats", get(stats))
        .route("/api/collaborators", get(collaborators))
        .route("/api/search", get(search))
        .with_state(state)
}

fn asset(path: &'static str, mime: &'static str) -> Response {
    match Assets::get(path) {
        Some(f) => (
            [
                (header::CONTENT_TYPE, mime),
                // Local-first app: assets are tiny and change with every binary
                // update, so never let a browser serve a stale cached copy.
                (header::CACHE_CONTROL, "no-store"),
            ],
            f.data.into_owned(),
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn css_asset() -> Response {
    asset("style.css", "text/css")
}
async fn js_asset() -> Response {
    asset("app.js", "application/javascript")
}
async fn star_border_asset() -> Response {
    asset("star-border.js", "application/javascript")
}

async fn index() -> Response {
    match Assets::get("index.html") {
        Some(f) => (
            [(header::CACHE_CONTROL, "no-store")],
            Html(String::from_utf8_lossy(&f.data).to_string()),
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

#[derive(Deserialize)]
pub struct RangeQuery {
    pub from: String,
    pub to: String,
}

#[derive(Serialize)]
pub struct ActivityJson {
    pub id: i64,
    pub category: String,
    pub participants: Vec<String>,
    pub description: Option<String>,
    pub start_time: String,
    pub end_time: Option<String>,
    pub is_day_start: bool,
    pub is_day_end: bool,
}

fn to_json(a: &Activity) -> ActivityJson {
    ActivityJson {
        id: a.id,
        category: a.category.clone(),
        participants: a.participants.clone(),
        description: a.description.clone(),
        start_time: a.start_time.to_rfc3339(),
        end_time: a.end_time.map(|t| t.to_rfc3339()),
        is_day_start: a.is_day_start,
        is_day_end: a.is_day_end,
    }
}

/// spec §6.1: activities in a date range for the timeline.
async fn list_activities(
    State(s): State<Arc<AppState>>,
    Query(q): Query<RangeQuery>,
) -> Response {
    let conn = s.db.lock().await;
    match activities::list_between(&conn, &q.from, &q.to) {
        Ok(rows) => Json(rows.iter().map(to_json).collect::<Vec<_>>()).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub struct ActivityPut {
    pub category: Option<String>,
    pub participants: Option<String>,
    pub description: Option<String>,
    pub start_time: Option<String>,
    /// absent = untouched; null or "" = clear; string = set.
    pub end_time: Option<Option<String>>,
}

/// spec §6.5: independent activity editor; no cascading edits.
async fn update_activity(
    State(s): State<Arc<AppState>>,
    Path(id): Path<i64>,
    Json(body): Json<ActivityPut>,
) -> Response {
    if let Some(c) = &body.category {
        if c.trim().is_empty() {
            // an empty category would silently wipe the field (the editor's
            // empty-select bug did exactly this) — refuse instead
            return (StatusCode::BAD_REQUEST, "category cannot be empty".to_string()).into_response();
        }
        if RESERVED_CATEGORIES.contains(&c.as_str()) {
            return (StatusCode::BAD_REQUEST, "category reserved".to_string()).into_response();
        }
    }
    let mut u = activities::ActivityUpdate {
        category: body.category,
        participants: body.participants,
        description: body.description,
        ..Default::default()
    };
    if let Some(st) = &body.start_time {
        match chrono::DateTime::parse_from_rfc3339(st) {
            Ok(dt) => u.start_time = Some(dt.with_timezone(&chrono::Local)),
            Err(_) => {
                return (StatusCode::BAD_REQUEST, "invalid start_time (need RFC-3339)".to_string())
                    .into_response()
            }
        }
    }
    match &body.end_time {
        Some(None) => u.end_time = Some(None), // JSON null = clear
        Some(Some(v)) if v.trim().is_empty() => u.end_time = Some(None), // "" = clear
        Some(Some(v)) => match chrono::DateTime::parse_from_rfc3339(v) {
            Ok(dt) => {
                let end = dt.with_timezone(&chrono::Local);
                if let Some(start) = u.start_time && end < start {
                    return (StatusCode::BAD_REQUEST, "end_time before start_time".to_string())
                        .into_response();
                }
                u.end_time = Some(Some(v.clone()));
            }
            Err(_) => {
                return (StatusCode::BAD_REQUEST, "invalid end_time (need RFC-3339)".to_string())
                    .into_response()
            }
        },
        None => {} // absent: untouched
    }
    let conn = s.db.lock().await;
    match activities::update_activity(&conn, id, &u) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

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
        Ok(id) => match items::get_todo_by_id(&conn, id) {
            Ok(Some(t)) => (StatusCode::CREATED, Json(to_json_todo(&t))).into_response(),
            _ => (StatusCode::INTERNAL_SERVER_ERROR, "insert vanished".to_string()).into_response(),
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
        Ok(id) => match items::get_note_by_id(&conn, id) {
            Ok(Some(n)) => (StatusCode::CREATED, Json(to_json_note(&n))).into_response(),
            _ => (StatusCode::INTERNAL_SERVER_ERROR, "insert vanished".to_string()).into_response(),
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

async fn list_categories(State(s): State<Arc<AppState>>) -> Response {
    // serde's Arc Serialize impl needs the "rc" feature; clone the inner Vec
    Json(s.categories.as_ref().clone()).into_response()
}

async fn list_participants(State(s): State<Arc<AppState>>) -> Response {
    let conn = s.db.lock().await;
    Json(activities::distinct_participants(&conn).unwrap_or_default()).into_response()
}

#[derive(Serialize)]
pub struct StatsJson {
    pub total_minutes: i64,
    pub by_category: Vec<(String, i64)>,
}

/// spec §6.2: total hours + category breakdown (D8: only closed activities).
async fn stats(State(s): State<Arc<AppState>>, Query(q): Query<RangeQuery>) -> Response {
    let conn = s.db.lock().await;
    let rows = activities::list_between(&conn, &q.from, &q.to).unwrap_or_default();
    let mut by_category: Vec<(String, i64)> = Vec::new();
    let mut total = 0i64;
    for a in &rows {
        if let Some(end) = a.end_time {
            let mins = ((end - a.start_time).num_seconds() / 60).max(0);
            total += mins;
            match by_category.iter_mut().find(|(c, _)| c == &a.category) {
                Some(e) => e.1 += mins,
                None => by_category.push((a.category.clone(), mins)),
            }
        }
    }
    Json(StatsJson {
        total_minutes: total,
        by_category,
    })
    .into_response()
}

#[derive(Serialize)]
pub struct CollabJson {
    pub name: String,
    pub minutes: i64,
}

/// spec §6.3: collaborator time ranked by duration (D7: full duration per participant).
async fn collaborators(State(s): State<Arc<AppState>>, Query(q): Query<RangeQuery>) -> Response {
    let conn = s.db.lock().await;
    let rows = activities::list_between(&conn, &q.from, &q.to).unwrap_or_default();
    let mut acc: Vec<(String, i64)> = Vec::new();
    for a in &rows {
        if let Some(end) = a.end_time {
            let mins = ((end - a.start_time).num_seconds() / 60).max(0);
            for p in &a.participants {
                match acc.iter_mut().find(|(n, _)| n == p) {
                    Some(e) => e.1 += mins,
                    None => acc.push((p.clone(), mins)),
                }
            }
        }
    }
    acc.sort_by_key(|a| std::cmp::Reverse(a.1));
    Json(
        acc.into_iter()
            .map(|(name, minutes)| CollabJson { name, minutes })
            .collect::<Vec<_>>(),
    )
    .into_response()
}

#[derive(Deserialize)]
pub struct SearchQuery {
    pub q: String,
    #[serde(default = "default_limit")]
    pub limit: usize,
}
fn default_limit() -> usize {
    10
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use chrono::{TimeZone, Utc};
    use std::path::PathBuf;
    use tower::ServiceExt; // oneshot

    fn test_app() -> Router {
        crate::db::init_vec();
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrate(&conn).unwrap();
        let t = Utc.with_ymd_and_hms(2026, 12, 17, 9, 0, 0).unwrap().into();
        activities::insert_activity(&conn, "work", "Alice", Some("standup"), t).unwrap();
        let t2 = Utc.with_ymd_and_hms(2026, 12, 17, 10, 0, 0).unwrap().into();
        activities::insert_activity(&conn, "call", "Alice, Bob", None, t2).unwrap();
        activities::end_day(
            &conn,
            Utc.with_ymd_and_hms(2026, 12, 17, 18, 0, 0).unwrap().into(),
        )
        .unwrap();
        Router::new()
            .route("/api/activities", get(list_activities))
            .route("/api/activities/{id}", put(update_activity))
            .route("/api/todos", get(list_todos).post(create_todo))
            .route("/api/todos/{id}", patch(set_todo_completed).delete(delete_todo))
            .route("/api/notes", get(list_notes).post(create_note))
            .route("/api/notes/{id}", put(update_note).delete(delete_note))
            .route("/api/stats", get(stats))
            .route("/api/collaborators", get(collaborators))
            .route("/api/categories", get(list_categories))
            .route("/api/participants", get(list_participants))
            .route("/api/search", get(search))
            .with_state(Arc::new(AppState {
                db_path: PathBuf::new(),
                db: tokio::sync::Mutex::new(conn),
                categories: Arc::new(vec!["work".into(), "call".into()]),
            }))
    }

    async fn body_json(resp: axum::response::Response) -> serde_json::Value {
        let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn lists_activities_in_range() {
        let resp = test_app()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/activities?from=2026-12-17&to=2026-12-17")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body: Vec<serde_json::Value> = serde_json::from_slice(
            &to_bytes(resp.into_body(), usize::MAX).await.unwrap(),
        )
        .unwrap();
        assert_eq!(body.len(), 2);
        assert_eq!(body[0]["category"], "work");
        assert_eq!(body[0]["participants"], serde_json::json!(["Alice"]));
    }

    #[tokio::test]
    async fn stats_totals() {
        // spec §6.2: work 9:00->10:00 (60m) + call 10:00->18:00 (480m) = 540
        let resp = test_app()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/stats?from=2026-12-17&to=2026-12-17")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let v = body_json(resp).await;
        assert_eq!(v["total_minutes"], 540);
        assert_eq!(v["by_category"].as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn collaborators_ranked_by_time() {
        // spec §6.3: Alice in both (60+480=540), Bob only in call (480)
        let resp = test_app()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/collaborators?from=2026-12-17&to=2026-12-17")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body: Vec<serde_json::Value> =
            serde_json::from_slice(&to_bytes(resp.into_body(), usize::MAX).await.unwrap())
                .unwrap();
        assert_eq!(body[0]["name"], "Alice");
        assert_eq!(body[0]["minutes"], 540);
        assert_eq!(body[1]["name"], "Bob");
        assert_eq!(body[1]["minutes"], 480);
    }

    #[tokio::test]
    async fn editor_is_independent_no_cascading() {
        // spec §6.5: editing one activity must not touch neighbours
        let app = test_app();
        let resp = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("PUT")
                    .uri("/api/activities/2")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"description":"edited note"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/activities?from=2026-12-17&to=2026-12-17")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body: Vec<serde_json::Value> =
            serde_json::from_slice(&to_bytes(resp.into_body(), usize::MAX).await.unwrap())
                .unwrap();
        assert_eq!(body[0]["description"], "standup"); // neighbour untouched
        assert_eq!(body[1]["description"], "edited note");
    }

    #[tokio::test]
    async fn reserved_categories_rejected() {
        // spec §3.C: start/end are system-reserved
        let app = test_app();
        for bad in ["start", "end"] {
            let resp = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .method("PUT")
                        .uri("/api/activities/1")
                        .header("content-type", "application/json")
                        .body(Body::from(format!(r#"{{"category":"{bad}""#)))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{bad} must be rejected");
        }
    }

    #[tokio::test]
    async fn empty_category_rejected() {
        // The editor used to be able to wipe a category by submitting an
        // empty select (frontend bug) — the API must never accept that.
        let app = test_app();
        let resp = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("PUT")
                    .uri("/api/activities/1")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"category":""}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        // the stored category survives a rejected empty update
        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/activities?from=2026-12-17&to=2026-12-17")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body: Vec<serde_json::Value> =
            serde_json::from_slice(&to_bytes(resp.into_body(), usize::MAX).await.unwrap())
                .unwrap();
        assert_eq!(body[0]["category"], "work");
    }

    #[tokio::test]
    async fn invalid_end_time_rejected() {
        let resp = test_app()
            .oneshot(
                axum::http::Request::builder()
                    .method("PUT")
                    .uri("/api/activities/1")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"start_time":"2026-12-17T10:00:00Z","end_time":"2026-12-17T09:00:00Z"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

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
        assert!(
            body[0]["completed_at"].as_str().is_some(),
            "completed_at must be stamped on completion"
        );
        // delete -> 204
        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/todos/{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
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
    async fn categories_endpoint_lists_configured() {
        let resp = test_app()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/categories")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body, serde_json::json!(["work", "call"]));
    }

    #[tokio::test]
    async fn participants_endpoint_distinct_in_order() {
        // seed: "Alice" then "Alice, Bob" → Alice, Bob (case-insensitive
        // dedupe, first-seen order preserved)
        let resp = test_app()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/participants")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body, serde_json::json!(["Alice", "Bob"]));
    }

    #[tokio::test]
    async fn search_requires_query_param() {
        // no model needed: the missing-q rejection happens before the handler
        let resp = test_app()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/search")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn fresh_todo_note_lists_are_empty_arrays() {
        // the frontend renders `!Array.isArray(x) || !x.length` empty states —
        // the contract must stay a plain array, never null/error
        let app = test_app();
        for uri in ["/api/todos", "/api/notes"] {
            let resp = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .uri(uri)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            let body = body_json(resp).await;
            assert_eq!(body, serde_json::json!([]), "{uri} must be an empty array");
        }
    }

    #[tokio::test]
    async fn assets_served_with_no_store_headers() {
        // regression guard: assets MUST be no-store, or browsers serve stale
        // UI after updates (this exact bug shipped once before)
        let app = Router::new().route("/", get(index)).route("/style.css", get(css_asset));
        for uri in ["/", "/style.css"] {
            let resp = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .uri(uri)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK, "{uri} must serve");
            assert_eq!(
                resp.headers().get("cache-control").map(|v| v.to_str().unwrap()),
                Some("no-store"),
                "{uri} must be no-store"
            );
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
            .clone()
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
        // delete -> 204
        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/notes/{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    }
}
