// spec §6: Web dashboard REST API + embedded frontend (single binary, §7).
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Json, Router};
use rust_embed::RustEmbed;
use serde::{Deserialize, Serialize};

use super::AppState;
use crate::config::RESERVED_CATEGORIES;
use crate::db::activities::{self, Activity};

#[derive(RustEmbed)]
#[folder = "src/frontend"]
struct Assets;

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/style.css", get(css_asset))
        .route("/app.js", get(js_asset))
        .route("/api/activities", get(list_activities))
        .route("/api/activities/{id}", put(update_activity))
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
    if let Some(c) = &body.category
        && RESERVED_CATEGORIES.contains(&c.as_str())
    {
        return (StatusCode::BAD_REQUEST, "category reserved".to_string()).into_response();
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
    pub activity: ActivityJson,
    pub score: f64,
}

/// spec §6.4: semantic search over description embeddings.
async fn search(State(s): State<Arc<AppState>>, Query(q): Query<SearchQuery>) -> Response {
    let st = s.clone();
    let query = q.q.clone();
    let limit = q.limit;
    let result = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<(ActivityJson, f64)>> {
        let conn = st.db.blocking_lock();
        let hits = crate::embedding::search(&conn, &query, limit)?;
        let mut out = Vec::new();
        for (id, score) in hits {
            if let Some(a) = activities::get_activity_by_id(&conn, id)? {
                out.push((to_json(&a), score));
            }
        }
        Ok(out)
    })
    .await;
    match result {
        Ok(Ok(rows)) => {
            let json: Vec<SearchResultJson> = rows
                .into_iter()
                .map(|(activity, score)| SearchResultJson { activity, score })
                .collect();
            Json(json).into_response()
        }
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
            .route("/api/stats", get(stats))
            .route("/api/collaborators", get(collaborators))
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
}
