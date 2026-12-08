use std::{collections::HashMap, sync::RwLock};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::{
    config::DEFAULT_PERSONAL_USER_ID,
    domain::{
        models::{
            ApiTokenMetadata, Exercise, OAuthAuthorizationCode, OAuthClient, OAuthRefreshToken,
            OidcIdentityInput, OidcLoginState, PlanDay, PrescribedExercise, SetEntry,
            SyncSessionInput, SyncSessionsResult, UpsertPlanDayExerciseInput, User, WeightUnit,
            WorkoutPlan, WorkoutSession,
        },
        plan_parser::ParsedPlan,
    },
    error::{AppError, AppResult},
    repo::GymRepository,
};

#[derive(Default)]
struct MemoryState {
    users: HashMap<Uuid, User>,
    identities: HashMap<(String, String), Uuid>,
    oidc_login_states: HashMap<String, OidcLoginState>,
    tokens_by_hash: HashMap<String, ApiTokenMetadata>,
    oauth_clients: HashMap<String, OAuthClient>,
    oauth_auth_codes: HashMap<String, OAuthAuthorizationCode>,
    oauth_refresh_tokens: HashMap<String, OAuthRefreshToken>,
    exercises: Vec<Exercise>,
    plans: Vec<WorkoutPlan>,
    sessions: HashMap<Uuid, WorkoutSession>,
}

/// Thread-safe in-memory repository for fast unit and HTTP/MCP integration tests.
pub struct InMemoryRepo {
    state: RwLock<MemoryState>,
}

impl InMemoryRepo {
    pub fn seeded() -> Self {
        let now = Utc::now();
        let mut state = MemoryState::default();

        state.users.insert(
            DEFAULT_PERSONAL_USER_ID,
            User {
                id: DEFAULT_PERSONAL_USER_ID,
                display_name: "Personal".to_string(),
                email: None,
                created_at: now,
                updated_at: now,
            },
        );

        let builtin = [
            ("Barbell Squat", "Legs", "Barbell", 4, 6, 10),
            ("Incline Chest Press Machine", "Chest", "Machine", 4, 8, 12),
            ("Lat Pulldown", "Back", "Cable", 4, 8, 12),
            ("Seated Leg Curl", "Legs", "Machine", 3, 10, 15),
            ("Machine Lateral Raise", "Shoulders", "Machine", 4, 12, 20),
            ("Face Pull", "Shoulders", "Cable", 2, 15, 20),
            ("Rope Pushdown", "Arms", "Cable", 3, 10, 15),
            ("Standing DB Curl", "Arms", "Dumbbell", 3, 10, 15),
        ];

        let plan_id = Uuid::new_v4();
        let day_a_id = Uuid::new_v4();
        let mut prescribed = Vec::new();

        for (idx, (name, muscle, equip, sets, rmin, rmax)) in builtin.into_iter().enumerate() {
            let ex = Exercise {
                id: Uuid::new_v4(),
                owner_user_id: None,
                name: name.to_string(),
                muscle_group: muscle.to_string(),
                equipment: Some(equip.to_string()),
                default_unit: WeightUnit::Lb,
                notes: None,
            };
            state.exercises.push(ex.clone());
            prescribed.push(PrescribedExercise {
                id: Uuid::new_v4(),
                exercise: ex,
                sort_order: (idx + 1) as i32,
                target_sets: sets,
                target_rep_min: rmin,
                target_rep_max: rmax,
                target_rir: None,
                notes: None,
            });
        }

        state.plans.push(WorkoutPlan {
            id: plan_id,
            user_id: DEFAULT_PERSONAL_USER_ID,
            name: "Full Body Split".to_string(),
            description: Some("Personal hypertrophy & strength split".to_string()),
            is_active: true,
            days: vec![PlanDay {
                id: day_a_id,
                plan_id,
                name: "DAY A".to_string(),
                day_order: 1,
                focus_subtitle: Some("Squat · Incline · Pulldown · Shoulders & Arms".to_string()),
                notes: None,
                exercises: prescribed,
            }],
        });

        Self {
            state: RwLock::new(state),
        }
    }

