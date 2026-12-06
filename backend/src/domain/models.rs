use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WeightUnit {
    Lb,
    Kg,
}

impl WeightUnit {
    pub fn as_str(&self) -> &'static str {
        match self {
            WeightUnit::Lb => "lb",
            WeightUnit::Kg => "kg",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "lb" | "lbs" => Some(WeightUnit::Lb),
            "kg" | "kgs" => Some(WeightUnit::Kg),
            _ => None,
        }
    }

    pub fn to_lb(self, weight: f64) -> f64 {
        match self {
            WeightUnit::Lb => weight,
            WeightUnit::Kg => weight * 2.20462,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub id: Uuid,
    pub display_name: String,
    pub email: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Exercise {
    pub id: Uuid,
    pub owner_user_id: Option<Uuid>,
    pub name: String,
    pub muscle_group: String,
    pub equipment: Option<String>,
    pub default_unit: WeightUnit,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrescribedExercise {
    pub id: Uuid,
    pub exercise: Exercise,
    pub sort_order: i32,
    pub target_sets: i32,
    pub target_rep_min: i32,
    pub target_rep_max: i32,
    pub target_rir: Option<f64>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanDay {
    pub id: Uuid,
    pub plan_id: Uuid,
    pub name: String,
    pub day_order: i32,
    pub focus_subtitle: Option<String>,
    pub notes: Option<String>,
    pub exercises: Vec<PrescribedExercise>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkoutPlan {
    pub id: Uuid,
    pub user_id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub is_active: bool,
    pub days: Vec<PlanDay>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetEntry {
    pub id: Uuid,
    pub session_id: Uuid,
    pub exercise_id: Uuid,
    pub exercise_name: String,
    pub plan_day_exercise_id: Option<Uuid>,
    pub set_number: i32,
    pub weight: f64,
    pub unit: WeightUnit,
    pub reps: i32,
    pub rir: Option<f64>,
    pub is_warmup: bool,
    pub notes: Option<String>,
    pub logged_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkoutSession {
    pub id: Uuid,
    pub user_id: Uuid,
    pub plan_day_id: Option<Uuid>,
    pub title: String,
    pub started_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub bodyweight: Option<f64>,
    pub bodyweight_unit: WeightUnit,
    pub notes: Option<String>,
    pub sets: Vec<SetEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiTokenMetadata {
    pub id: Uuid,
    pub user_id: Uuid,
    pub name: String,
    pub scopes: Vec<String>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct UpsertPlanDayExerciseInput {
    pub exercise_name: String,
    pub target_sets: i32,
    pub target_rep_min: i32,
    pub target_rep_max: i32,
    pub target_rir: Option<f64>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SyncSetInput {
    pub id: Uuid,
    pub exercise_id: Option<Uuid>,
    pub exercise_name: String,
    pub plan_day_exercise_id: Option<Uuid>,
    pub set_number: i32,
    pub weight: f64,
    pub unit: WeightUnit,
    pub reps: i32,
    pub rir: Option<f64>,
    pub is_warmup: bool,
    pub notes: Option<String>,
    pub logged_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct SyncSessionInput {
    pub id: Uuid,
    pub plan_day_id: Option<Uuid>,
    pub title: String,
    pub started_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub bodyweight: Option<f64>,
    pub bodyweight_unit: WeightUnit,
    pub notes: Option<String>,
    pub sets: Vec<SyncSetInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncSessionsResult {
    pub synced_session_ids: Vec<Uuid>,
    /// Maps any client-supplied local exercise UUID -> canonical server exercise UUID
    /// when a freeform exercise matched an existing exercise by case-insensitive name.
    pub exercise_id_map: HashMap<Uuid, Uuid>,
    pub synced_set_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthClient {
    pub client_id: String,
    pub client_secret_hash: Option<String>,
    pub client_name: String,
    pub redirect_uris: Vec<String>,
    pub grant_types: Vec<String>,
    pub response_types: Vec<String>,
    pub token_endpoint_auth_method: String,
    pub scope: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthAuthorizationCode {
    pub code_hash: String,
    pub client_id: String,
    pub user_id: Uuid,
    pub redirect_uri: String,
    pub code_challenge: String,
    pub code_challenge_method: String,
    pub scope: String,
    pub resource: Option<String>,
    pub expires_at: DateTime<Utc>,
    pub used_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthRefreshToken {
    pub token_hash: String,
    pub client_id: String,
    pub user_id: Uuid,
    pub scope: String,
    pub expires_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OidcLoginState {
    pub state_hash: String,
    pub provider: String,
    pub nonce: String,
    pub flow: String,
    pub payload_json: serde_json::Value,
    pub expires_at: DateTime<Utc>,
    pub used_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct OidcIdentityInput {
    pub provider: String,
    pub subject: String,
    pub email: Option<String>,
    pub email_verified: bool,
    pub display_name: Option<String>,
    pub owner_email: Option<String>,
    pub owner_user_id: Uuid,
}
