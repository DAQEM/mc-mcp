use crate::api::{ApiResult, AppState};
use crate::db::jobs;
use axum::{
    Json,
    extract::{Query, State},
    response::sse::{Event, KeepAlive, Sse},
};
use futures::stream::{self, Stream, StreamExt};
use serde::Deserialize;
use std::convert::Infallible;
use std::time::Duration;
use tokio_stream::wrappers::BroadcastStream;

#[derive(Debug, Deserialize)]
pub struct JobsQuery {
    pub limit: Option<i64>,
}

pub async fn list_jobs(
    State(state): State<AppState>,
    Query(q): Query<JobsQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let list = jobs::list_recent_jobs(&state.pool, q.limit.unwrap_or(50)).await?;
    Ok(Json(serde_json::json!({ "jobs": list })))
}

pub async fn stream_jobs(
    State(state): State<AppState>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = state.bus.subscribe();
    let recent = jobs::list_recent_jobs(&state.pool, 25)
        .await
        .unwrap_or_default();

    let snapshot_json = serde_json::to_string(&recent).unwrap_or_else(|_| "[]".to_string());
    let initial = stream::once(async move {
        Ok::<Event, Infallible>(Event::default().event("snapshot").data(snapshot_json))
    });

    let updates = BroadcastStream::new(rx).filter_map(|msg| async move {
        match msg {
            Ok(job) => {
                let data = serde_json::to_string(&job).ok()?;
                Some(Ok::<Event, Infallible>(
                    Event::default().event("job").data(data),
                ))
            }
            Err(_) => None,
        }
    });

    let combined = initial.chain(updates);
    Sse::new(combined).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("ping"),
    )
}
