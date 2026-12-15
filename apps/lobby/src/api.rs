//! Lobby HTTP API (ADR-0089). `LOBBY_API_VERSION` is not the gameplay protocol.
//!
//! | Route | Meaning |
//! |---|---|
//! | `GET /health` | process is up |
//! | `GET /ready` | accepting frontend sessions, even when every channel is full |
//! | `GET /v1/status` | session count, cap, and directory health |

use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use purgatory_world_link::{ChannelList, DirectorClient};
use serde::Serialize;
use serde_json::{Value, json};

/// Lobby HTTP contract. Independent of `PROTOCOL_VERSION`.
pub const LOBBY_API_VERSION: u32 = 1;
const MAX_BODY_BYTES: usize = 4 * 1024;

/// How the public channel list looks to a frontend session.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectoryHealth {
    /// At least one registered channel, whatever its population.
    Ok,
    /// The Director answered with an empty registry.
    Empty,
    /// The Director is unset or did not answer. Not the same as [`Empty`].
    Unavailable,
}

/// Where `/v1/status` learns whether the registry can be read.
#[derive(Clone)]
pub enum DirectorySource {
    /// No Director URL. Not an empty world.
    Unavailable,
    /// Test double. Production uses [`Self::Http`].
    #[cfg(test)]
    Snapshot(DirectoryHealth),
    /// Public `GET /v1/channels`. No service token.
    Http(DirectorClient),
}

#[derive(Clone)]
pub struct LobbyState {
    session_cap: u32,
    sessions: Arc<std::sync::atomic::AtomicU32>,
    directory: DirectorySource,
}

impl LobbyState {
    pub fn new(session_cap: u32, directory: DirectorySource) -> Self {
        Self {
            session_cap,
            sessions: Arc::new(std::sync::atomic::AtomicU32::new(0)),
            directory,
        }
    }

    pub fn with_director(session_cap: u32, url: &str) -> Result<Self, String> {
        Ok(Self::new(
            session_cap,
            DirectorySource::Http(DirectorClient::new(url, None)?),
        ))
    }

    #[must_use]
    pub fn session_count(&self) -> u32 {
        self.sessions.load(std::sync::atomic::Ordering::Relaxed)
    }

    async fn directory_health(&self) -> DirectoryHealth {
        match &self.directory {
            DirectorySource::Unavailable => DirectoryHealth::Unavailable,
            #[cfg(test)]
            DirectorySource::Snapshot(health) => *health,
            DirectorySource::Http(client) => classify_list(client.channels().await.ok()),
        }
    }
}

pub fn classify_list(list: Option<ChannelList>) -> DirectoryHealth {
    match list {
        None => DirectoryHealth::Unavailable,
        Some(list) if list.channels.is_empty() => DirectoryHealth::Empty,
        Some(_) => DirectoryHealth::Ok,
    }
}

pub fn router(state: LobbyState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/ready", get(ready))
        .route("/v1/status", get(status))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(state)
}

async fn health() -> StatusCode {
    StatusCode::OK
}

async fn ready() -> Json<Value> {
    Json(json!({ "ready": true, "lobby_api": LOBBY_API_VERSION }))
}

async fn status(State(state): State<LobbyState>) -> Json<Value> {
    let directory = state.directory_health().await;
    Json(json!({
        "lobby_api": LOBBY_API_VERSION,
        "ready": true,
        "sessions": state.session_count(),
        "session_cap": state.session_cap,
        "directory": directory,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    async fn get_json(app: &Router, path: &str) -> (StatusCode, Value) {
        let response = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let json = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        (status, json)
    }

    #[test]
    fn empty_registry_is_not_an_outage() {
        assert_eq!(
            classify_list(Some(ChannelList::default())),
            DirectoryHealth::Empty
        );
        assert_eq!(classify_list(None), DirectoryHealth::Unavailable);
    }

    #[tokio::test]
    async fn health_stays_ready_when_the_directory_is_down() {
        let app = router(LobbyState::new(
            32,
            DirectorySource::Snapshot(DirectoryHealth::Unavailable),
        ));
        let (status, _) = get_json(&app, "/health").await;
        assert_eq!(status, StatusCode::OK);
        let (status, json) = get_json(&app, "/ready").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["ready"], true);
        let (status, json) = get_json(&app, "/v1/status").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["lobby_api"], LOBBY_API_VERSION);
        assert_eq!(json["sessions"], 0);
        assert_eq!(json["session_cap"], 32);
        assert_eq!(json["directory"], "unavailable");
        assert_eq!(json["ready"], true);
    }

    #[tokio::test]
    async fn a_full_world_does_not_change_lobby_readiness() {
        let app = router(LobbyState::new(
            8,
            DirectorySource::Snapshot(DirectoryHealth::Ok),
        ));
        let (_, json) = get_json(&app, "/v1/status").await;
        assert_eq!(json["directory"], "ok");
        assert_eq!(json["sessions"], 0);
        assert_eq!(json["ready"], true);
    }
}
