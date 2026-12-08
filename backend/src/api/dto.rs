use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::domain::models::{
    ApiTokenMetadata, Exercise, PlanDay, SyncSessionInput, SyncSetInput,
    UpsertPlanDayExerciseInput, WeightUnit, WorkoutPlan, WorkoutSession,
};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthResponse {
    pub status: &'static str,
    pub version: &'static str,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MeResponse {
    pub user_id: Uuid,
    pub display_name: String,
    pub email: Option<String>,
    pub scopes: Vec<String>,
    pub server_time: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivePlanResponse {
    pub plan: Option<WorkoutPlan>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlansResponse {
    pub plans: Vec<WorkoutPlan>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPlanRequest {
    pub text: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddPlanDayExerciseRequest {
    pub exercise_name: String,
    pub target_sets: i32,
    pub target_rep_min: i32,
    pub target_rep_max: i32,
    pub target_rir: Option<f64>,
    pub notes: Option<String>,
}

impl AddPlanDayExerciseRequest {
    pub fn into_domain(self) -> Result<UpsertPlanDayExerciseInput, String> {
        let name = self.exercise_name.trim().to_string();
        if name.is_empty() {
            return Err("exerciseName cannot be empty".to_string());
        }
        if self.target_sets <= 0 {
            return Err("targetSets must be > 0".to_string());
        }
        if self.target_rep_min <= 0 || self.target_rep_max < self.target_rep_min {
            return Err("targetRepMin must be > 0 and <= targetRepMax".to_string());
        }
        if let Some(rir) = self.target_rir
            && !(0.0..=10.0).contains(&rir)
        {
            return Err("targetRir must be between 0 and 10".to_string());
        }
        Ok(UpsertPlanDayExerciseInput {
            exercise_name: name,
            target_sets: self.target_sets,
            target_rep_min: self.target_rep_min,
            target_rep_max: self.target_rep_max,
            target_rir: self.target_rir,
            notes: self.notes,
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplacePlanDayExerciseRequest {
    pub exercise_name: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanDayResponse {
    pub day: PlanDay,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExercisesResponse {
    pub exercises: Vec<Exercise>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListSessionsQuery {
    pub limit: Option<i64>,
    pub before: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionsResponse {
    pub sessions: Vec<WorkoutSession>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncSetDto {
    pub id: Uuid,
    pub exercise_id: Option<Uuid>,
    pub exercise_name: String,
    pub plan_day_exercise_id: Option<Uuid>,
    pub set_number: i32,
    pub weight: f64,
    #[serde(default = "default_unit")]
    pub unit: WeightUnit,
    pub reps: i32,
    pub rir: Option<f64>,
    #[serde(default)]
    pub is_warmup: bool,
    pub notes: Option<String>,
    pub logged_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncSessionDto {
    pub id: Uuid,
    pub plan_day_id: Option<Uuid>,
    pub title: String,
    pub started_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub bodyweight: Option<f64>,
    #[serde(default = "default_unit")]
    pub bodyweight_unit: WeightUnit,
    pub notes: Option<String>,
    pub sets: Vec<SyncSetDto>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncSessionsRequest {
    pub sessions: Vec<SyncSessionDto>,
}

impl SyncSessionsRequest {
    pub fn into_domain(self) -> Result<Vec<SyncSessionInput>, String> {
        let mut out = Vec::with_capacity(self.sessions.len());
        for s in self.sessions {
            if s.title.trim().is_empty() {
                return Err(format!("Session {} title cannot be empty", s.id));
            }
            if let Some(bw) = s.bodyweight
                && bw <= 0.0
            {
                return Err(format!("Session {} bodyweight must be > 0", s.id));
            }
            let mut sets = Vec::with_capacity(s.sets.len());
            for set in s.sets {
                if set.exercise_name.trim().is_empty() {
                    return Err(format!("Set {} exerciseName cannot be empty", set.id));
                }
                if set.set_number <= 0 {
                    return Err(format!("Set {} setNumber must be > 0", set.id));
                }
                if set.weight < 0.0 || !set.weight.is_finite() {
                    return Err(format!("Set {} weight must be >= 0", set.id));
                }
                if set.reps < 0 {
                    return Err(format!("Set {} reps must be >= 0", set.id));
                }
                if let Some(rir) = set.rir
                    && !(0.0..=10.0).contains(&rir)
                {
                    return Err(format!("Set {} rir must be between 0 and 10", set.id));
                }
                sets.push(SyncSetInput {
                    id: set.id,
                    exercise_id: set.exercise_id,
                    exercise_name: set.exercise_name.trim().to_string(),
                    plan_day_exercise_id: set.plan_day_exercise_id,
                    set_number: set.set_number,
                    weight: set.weight,
                    unit: set.unit,
                    reps: set.reps,
                    rir: set.rir,
                    is_warmup: set.is_warmup,
                    notes: set.notes,
                    logged_at: set.logged_at.unwrap_or(s.started_at),
                });
            }
            out.push(SyncSessionInput {
                id: s.id,
                plan_day_id: s.plan_day_id,
                title: s.title.trim().to_string(),
                started_at: s.started_at,
                completed_at: s.completed_at,
                bodyweight: s.bodyweight,
                bodyweight_unit: s.bodyweight_unit,
                notes: s.notes,
                sets,
            });
        }
        Ok(out)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateTokenRequest {
    pub name: String,
    pub scopes: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateTokenResponse {
    /// Raw Bearer token — shown only once on creation.
    pub token: String,
    pub metadata: ApiTokenMetadata,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListTokensResponse {
    pub tokens: Vec<ApiTokenMetadata>,
}

fn default_unit() -> WeightUnit {
    WeightUnit::Lb
}
