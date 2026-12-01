use chrono::{DateTime, Utc};
use serde_json::Value as JsonValue;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct WorkItem {
    pub tenant_id: Uuid,
    pub subject_user_id: Option<Uuid>,
    pub id: Uuid,
    pub kind: String,
    pub payload: JsonValue,
    pub dedupe_key: Option<String>,
    pub status: String,
    pub priority: i32,
    pub run_after: DateTime<Utc>,
    pub attempt_count: i32,
    pub max_attempts: i32,
    pub lease_owner: Option<String>,
    pub lease_expires_at: Option<DateTime<Utc>>,
    pub heartbeat_at: Option<DateTime<Utc>>,
    pub cancel_requested_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}