    fn resolve_or_create_inner(state: &mut MemoryState, user_id: Uuid, raw_name: &str) -> Exercise {
        let trimmed = raw_name.trim();
        // Prefer user-owned match, then global built-in match (case-insensitive)
        if let Some(ex) = state
            .exercises
            .iter()
            .find(|e| e.owner_user_id == Some(user_id) && e.name.eq_ignore_ascii_case(trimmed))
        {
            return ex.clone();
        }
        if let Some(ex) = state
            .exercises
            .iter()
            .find(|e| e.owner_user_id.is_none() && e.name.eq_ignore_ascii_case(trimmed))
        {
            return ex.clone();
        }
        let created = Exercise {
            id: Uuid::new_v4(),
            owner_user_id: Some(user_id),
            name: trimmed.to_string(),
            muscle_group: "Custom".to_string(),
            equipment: None,
            default_unit: WeightUnit::Lb,
            notes: None,
        };
        state.exercises.push(created.clone());
        created
    }
}

#[async_trait]
impl GymRepository for InMemoryRepo {
    async fn ping(&self) -> AppResult<()> {
        Ok(())
    }

    async fn get_user(&self, user_id: Uuid) -> AppResult<Option<User>> {
        let state = self.state.read().unwrap();
        Ok(state.users.get(&user_id).cloned())
    }

    async fn delete_user(&self, user_id: Uuid) -> AppResult<bool> {
        let mut state = self.state.write().unwrap();
        let existed = state.users.remove(&user_id).is_some();
        if existed {
            state.identities.retain(|_, uid| *uid != user_id);
            state.tokens_by_hash.retain(|_, t| t.user_id != user_id);
            state.oauth_auth_codes.retain(|_, c| c.user_id != user_id);
            state
                .oauth_refresh_tokens
                .retain(|_, t| t.user_id != user_id);
            state.plans.retain(|p| p.user_id != user_id);
            state.sessions.retain(|_, s| s.user_id != user_id);
            state.exercises.retain(|e| e.owner_user_id != Some(user_id));
        }
        Ok(existed)
    }

    async fn verify_api_token(&self, token_hash: &str) -> AppResult<Option<ApiTokenMetadata>> {
        let mut state = self.state.write().unwrap();
        let now = Utc::now();
        let Some(token) = state.tokens_by_hash.get_mut(token_hash) else {
            return Ok(None);
        };
        if token.revoked_at.is_some() {
            return Ok(None);
        }
        if let Some(exp) = token.expires_at
            && exp <= now
        {
            return Ok(None);
        }
        token.last_used_at = Some(now);
        Ok(Some(token.clone()))
    }

    async fn upsert_named_token(
        &self,
        user_id: Uuid,
        name: &str,
        token_hash: &str,
        scopes: &[String],
    ) -> AppResult<ApiTokenMetadata> {
        let mut state = self.state.write().unwrap();
        // Remove previous hash for same (user_id, name)
        state
            .tokens_by_hash
            .retain(|_, v| !(v.user_id == user_id && v.name == name));

        let record = ApiTokenMetadata {
            id: Uuid::new_v4(),
            user_id,
            name: name.to_string(),
            scopes: scopes.to_vec(),
            last_used_at: None,
            expires_at: None,
            revoked_at: None,
            created_at: Utc::now(),
        };
        state
            .tokens_by_hash
            .insert(token_hash.to_string(), record.clone());
        Ok(record)
    }

    async fn create_expiring_token(
        &self,
        user_id: Uuid,
        name: &str,
        token_hash: &str,
        scopes: &[String],
        expires_at: DateTime<Utc>,
    ) -> AppResult<ApiTokenMetadata> {
        let mut state = self.state.write().unwrap();
        state
            .tokens_by_hash
            .retain(|_, v| !(v.user_id == user_id && v.name == name));

        let record = ApiTokenMetadata {
            id: Uuid::new_v4(),
            user_id,
            name: name.to_string(),
            scopes: scopes.to_vec(),
            last_used_at: None,
            expires_at: Some(expires_at),
            revoked_at: None,
            created_at: Utc::now(),
        };
        state
            .tokens_by_hash
            .insert(token_hash.to_string(), record.clone());
        Ok(record)
    }

