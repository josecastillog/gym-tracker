use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use chrono::Utc;
use uuid::Uuid;

use crate::{
    api::dto::{
        ActivePlanResponse, AddPlanDayExerciseRequest, CreateTokenRequest, CreateTokenResponse,
        ExercisesResponse, HealthResponse, ImportPlanRequest, ListSessionsQuery,
        ListTokensResponse, MeResponse, PlanDayResponse, PlansResponse,
        ReplacePlanDayExerciseRequest, SessionsResponse, SyncSessionsRequest,
    },
    auth::{AuthContext, SCOPE_API, SCOPE_MCP, generate_token, hash_token},
    domain::{models::SyncSessionsResult, plan_parser::parse_plan_text},
    error::{AppError, AppResult},
    repo::GymRepository,
};

#[derive(Clone)]
pub struct AppState {
    pub repo: Arc<dyn GymRepository>,
}

pub async fn healthz() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
    })
}

pub async fn readyz(State(state): State<AppState>) -> AppResult<Json<HealthResponse>> {
    state
        .repo
        .ping()
        .await
        .map_err(|e| AppError::ServiceUnavailable(format!("database not ready: {e}")))?;
    Ok(Json(HealthResponse {
        status: "ready",
        version: env!("CARGO_PKG_VERSION"),
    }))
}

pub async fn get_me(
    State(state): State<AppState>,
    auth: AuthContext,
) -> AppResult<Json<MeResponse>> {
    let user = state
        .repo
        .get_user(auth.user_id)
        .await?
        .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

    Ok(Json(MeResponse {
        user_id: user.id,
        display_name: user.display_name,
        email: user.email,
        scopes: auth.scopes,
        server_time: Utc::now(),
    }))
}

pub async fn get_active_plan(
    State(state): State<AppState>,
    auth: AuthContext,
) -> AppResult<Json<ActivePlanResponse>> {
    let plan = state.repo.get_active_plan(auth.user_id).await?;
    Ok(Json(ActivePlanResponse { plan }))
}

pub async fn list_plans(
    State(state): State<AppState>,
    auth: AuthContext,
) -> AppResult<Json<PlansResponse>> {
    let plans = state.repo.list_plans(auth.user_id).await?;
    Ok(Json(PlansResponse { plans }))
}

