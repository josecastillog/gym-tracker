pub mod memory;
pub mod postgres;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::{
    domain::{
        models::{
            ApiTokenMetadata, Exercise, OAuthAuthorizationCode, OAuthClient, OAuthRefreshToken,
            OidcIdentityInput, OidcLoginState, PlanDay, SyncSessionInput, SyncSessionsResult,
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
    async fn delete_user(&self, user_id: Uuid) -> AppResult<bool>;

    // Token auth (Option 1B: DB-backed SHA-256 hashed scoped PATs)
    async fn verify_api_token(&self, token_hash: &str) -> AppResult<Option<ApiTokenMetadata>>;
    async fn upsert_named_token(
        &self,
        user_id: Uuid,
        name: &str,
        token_hash: &str,
        scopes: &[String],
    ) -> AppResult<ApiTokenMetadata>;
    async fn create_expiring_token(
        &self,
        user_id: Uuid,
        name: &str,
        token_hash: &str,
        scopes: &[String],
        expires_at: DateTime<Utc>,
    ) -> AppResult<ApiTokenMetadata>;
    async fn list_api_tokens(&self, user_id: Uuid) -> AppResult<Vec<ApiTokenMetadata>>;
    async fn revoke_api_token(&self, user_id: Uuid, token_id: Uuid) -> AppResult<bool>;

    // OAuth 2.1 for remote MCP clients (RFC 7591 + PKCE S256 + rotating refresh tokens)
    async fn create_oauth_client(&self, client: &OAuthClient) -> AppResult<OAuthClient>;
    async fn get_oauth_client(&self, client_id: &str) -> AppResult<Option<OAuthClient>>;
    async fn create_oauth_auth_code(&self, code: &OAuthAuthorizationCode) -> AppResult<()>;
    async fn consume_oauth_auth_code(
        &self,
        code_hash: &str,
    ) -> AppResult<Option<OAuthAuthorizationCode>>;
    async fn create_oauth_refresh_token(&self, token: &OAuthRefreshToken) -> AppResult<()>;
    async fn consume_oauth_refresh_token(
        &self,
        token_hash: &str,
    ) -> AppResult<Option<OAuthRefreshToken>>;
    async fn prune_expired_oauth_records(&self) -> AppResult<u64>;

    // Multi-user OIDC identities & one-time login/exchange states
    async fn resolve_or_create_oidc_user(&self, input: &OidcIdentityInput) -> AppResult<User>;
    async fn create_oidc_login_state(&self, state: &OidcLoginState) -> AppResult<()>;
    async fn consume_oidc_login_state(&self, state_hash: &str)
    -> AppResult<Option<OidcLoginState>>;

    // Plans & exercises
    async fn get_active_plan(&self, user_id: Uuid) -> AppResult<Option<WorkoutPlan>>;
    async fn list_plans(&self, user_id: Uuid) -> AppResult<Vec<WorkoutPlan>>;
    async fn activate_plan(&self, user_id: Uuid, plan_id: Uuid) -> AppResult<Option<WorkoutPlan>>;
    async fn delete_plan(&self, user_id: Uuid, plan_id: Uuid) -> AppResult<bool>;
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
    async fn replace_plan_day_exercise(
        &self,
        user_id: Uuid,
        plan_day_id: Uuid,
        prescribed_id: Uuid,
        new_exercise_name: &str,
    ) -> AppResult<PlanDay>;
    async fn delete_plan_day(&self, user_id: Uuid, plan_day_id: Uuid) -> AppResult<bool>;
    async fn delete_plan_day_by_name(&self, user_id: Uuid, day_name: &str) -> AppResult<bool>;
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
    async fn delete_session(&self, user_id: Uuid, session_id: Uuid) -> AppResult<bool>;
}
