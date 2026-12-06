pub mod memory;
pub mod postgres;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::{
    domain::{
        models::{
            ApiTokenMetadata, Exercise, PlanDay, SyncSessionInput, SyncSessionsResult,
            UpsertPlanDayExerciseInput, User, WorkoutPlan, WorkoutSession,
        },
        plan_parser::ParsedPlan,
    },
    error::AppResult,
};

#[async_trait]
pub trait GymRepository: Send + Sync {
    async fn ping(&self) -> AppResult<()>;

    async fn get_user(&self, user_id: Uuid) -> AppResult<Option<User>>;

    // Token auth (Option 1B: DB-backed SHA-256 hashed scoped PATs)
    async fn verify_api_token(&self, token_hash: &str) -> AppResult<Option<ApiTokenMetadata>>;
    async fn upsert_named_token(
        &self,
        user_id: Uuid,
        name: &str,
        token_hash: &str,
        scopes: &[String],
    ) -> AppResult<ApiTokenMetadata>;
    async fn list_api_tokens(&self, user_id: Uuid) -> AppResult<Vec<ApiTokenMetadata>>;
    async fn revoke_api_token(&self, user_id: Uuid, token_id: Uuid) -> AppResult<bool>;

    // Plans & exercises
    async fn get_active_plan(&self, user_id: Uuid) -> AppResult<Option<WorkoutPlan>>;
    async fn import_plan(&self, user_id: Uuid, parsed: &ParsedPlan) -> AppResult<WorkoutPlan>;
    async fn add_exercise_to_plan_day(
        &self,
        user_id: Uuid,
        plan_day_id: Uuid,
        input: UpsertPlanDayExerciseInput,
    ) -> AppResult<PlanDay>;
    async fn upsert_plan_day(
        &self,
        user_id: Uuid,
        day_name: &str,
        exercises: Vec<UpsertPlanDayExerciseInput>,
        focus_subtitle: Option<String>,
    ) -> AppResult<PlanDay>;
    async fn list_exercises(&self, user_id: Uuid) -> AppResult<Vec<Exercise>>;
    async fn resolve_or_create_exercise(&self, user_id: Uuid, name: &str) -> AppResult<Exercise>;

    // Workout sessions & offline sync
    async fn list_sessions(
        &self,
        user_id: Uuid,
        limit: i64,
        before: Option<DateTime<Utc>>,
    ) -> AppResult<Vec<WorkoutSession>>;
    async fn sync_sessions(
        &self,
        user_id: Uuid,
        sessions: Vec<SyncSessionInput>,
    ) -> AppResult<SyncSessionsResult>;
}