pub async fn activate_plan(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(plan_id): Path<Uuid>,
) -> AppResult<Json<ActivePlanResponse>> {
    let plan = state
        .repo
        .activate_plan(auth.user_id, plan_id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Plan {plan_id} not found")))?;
    Ok(Json(ActivePlanResponse { plan: Some(plan) }))
}

pub async fn delete_plan(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(plan_id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let deleted = state.repo.delete_plan(auth.user_id, plan_id).await?;
    if !deleted {
        return Err(AppError::NotFound(format!("Plan {plan_id} not found")));
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn import_plan(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(payload): Json<ImportPlanRequest>,
) -> AppResult<(StatusCode, Json<ActivePlanResponse>)> {
    let parsed = parse_plan_text(&payload.text).map_err(AppError::BadRequest)?;
    let plan = state.repo.import_plan(auth.user_id, &parsed).await?;
    Ok((
        StatusCode::CREATED,
        Json(ActivePlanResponse { plan: Some(plan) }),
    ))
}

pub async fn add_exercise_to_day(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(day_id): Path<Uuid>,
    Json(payload): Json<AddPlanDayExerciseRequest>,
) -> AppResult<Json<PlanDayResponse>> {
    let input = payload.into_domain().map_err(AppError::BadRequest)?;
    let day = state
        .repo
        .add_exercise_to_plan_day(auth.user_id, day_id, input)
        .await?;
    Ok(Json(PlanDayResponse { day }))
}

pub async fn replace_exercise_in_day(
    State(state): State<AppState>,
    auth: AuthContext,
    Path((day_id, prescribed_id)): Path<(Uuid, Uuid)>,
    Json(payload): Json<ReplacePlanDayExerciseRequest>,
) -> AppResult<Json<PlanDayResponse>> {
    let day = state
        .repo
        .replace_plan_day_exercise(auth.user_id, day_id, prescribed_id, &payload.exercise_name)
        .await?;
    Ok(Json(PlanDayResponse { day }))
}

pub async fn delete_plan_day(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(day_id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let deleted = state.repo.delete_plan_day(auth.user_id, day_id).await?;
    if !deleted {
        return Err(AppError::NotFound(format!("Plan day {day_id} not found")));
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_exercises(
    State(state): State<AppState>,
    auth: AuthContext,
) -> AppResult<Json<ExercisesResponse>> {
    let exercises = state.repo.list_exercises(auth.user_id).await?;
    Ok(Json(ExercisesResponse { exercises }))
}

pub async fn list_sessions(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<ListSessionsQuery>,
) -> AppResult<Json<SessionsResponse>> {
    let limit = query.limit.unwrap_or(20).clamp(1, 200);
    let sessions = state
        .repo
        .list_sessions(auth.user_id, limit, query.before)
        .await?;
    Ok(Json(SessionsResponse { sessions }))
}

pub async fn sync_sessions(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(payload): Json<SyncSessionsRequest>,
) -> AppResult<Json<SyncSessionsResult>> {
    let sessions = payload.into_domain().map_err(AppError::BadRequest)?;
    let result = state.repo.sync_sessions(auth.user_id, sessions).await?;
    Ok(Json(result))
}

pub async fn delete_session(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(session_id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let deleted = state.repo.delete_session(auth.user_id, session_id).await?;
    if !deleted {
        return Err(AppError::NotFound(format!(
            "Workout session {session_id} not found"
        )));
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_tokens(
    State(state): State<AppState>,
    auth: AuthContext,
) -> AppResult<Json<ListTokensResponse>> {
    let tokens = state.repo.list_api_tokens(auth.user_id).await?;
    Ok(Json(ListTokensResponse { tokens }))
}

pub async fn create_token(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(payload): Json<CreateTokenRequest>,
) -> AppResult<(StatusCode, Json<CreateTokenResponse>)> {
    let name = payload.name.trim();
    if name.is_empty() {
        return Err(AppError::BadRequest(
            "Token name cannot be empty".to_string(),
        ));
    }
    if payload.scopes.is_empty() {
        return Err(AppError::BadRequest(
            "At least one scope (`api` or `mcp`) is required".to_string(),
        ));
    }
    for scope in &payload.scopes {
        if scope != SCOPE_API && scope != SCOPE_MCP {
            return Err(AppError::BadRequest(format!(
                "Unsupported scope `{scope}`. Allowed: `{SCOPE_API}`, `{SCOPE_MCP}`"
            )));
        }
    }

    let raw_token = generate_token();
    let token_hash = hash_token(&raw_token);
    let metadata = state
        .repo
        .upsert_named_token(auth.user_id, name, &token_hash, &payload.scopes)
        .await?;

    Ok((
        StatusCode::CREATED,
        Json(CreateTokenResponse {
            token: raw_token,
            metadata,
        }),
    ))
}

pub async fn revoke_token(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(token_id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let revoked = state.repo.revoke_api_token(auth.user_id, token_id).await?;
    if !revoked {
        return Err(AppError::NotFound(format!(
            "Active token {token_id} not found"
        )));
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn logout(State(state): State<AppState>, auth: AuthContext) -> AppResult<StatusCode> {
    let _ = state
        .repo
        .revoke_api_token(auth.user_id, auth.token_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete_account(
    State(state): State<AppState>,
    auth: AuthContext,
) -> AppResult<StatusCode> {
    let deleted = state.repo.delete_user(auth.user_id).await?;
    if !deleted {
        return Err(AppError::NotFound("User account not found".to_string()));
    }
    tracing::info!(user_id = %auth.user_id, "Permanently deleted user account and all associated data");
    Ok(StatusCode::NO_CONTENT)
}