    async fn create_oauth_client(&self, client: &OAuthClient) -> AppResult<OAuthClient> {
        let mut state = self.state.write().unwrap();
        state
            .oauth_clients
            .insert(client.client_id.clone(), client.clone());
        Ok(client.clone())
    }

    async fn get_oauth_client(&self, client_id: &str) -> AppResult<Option<OAuthClient>> {
        let state = self.state.read().unwrap();
        Ok(state.oauth_clients.get(client_id).cloned())
    }

    async fn create_oauth_auth_code(&self, code: &OAuthAuthorizationCode) -> AppResult<()> {
        let mut state = self.state.write().unwrap();
        state
            .oauth_auth_codes
            .insert(code.code_hash.clone(), code.clone());
        Ok(())
    }

    async fn consume_oauth_auth_code(
        &self,
        code_hash: &str,
    ) -> AppResult<Option<OAuthAuthorizationCode>> {
        let mut state = self.state.write().unwrap();
        let now = Utc::now();
        let Some(entry) = state.oauth_auth_codes.get_mut(code_hash) else {
            return Ok(None);
        };
        if entry.used_at.is_some() || entry.expires_at <= now {
            return Ok(None);
        }
        entry.used_at = Some(now);
        Ok(Some(entry.clone()))
    }

    async fn create_oauth_refresh_token(&self, token: &OAuthRefreshToken) -> AppResult<()> {
        let mut state = self.state.write().unwrap();
        state
            .oauth_refresh_tokens
            .insert(token.token_hash.clone(), token.clone());
        Ok(())
    }

    async fn consume_oauth_refresh_token(
        &self,
        token_hash: &str,
    ) -> AppResult<Option<OAuthRefreshToken>> {
        let mut state = self.state.write().unwrap();
        let now = Utc::now();
        let Some(entry) = state.oauth_refresh_tokens.get_mut(token_hash) else {
            return Ok(None);
        };
        if entry.revoked_at.is_some() || entry.expires_at <= now {
            return Ok(None);
        }
        entry.revoked_at = Some(now);
        Ok(Some(entry.clone()))
    }

    async fn prune_expired_oauth_records(&self) -> AppResult<u64> {
        let mut state = self.state.write().unwrap();
        let now = Utc::now();
        let before = state.oauth_auth_codes.len()
            + state.oauth_refresh_tokens.len()
            + state.tokens_by_hash.len()
            + state.oidc_login_states.len();

        state
            .oauth_auth_codes
            .retain(|_, c| c.used_at.is_none() && c.expires_at > now);
        state
            .oauth_refresh_tokens
            .retain(|_, t| t.revoked_at.is_none() && t.expires_at > now);
        state
            .tokens_by_hash
            .retain(|_, t| t.expires_at.map(|e| e > now).unwrap_or(true));
        state
            .oidc_login_states
            .retain(|_, s| s.used_at.is_none() && s.expires_at > now);

        let after = state.oauth_auth_codes.len()
            + state.oauth_refresh_tokens.len()
            + state.tokens_by_hash.len()
            + state.oidc_login_states.len();
        Ok(before.saturating_sub(after) as u64)
    }

