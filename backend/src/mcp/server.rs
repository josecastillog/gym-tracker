use std::sync::Arc;

use axum::http::request::Parts;
use rmcp::{
    ErrorData, ServerHandler,
    handler::server::{router::tool::ToolRouter, tool::Extension, wrapper::Parameters},
    model::{CallToolResult, ContentBlock, ServerCapabilities, ServerConfig},
    schemars, tool, tool_router,
};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    auth::AuthContext,
    domain::{
        analytics::{build_exercise_progress, evaluate_plan_day},
        models::UpsertPlanDayExerciseInput,
        plan_parser::parse_plan_text,
    },
    repo::GymRepository,
};

#[derive(Clone)]
pub struct GymMcpServer {
    repo: Arc<dyn GymRepository>,
    tool_router: ToolRouter<Self>,
}

impl GymMcpServer {
    pub fn new(repo: Arc<dyn GymRepository>) -> Self {
        Self {
            repo,
            tool_router: Self::tool_router(),
        }
    }

    fn extract_auth(parts: &Parts) -> Result<AuthContext, ErrorData> {
        parts
            .extensions
            .get::<AuthContext>()
            .cloned()
            .ok_or_else(|| ErrorData::invalid_request("Missing authenticated user context", None))
    }

    fn json_result<T: serde::Serialize>(value: &T) -> Result<CallToolResult, ErrorData> {
        let text = serde_json::to_string_pretty(value)
            .map_err(|e| ErrorData::internal_error(format!("Serialization error: {e}"), None))?;
        Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ImportPlanParams {
    #[schemars(
        description = "Plain-text split format, e.g. 'Full Body Split\\n\\nDAY A\\nBarbell Squat (4x6-10)'"
    )]
    pub plan_text: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct UpsertPlanDayExerciseParam {
    #[schemars(description = "Exercise name (case-insensitively matched or auto-created)")]
    pub exercise_name: String,
    #[schemars(description = "Prescribed number of working sets (e.g. 4)")]
    pub target_sets: i32,
    #[schemars(description = "Minimum target reps per set (e.g. 8)")]
    pub target_rep_min: i32,
    #[schemars(description = "Maximum target reps per set (e.g. 12)")]
    pub target_rep_max: i32,
    #[schemars(description = "Optional target RIR (0-10)")]
    pub target_rir: Option<f64>,
    #[schemars(description = "Optional exercise prescription notes")]
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct UpsertPlanDayParams {
    #[schemars(description = "Split day name, e.g. 'DAY A' or 'DAY B'")]
    pub day_name: String,
    #[schemars(description = "Optional short summary subtitle for the day card")]
    pub focus_subtitle: Option<String>,
    #[schemars(description = "Ordered list of prescribed exercises for this day")]
    pub exercises: Vec<UpsertPlanDayExerciseParam>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct RecentSessionsParams {
    #[schemars(description = "Maximum number of recent sessions to return (default 10, max 50)")]
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ExerciseProgressParams {
    #[schemars(description = "Exercise name to inspect (case-insensitive)")]
    pub exercise_name: String,
    #[schemars(description = "How many recent sessions to scan (default 30, max 200)")]
    pub session_limit: Option<i64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ProgressionRecommendationsParams {
    #[schemars(
        description = "Split day name to evaluate (e.g. 'DAY A'). Defaults to the first day of the active plan."
    )]
    pub day_name: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct DeletePlanDayParams {
    #[schemars(description = "Split day name to delete from the active plan, e.g. 'DAY C'")]
    pub day_name: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct DeleteSessionParams {
    #[schemars(description = "UUID of the logged workout session to delete")]
    pub session_id: String,
}

#[tool_router]
impl GymMcpServer {
    #[tool(
        description = "Return the user's active workout plan, split days, and prescribed exercises."
    )]
    async fn list_plan(
        &self,
        Extension(parts): Extension<Parts>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = Self::extract_auth(&parts)?;
        let plan = self
            .repo
            .get_active_plan(auth.user_id)
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        Self::json_result(&serde_json::json!({ "plan": plan }))
    }

    #[tool(
        description = "Parse a plain-text workout split (Plan Name / DAY A / Exercise (4x8-12)) and save it as the active plan."
    )]
    async fn import_plan(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(ImportPlanParams { plan_text }): Parameters<ImportPlanParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = Self::extract_auth(&parts)?;
        let parsed = parse_plan_text(&plan_text).map_err(|e| ErrorData::invalid_params(e, None))?;
        let plan = self
            .repo
            .import_plan(auth.user_id, &parsed)
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        Self::json_result(&serde_json::json!({ "plan": plan }))
    }

    #[tool(
        description = "Create or replace a split day (e.g. 'DAY A') in the active plan, auto-creating freeform exercise names as needed."
    )]
    async fn upsert_plan_day(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(params): Parameters<UpsertPlanDayParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = Self::extract_auth(&parts)?;
        if params.exercises.is_empty() {
            return Err(ErrorData::invalid_params(
                "exercises must contain at least one item",
                None,
            ));
        }

        let mut items = Vec::with_capacity(params.exercises.len());
        for ex in params.exercises {
            if ex.exercise_name.trim().is_empty()
                || ex.target_sets <= 0
                || ex.target_rep_min <= 0
                || ex.target_rep_max < ex.target_rep_min
            {
                return Err(ErrorData::invalid_params(
                    format!("Invalid prescription for `{}`", ex.exercise_name),
                    None,
                ));
            }
            items.push(UpsertPlanDayExerciseInput {
                exercise_name: ex.exercise_name,
                target_sets: ex.target_sets,
                target_rep_min: ex.target_rep_min,
                target_rep_max: ex.target_rep_max,
                target_rir: ex.target_rir,
                notes: ex.notes,
            });
        }

        let day = self
            .repo
            .upsert_plan_day(auth.user_id, &params.day_name, items, params.focus_subtitle)
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        Self::json_result(&serde_json::json!({ "day": day }))
    }

    #[tool(
        description = "Fetch recent logged workout sessions with sets, weights, units, reps, and RIR."
    )]
    async fn get_recent_sessions(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(RecentSessionsParams { limit }): Parameters<RecentSessionsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = Self::extract_auth(&parts)?;
        let limit = limit.unwrap_or(10).clamp(1, 50);
        let sessions = self
            .repo
            .list_sessions(auth.user_id, limit, None)
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        Self::json_result(&serde_json::json!({ "sessions": sessions }))
    }

    #[tool(
        description = "Return session-by-session history, Epley estimated 1RM trend (lb), and volume for a specific exercise."
    )]
    async fn get_exercise_progress(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(ExerciseProgressParams {
            exercise_name,
            session_limit,
        }): Parameters<ExerciseProgressParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = Self::extract_auth(&parts)?;
        let exercises = self
            .repo
            .list_exercises(auth.user_id)
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;

        let target = exercises
            .into_iter()
            .find(|e| e.name.eq_ignore_ascii_case(exercise_name.trim()))
            .ok_or_else(|| {
                ErrorData::invalid_params(format!("Exercise `{exercise_name}` not found"), None)
            })?;

        let limit = session_limit.unwrap_or(30).clamp(1, 200);
        let sessions = self
            .repo
            .list_sessions(auth.user_id, limit, None)
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;

        let report = build_exercise_progress(target.id, target.name, &sessions);
        Self::json_result(&report)
    }

    #[tool(
        description = "Evaluate double-progression status (INCREASE_WEIGHT, ADD_REPS, HOLD_OR_DELOAD, or UNLOGGED) for every exercise in a split day."
    )]
    async fn get_progression_recommendations(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(ProgressionRecommendationsParams { day_name }): Parameters<
            ProgressionRecommendationsParams,
        >,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = Self::extract_auth(&parts)?;
        let plan = self
            .repo
            .get_active_plan(auth.user_id)
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?
            .ok_or_else(|| ErrorData::invalid_params("No active workout plan found", None))?;

        let day = match day_name {
            Some(ref requested) if !requested.trim().is_empty() => plan
                .days
                .iter()
                .find(|d| d.name.eq_ignore_ascii_case(requested.trim()))
                .ok_or_else(|| {
                    ErrorData::invalid_params(
                        format!(
                            "Split day `{requested}` not found in active plan `{}`",
                            plan.name
                        ),
                        None,
                    )
                })?,
            _ => plan
                .days
                .first()
                .ok_or_else(|| ErrorData::invalid_params("Active plan has no days", None))?,
        };

        let sessions = self
            .repo
            .list_sessions(auth.user_id, 50, None)
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;

        let recommendations = evaluate_plan_day(day, &sessions);
        Self::json_result(&serde_json::json!({
            "planName": plan.name,
            "dayName": day.name,
            "recommendations": recommendations
        }))
    }

    #[tool(
        description = "Delete a split day (e.g. 'DAY C') from the active workout plan and return the updated plan."
    )]
    async fn delete_plan_day(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(DeletePlanDayParams { day_name }): Parameters<DeletePlanDayParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = Self::extract_auth(&parts)?;
        let deleted = self
            .repo
            .delete_plan_day_by_name(auth.user_id, &day_name)
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        if !deleted {
            return Err(ErrorData::invalid_params(
                format!("Split day `{day_name}` not found in active plan"),
                None,
            ));
        }
        let plan = self
            .repo
            .get_active_plan(auth.user_id)
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        Self::json_result(&serde_json::json!({ "deleted": true, "plan": plan }))
    }

    #[tool(description = "Delete a logged workout session by UUID.")]
    async fn delete_session(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(DeleteSessionParams { session_id }): Parameters<DeleteSessionParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = Self::extract_auth(&parts)?;
        let parsed_id = Uuid::parse_str(session_id.trim())
            .map_err(|_| ErrorData::invalid_params("session_id must be a valid UUID", None))?;
        let deleted = self
            .repo
            .delete_session(auth.user_id, parsed_id)
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        if !deleted {
            return Err(ErrorData::invalid_params(
                format!("Workout session `{parsed_id}` not found"),
                None,
            ));
        }
        Self::json_result(&serde_json::json!({ "deleted": true, "sessionId": parsed_id }))
    }
}

#[rmcp::tool_handler(router = self.tool_router)]
impl ServerHandler for GymMcpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_instructions(
            "PlainSets MCP server for reading/updating workout plans, logging history analysis, and double-progression recommendations.",
        )
    }
}
