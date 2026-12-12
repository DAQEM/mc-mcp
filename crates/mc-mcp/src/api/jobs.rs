use crate::api::{ApiError, ApiResult, AppState};
use crate::db::jobs;
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
    response::sse::{Event, KeepAlive, Sse},
};
use futures::stream::{self, Stream, StreamExt};
use serde::Deserialize;
use std::convert::Infallible;
use std::time::Duration;
use tokio_stream::wrappers::BroadcastStream;
use uuid::Uuid;

#[derive(Debug, Deserialize)]
pub struct JobsQuery {
    pub limit: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
pub struct RetryJobBody {
    pub force: Option<bool>,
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

pub async fn cancel_job(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<serde_json::Value>> {
    if let Some(cancelled) = state.worker.cancel_job(id).await? {
        return Ok(Json(
            serde_json::to_value(cancelled).map_err(|e| ApiError::internal(e.to_string()))?,
        ));
    }

    match jobs::get_job(&state.pool, id).await? {
        Some(existing) => Err(ApiError::conflict(format!(
            "job {id} is already {}",
            existing.status
        ))),
        None => Err(ApiError::not_found(format!("job {id} not found"))),
    }
}

pub async fn cancel_all_jobs(
    State(state): State<AppState>,
) -> ApiResult<Json<serde_json::Value>> {
    let cancelled = state.worker.cancel_all_jobs().await?;
    Ok(Json(serde_json::json!({
        "cancelled_count": cancelled.len(),
        "jobs": cancelled,
    })))
}

pub async fn retry_job(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    body: Option<Json<RetryJobBody>>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    let force = body.and_then(|Json(b)| b.force);
    let restarted = state.worker.restart_job(id, force).await.map_err(|err| {
        let msg = format!("{err:#}");
        if msg.contains("not found") {
            ApiError::not_found(msg)
        } else if msg.contains("cannot be restarted") || msg.contains("no saved") || msg.contains("incomplete") {
            ApiError::bad_request(msg)
        } else {
            ApiError::internal(msg)
        }
    })?;

    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::to_value(restarted).map_err(|e| ApiError::internal(e.to_string()))?),
    ))
}