    async fn resolve_or_create_oidc_user(&self, input: &OidcIdentityInput) -> AppResult<User> {
        let mut state = self.state.write().unwrap();
        let now = Utc::now();
        let key = (input.provider.clone(), input.subject.clone());

        let clean_email = input
            .email
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let clean_name = input
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        if let Some(&existing_user_id) = state.identities.get(&key)
            && let Some(user) = state.users.get_mut(&existing_user_id)
        {
            if user.email.is_none() && input.email_verified {
                user.email = clean_email.clone();
            }
            return Ok(user.clone());
        }

        let matched_user_id = if input.email_verified {
            if let Some(ref email) = clean_email {
                if let Some(ref owner_email) = input.owner_email
                    && owner_email.eq_ignore_ascii_case(email)
                    && state.users.contains_key(&input.owner_user_id)
                {
                    Some(input.owner_user_id)
                } else {
                    state
                        .users
                        .values()
                        .find(|u| {
                            u.email
                                .as_deref()
                                .is_some_and(|e| e.eq_ignore_ascii_case(email))
                        })
                        .map(|u| u.id)
                }
            } else {
                None
            }
        } else {
            None
        };

        let user = if let Some(user_id) = matched_user_id {
            let user = state.users.get_mut(&user_id).expect("matched user exists");
            if user.email.is_none() && input.email_verified {
                user.email = clean_email.clone();
            }
            if user.display_name == "Personal"
                && let Some(ref name) = clean_name
            {
                user.display_name = name.clone();
            }
            user.updated_at = now;
            let cloned = user.clone();
            state.identities.insert(key, user_id);
            cloned
        } else {
            let user_id = Uuid::new_v4();
            let display_name = clean_name
                .or_else(|| {
                    clean_email
                        .as_deref()
                        .and_then(|e| e.split('@').next())
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string)
                })
                .unwrap_or_else(|| "PlainSets User".to_string());
            let user = User {
                id: user_id,
                display_name,
                email: if input.email_verified {
                    clean_email
                } else {
                    None
                },
                created_at: now,
                updated_at: now,
            };
            state.users.insert(user_id, user.clone());
            state.identities.insert(key, user_id);
            user
        };

