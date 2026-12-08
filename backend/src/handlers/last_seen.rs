use std::collections::HashMap;

use axum::{
    extract::{Path, State},
    Json,
};
use serde::Serialize;
use serde_json::Value;

use crate::error::{AppError, Result};
use crate::services::last_seen::{now_ms, MemberLastSeen, ONLINE_THRESHOLD_MS};
use crate::state::AppState;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkLastSeen {
    now: u64,
    online_threshold_ms: u64,
    members: HashMap<String, MemberLastSeen>,
}

fn is_network_id(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

pub async fn get_network_last_seen(
    State(app_state): State<AppState>,
    Path(network_id): Path<String>,
) -> Result<Json<NetworkLastSeen>> {
    if !is_network_id(&network_id) {
        return Err(AppError::BadRequest("Invalid network ID".to_string()));
    }

    let endpoint = format!("/controller/network/{network_id}/member");
    let (_, members) = tokio::join!(
        app_state.last_seen.refresh(),
        app_state.zerotier.get_json(&endpoint),
    );
    let member_ids: Vec<String> = match members {
        Ok(Value::Object(members)) => members.into_iter().map(|(id, _)| id).collect(),
        Ok(_) => Vec::new(),
        Err(e) => {
            tracing::debug!("Last seen: failed to list members of {}: {}", network_id, e);
            Vec::new()
        }
    };

    let now = now_ms();
    let members = app_state.last_seen.lookup(&member_ids, now).await;
    Ok(Json(NetworkLastSeen {
        now,
        online_threshold_ms: ONLINE_THRESHOLD_MS,
        members,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_network_ids() {
        assert!(is_network_id("0123456789abcdef"));
        assert!(!is_network_id("0123456789abcde"));
        assert!(!is_network_id("0123456789abcdeg"));
        assert!(!is_network_id("../../status0000"));
    }
}