        Ok(user)
    }

    async fn create_oidc_login_state(&self, login_state: &OidcLoginState) -> AppResult<()> {
        let mut state = self.state.write().unwrap();
        state
            .oidc_login_states
            .insert(login_state.state_hash.clone(), login_state.clone());
        Ok(())
    }

    async fn consume_oidc_login_state(
        &self,
        state_hash: &str,
    ) -> AppResult<Option<OidcLoginState>> {
        let mut state = self.state.write().unwrap();
        let now = Utc::now();
        let Some(entry) = state.oidc_login_states.get_mut(state_hash) else {
            return Ok(None);
        };
        if entry.used_at.is_some() || entry.expires_at <= now {
            return Ok(None);
        }
        entry.used_at = Some(now);
        Ok(Some(entry.clone()))
    }

    async fn list_api_tokens(&self, user_id: Uuid) -> AppResult<Vec<ApiTokenMetadata>> {
        let state = self.state.read().unwrap();
        let mut list: Vec<ApiTokenMetadata> = state
            .tokens_by_hash
            .values()
            .filter(|t| t.user_id == user_id)
            .cloned()
            .collect();
        list.sort_by_key(|t| t.created_at);
        Ok(list)
    }

    async fn revoke_api_token(&self, user_id: Uuid, token_id: Uuid) -> AppResult<bool> {
        let mut state = self.state.write().unwrap();
        for token in state.tokens_by_hash.values_mut() {
            if token.user_id == user_id && token.id == token_id && token.revoked_at.is_none() {
                token.revoked_at = Some(Utc::now());
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn get_active_plan(&self, user_id: Uuid) -> AppResult<Option<WorkoutPlan>> {
        let state = self.state.read().unwrap();
        Ok(state
            .plans
            .iter()
            .find(|p| p.user_id == user_id && p.is_active)
            .cloned())
    }

    async fn list_plans(&self, user_id: Uuid) -> AppResult<Vec<WorkoutPlan>> {
        let state = self.state.read().unwrap();
        let mut plans: Vec<WorkoutPlan> = state
            .plans
            .iter()
            .filter(|p| p.user_id == user_id)
            .cloned()
            .collect();
        plans.sort_by_key(|p| !p.is_active);
        Ok(plans)
    }

    async fn activate_plan(&self, user_id: Uuid, plan_id: Uuid) -> AppResult<Option<WorkoutPlan>> {
        let mut state = self.state.write().unwrap();
        if !state
            .plans
            .iter()
            .any(|p| p.user_id == user_id && p.id == plan_id)
        {
            return Ok(None);
        }
        let mut activated = None;
        for plan in &mut state.plans {
            if plan.user_id == user_id {
                plan.is_active = plan.id == plan_id;
                if plan.is_active {
                    activated = Some(plan.clone());
                }
            }
        }
        Ok(activated)
    }

    async fn delete_plan(&self, user_id: Uuid, plan_id: Uuid) -> AppResult<bool> {
        let mut state = self.state.write().unwrap();
        let before = state.plans.len();
        state
            .plans
            .retain(|p| !(p.user_id == user_id && p.id == plan_id));
        Ok(state.plans.len() < before)
    }

    async fn import_plan(&self, user_id: Uuid, parsed: &ParsedPlan) -> AppResult<WorkoutPlan> {
        let mut state = self.state.write().unwrap();
        for plan in &mut state.plans {
            if plan.user_id == user_id {
                plan.is_active = false;
            }
        }

        let plan_id = Uuid::new_v4();
        let mut days = Vec::with_capacity(parsed.days.len());

        for (day_idx, parsed_day) in parsed.days.iter().enumerate() {
            let day_id = Uuid::new_v4();
            let mut prescribed = Vec::with_capacity(parsed_day.exercises.len());
            for (ex_idx, ex) in parsed_day.exercises.iter().enumerate() {
                let resolved = Self::resolve_or_create_inner(&mut state, user_id, &ex.name);
                prescribed.push(PrescribedExercise {
                    id: Uuid::new_v4(),
                    exercise: resolved,
                    sort_order: (ex_idx + 1) as i32,
                    target_sets: ex.target_sets,
                    target_rep_min: ex.rep_min,
                    target_rep_max: ex.rep_max,
                    target_rir: None,
                    notes: None,
                });
            }

            let subtitle = prescribed
                .iter()
                .take(3)
                .map(|p| p.exercise.name.as_str())
                .collect::<Vec<_>>()
                .join(" · ");

            days.push(PlanDay {
                id: day_id,
                plan_id,
                name: parsed_day.name.clone(),
                day_order: (day_idx + 1) as i32,
                focus_subtitle: Some(subtitle),
                notes: None,
                exercises: prescribed,
            });
        }

        let plan = WorkoutPlan {
            id: plan_id,
            user_id,
            name: parsed.plan_name.clone(),
            description: Some(format!("{}-day split", days.len())),
            is_active: true,
            days,
        };
        state.plans.push(plan.clone());
        Ok(plan)
    }

    async fn add_exercise_to_plan_day(
        &self,
        user_id: Uuid,
        plan_day_id: Uuid,
        input: UpsertPlanDayExerciseInput,
    ) -> AppResult<PlanDay> {
        let mut state = self.state.write().unwrap();
        let resolved = Self::resolve_or_create_inner(&mut state, user_id, &input.exercise_name);

        let Some(day) = state
            .plans
            .iter_mut()
            .filter(|p| p.user_id == user_id)
            .flat_map(|p| p.days.iter_mut())
            .find(|d| d.id == plan_day_id)
        else {
            return Err(AppError::NotFound(format!(
                "Plan day {plan_day_id} not found"
            )));
        };

        let next_order = day
            .exercises
            .iter()
            .map(|e| e.sort_order)
            .max()
            .unwrap_or(0)
            + 1;

        day.exercises.push(PrescribedExercise {
            id: Uuid::new_v4(),
            exercise: resolved,
            sort_order: next_order,
            target_sets: input.target_sets,
            target_rep_min: input.target_rep_min,
            target_rep_max: input.target_rep_max,
            target_rir: input.target_rir,
            notes: input.notes,
        });

        Ok(day.clone())
    }

    async fn upsert_plan_day(
        &self,
        user_id: Uuid,
        day_name: &str,
        exercises: Vec<UpsertPlanDayExerciseInput>,
        focus_subtitle: Option<String>,
    ) -> AppResult<PlanDay> {
        let mut state = self.state.write().unwrap();

        let mut resolved_items = Vec::with_capacity(exercises.len());
        for (idx, item) in exercises.into_iter().enumerate() {
            let ex = Self::resolve_or_create_inner(&mut state, user_id, &item.exercise_name);
            resolved_items.push(PrescribedExercise {
                id: Uuid::new_v4(),
                exercise: ex,
                sort_order: (idx + 1) as i32,
                target_sets: item.target_sets,
                target_rep_min: item.target_rep_min,
                target_rep_max: item.target_rep_max,
                target_rir: item.target_rir,
                notes: item.notes,
            });
        }

        let subtitle = focus_subtitle.or_else(|| {
            Some(
                resolved_items
                    .iter()
                    .take(3)
                    .map(|p| p.exercise.name.as_str())
                    .collect::<Vec<_>>()
                    .join(" · "),
            )
        });

        let plan_idx = match state
            .plans
            .iter()
            .position(|p| p.user_id == user_id && p.is_active)
        {
            Some(idx) => idx,
            None => {
                let plan_id = Uuid::new_v4();
                state.plans.push(WorkoutPlan {
                    id: plan_id,
                    user_id,
                    name: "My Split".to_string(),
                    description: None,
                    is_active: true,
                    days: Vec::new(),
                });
                state.plans.len() - 1
            }
        };

        let plan = &mut state.plans[plan_idx];
        if let Some(existing) = plan
            .days
            .iter_mut()
            .find(|d| d.name.eq_ignore_ascii_case(day_name.trim()))
        {
            existing.focus_subtitle = subtitle;
            existing.exercises = resolved_items;
            return Ok(existing.clone());
        }

        let next_order = plan.days.iter().map(|d| d.day_order).max().unwrap_or(0) + 1;
        let new_day = PlanDay {
            id: Uuid::new_v4(),
            plan_id: plan.id,
            name: day_name.trim().to_string(),
            day_order: next_order,
            focus_subtitle: subtitle,
            notes: None,
            exercises: resolved_items,
        };
        plan.days.push(new_day.clone());
        Ok(new_day)
    }

    async fn replace_plan_day_exercise(
        &self,
        user_id: Uuid,
        plan_day_id: Uuid,
        prescribed_id: Uuid,
        new_exercise_name: &str,
    ) -> AppResult<PlanDay> {
        let trimmed = new_exercise_name.trim();
        if trimmed.is_empty() {
            return Err(AppError::BadRequest(
                "Exercise name cannot be empty".to_string(),
            ));
        }
        let mut state = self.state.write().unwrap();
        let resolved = Self::resolve_or_create_inner(&mut state, user_id, trimmed);

        for plan in &mut state.plans {
            if plan.user_id != user_id {
                continue;
            }
            if let Some(day) = plan.days.iter_mut().find(|d| d.id == plan_day_id) {
                let Some(rx) = day.exercises.iter_mut().find(|e| e.id == prescribed_id) else {
                    return Err(AppError::NotFound(format!(
                        "Prescribed exercise {prescribed_id} not found"
                    )));
                };
                rx.exercise = resolved;
                return Ok(day.clone());
            }
        }
        Err(AppError::NotFound(format!(
            "Plan day {plan_day_id} not found"
        )))
    }

    async fn delete_plan_day(&self, user_id: Uuid, plan_day_id: Uuid) -> AppResult<bool> {
        let mut state = self.state.write().unwrap();
        for plan in &mut state.plans {
            if plan.user_id != user_id {
                continue;
            }
            let before = plan.days.len();
            plan.days.retain(|d| d.id != plan_day_id);
            if plan.days.len() < before {
                for (idx, d) in plan.days.iter_mut().enumerate() {
                    d.day_order = (idx + 1) as i32;
                }
                for session in state.sessions.values_mut() {
                    if session.user_id == user_id && session.plan_day_id == Some(plan_day_id) {
                        session.plan_day_id = None;
                    }
                }
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn delete_plan_day_by_name(&self, user_id: Uuid, day_name: &str) -> AppResult<bool> {
        let trimmed = day_name.trim();
        if trimmed.is_empty() {
            return Ok(false);
        }
        let mut state = self.state.write().unwrap();
        let Some(plan) = state
            .plans
            .iter_mut()
            .find(|p| p.user_id == user_id && p.is_active)
        else {
            return Ok(false);
        };
        let Some(pos) = plan
            .days
            .iter()
            .position(|d| d.name.eq_ignore_ascii_case(trimmed))
        else {
            return Ok(false);
        };
        let removed_id = plan.days.remove(pos).id;
        for (idx, d) in plan.days.iter_mut().enumerate() {
            d.day_order = (idx + 1) as i32;
        }
        for session in state.sessions.values_mut() {
            if session.user_id == user_id && session.plan_day_id == Some(removed_id) {
                session.plan_day_id = None;
            }
        }
        Ok(true)
    }

    async fn list_exercises(&self, user_id: Uuid) -> AppResult<Vec<Exercise>> {
        let state = self.state.read().unwrap();
        let mut list: Vec<Exercise> = state
            .exercises
            .iter()
            .filter(|e| e.owner_user_id.is_none() || e.owner_user_id == Some(user_id))
            .cloned()
            .collect();
        list.sort_by_key(|a| a.name.to_lowercase());
        Ok(list)
    }

    async fn resolve_or_create_exercise(&self, user_id: Uuid, name: &str) -> AppResult<Exercise> {
        let mut state = self.state.write().unwrap();
        Ok(Self::resolve_or_create_inner(&mut state, user_id, name))
    }

    async fn list_sessions(
        &self,
        user_id: Uuid,
        limit: i64,
        before: Option<DateTime<Utc>>,
    ) -> AppResult<Vec<WorkoutSession>> {
        let state = self.state.read().unwrap();
        let mut list: Vec<WorkoutSession> = state
            .sessions
            .values()
            .filter(|s| s.user_id == user_id)
            .filter(|s| before.map(|b| s.started_at < b).unwrap_or(true))
            .cloned()
            .collect();
        list.sort_by_key(|a| std::cmp::Reverse(a.started_at));
        list.truncate(limit.clamp(1, 200) as usize);
        Ok(list)
    }

    async fn sync_sessions(
        &self,
        user_id: Uuid,
        sessions: Vec<SyncSessionInput>,
    ) -> AppResult<SyncSessionsResult> {
        let mut state = self.state.write().unwrap();
        let mut synced_session_ids = Vec::with_capacity(sessions.len());
        let mut exercise_id_map = HashMap::new();
        let mut synced_set_count = 0usize;

        for input in sessions {
            if let Some(existing) = state.sessions.get(&input.id)
                && existing.user_id != user_id
            {
                return Err(AppError::Forbidden(format!(
                    "Session {} belongs to another user",
                    input.id
                )));
            }

            let mut sets = Vec::with_capacity(input.sets.len());
            for set_in in input.sets {
                let canonical =
                    Self::resolve_or_create_inner(&mut state, user_id, &set_in.exercise_name);
                if let Some(client_ex_id) = set_in.exercise_id
                    && client_ex_id != canonical.id
                {
                    exercise_id_map.insert(client_ex_id, canonical.id);
                }
                sets.push(SetEntry {
                    id: set_in.id,
                    session_id: input.id,
                    exercise_id: canonical.id,
                    exercise_name: canonical.name,
                    plan_day_exercise_id: set_in.plan_day_exercise_id,
                    set_number: set_in.set_number,
                    weight: set_in.weight,
                    unit: set_in.unit,
                    reps: set_in.reps,
                    rir: set_in.rir,
                    is_warmup: set_in.is_warmup,
                    notes: set_in.notes,
                    logged_at: set_in.logged_at,
                });
            }

            synced_set_count += sets.len();
            synced_session_ids.push(input.id);

            state.sessions.insert(
                input.id,
                WorkoutSession {
                    id: input.id,
                    user_id,
                    plan_day_id: input.plan_day_id,
                    title: input.title,
                    started_at: input.started_at,
                    completed_at: input.completed_at,
                    bodyweight: input.bodyweight,
                    bodyweight_unit: input.bodyweight_unit,
                    notes: input.notes,
                    sets,
                },
            );
        }

        Ok(SyncSessionsResult {
            synced_session_ids,
            exercise_id_map,
            synced_set_count,
        })
    }

    async fn delete_session(&self, user_id: Uuid, session_id: Uuid) -> AppResult<bool> {
        let mut state = self.state.write().unwrap();
        if let Some(existing) = state.sessions.get(&session_id)
            && existing.user_id == user_id
        {
            state.sessions.remove(&session_id);
            return Ok(true);
        }
        Ok(false)
    }
}
