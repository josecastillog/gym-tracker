use std::{
    collections::HashMap,
    str::FromStr,
    sync::{Arc, RwLock},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rust_decimal::{Decimal, prelude::ToPrimitive};
use sqlx::{
    PgPool, Postgres, Row, Transaction,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use uuid::Uuid;

use crate::{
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

const TOKEN_CACHE_TTL: Duration = Duration::from_secs(60);
const TOKEN_CACHE_MAX_ENTRIES: usize = 1024;
const LAST_USED_STALE_MINUTES: i64 = 5;

#[derive(Clone)]
struct CachedToken {
    token: ApiTokenMetadata,
    cached_at: Instant,
}

#[derive(Clone, Default)]
struct TokenCache {
    entries: Arc<RwLock<HashMap<String, CachedToken>>>,
}

impl TokenCache {
    fn get(&self, token_hash: &str, now_utc: DateTime<Utc>) -> Option<ApiTokenMetadata> {
        let guard = self.entries.read().ok()?;
        let entry = guard.get(token_hash)?;
        if entry.cached_at.elapsed() >= TOKEN_CACHE_TTL {
            return None;
        }
        if let Some(expires_at) = entry.token.expires_at
            && expires_at <= now_utc
        {
            return None;
        }
        Some(entry.token.clone())
    }

    fn insert(&self, token_hash: String, token: ApiTokenMetadata) {
        if let Ok(mut guard) = self.entries.write() {
            if guard.len() >= TOKEN_CACHE_MAX_ENTRIES {
                let now_utc = Utc::now();
                guard.retain(|_, v| {
                    v.cached_at.elapsed() < TOKEN_CACHE_TTL
                        && v.token.expires_at.is_none_or(|exp| exp > now_utc)
                });
                if guard.len() >= TOKEN_CACHE_MAX_ENTRIES {
                    guard.clear();
                }
            }
            guard.insert(
                token_hash,
                CachedToken {
                    token,
                    cached_at: Instant::now(),
                },
            );
        }
    }

    fn invalidate_by_id(&self, token_id: Uuid) {
        if let Ok(mut guard) = self.entries.write() {
            guard.retain(|_, v| v.token.id != token_id);
        }
    }

    fn invalidate_by_name(&self, user_id: Uuid, name: &str) {
        if let Ok(mut guard) = self.entries.write() {
            guard.retain(|_, v| !(v.token.user_id == user_id && v.token.name == name));
        }
    }

    fn invalidate_by_user(&self, user_id: Uuid) {
        if let Ok(mut guard) = self.entries.write() {
            guard.retain(|_, v| v.token.user_id != user_id);
        }
    }
}

#[derive(Clone)]
pub struct PostgresRepo {
    pool: PgPool,
    token_cache: TokenCache,
}

impl PostgresRepo {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            token_cache: TokenCache::default(),
        }
    }

    /// Connects with `statement_cache_capacity(0)` so Neon pooler, Supabase PgBouncer,
    /// and Azure Database for PostgreSQL all work identically.
    pub async fn connect(database_url: &str, max_connections: u32) -> anyhow::Result<Self> {
        let connect_options = PgConnectOptions::from_str(database_url)?.statement_cache_capacity(0);

        let pool = PgPoolOptions::new()
            .max_connections(max_connections)
            .min_connections(0)
            .acquire_timeout(Duration::from_secs(5))
            .idle_timeout(Duration::from_secs(60))
            .connect_with(connect_options)
            .await?;

        Ok(Self::new(pool))
    }

    pub async fn run_migrations(&self) -> anyhow::Result<()> {
        sqlx::migrate!("./migrations").run(&self.pool).await?;
        Ok(())
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    async fn resolve_or_create_exercise_tx(
        tx: &mut Transaction<'_, Postgres>,
        user_id: Uuid,
        raw_name: &str,
    ) -> AppResult<Exercise> {
        let trimmed = raw_name.trim();
        if trimmed.is_empty() {
            return Err(AppError::BadRequest(
                "Exercise name cannot be empty".to_string(),
            ));
        }

        // Check user-owned first, then global built-in
        if let Some(row) = sqlx::query(
            r#"
            select id, owner_user_id, name, muscle_group, equipment, default_unit, notes
            from public.exercises
            where (owner_user_id = $1 or owner_user_id is null)
              and lower(name) = lower($2)
            order by owner_user_id nulls last
            limit 1
            "#,
        )
        .bind(user_id)
        .bind(trimmed)
        .fetch_optional(&mut **tx)
        .await?
        {
            return Ok(row_to_exercise(&row));
        }

        // Auto-create a user-scoped custom exercise
        let row = sqlx::query(
            r#"
            insert into public.exercises (owner_user_id, name, muscle_group, equipment, default_unit)
            values ($1, $2, 'Custom', null, 'lb')
            on conflict (owner_user_id, lower(name)) where owner_user_id is not null
            do update set name = excluded.name
            returning id, owner_user_id, name, muscle_group, equipment, default_unit, notes
            "#,
        )
        .bind(user_id)
        .bind(trimmed)
        .fetch_one(&mut **tx)
        .await?;

        Ok(row_to_exercise(&row))
    }

    async fn load_plan_days_tx(
        tx: &mut Transaction<'_, Postgres>,
        plan_id: Uuid,
    ) -> AppResult<Vec<PlanDay>> {
        let day_rows = sqlx::query(
            r#"
            select id, plan_id, name, day_order, focus_subtitle, notes
            from public.plan_days
            where plan_id = $1
            order by day_order asc
            "#,
        )
        .bind(plan_id)
        .fetch_all(&mut **tx)
        .await?;

        let rx_rows = sqlx::query(
            r#"
            select
              pde.id,
              pde.plan_day_id,
              pde.sort_order,
              pde.target_sets,
              pde.target_rep_min,
              pde.target_rep_max,
              pde.target_rir,
              pde.notes as rx_notes,
              e.id as ex_id,
              e.owner_user_id,
              e.name as ex_name,
              e.muscle_group,
              e.equipment,
              e.default_unit,
              e.notes as ex_notes
            from public.plan_day_exercises pde
            join public.exercises e on e.id = pde.exercise_id
            join public.plan_days pd on pd.id = pde.plan_day_id
            where pd.plan_id = $1
            order by pd.day_order asc, pde.sort_order asc
            "#,
        )
        .bind(plan_id)
        .fetch_all(&mut **tx)
        .await?;

        let mut by_day: HashMap<Uuid, Vec<PrescribedExercise>> = HashMap::new();
        for row in rx_rows {
            let day_id: Uuid = row.get("plan_day_id");
            let exercise = Exercise {
                id: row.get("ex_id"),
                owner_user_id: row.get("owner_user_id"),
                name: row.get("ex_name"),
                muscle_group: row.get("muscle_group"),
                equipment: row.get("equipment"),
                default_unit: WeightUnit::parse(row.get::<String, _>("default_unit").as_str())
                    .unwrap_or(WeightUnit::Lb),
                notes: row.get("ex_notes"),
            };
            let target_rir: Option<Decimal> = row.get("target_rir");
            by_day.entry(day_id).or_default().push(PrescribedExercise {
                id: row.get("id"),
                exercise,
                sort_order: row.get("sort_order"),
                target_sets: row.get("target_sets"),
                target_rep_min: row.get("target_rep_min"),
                target_rep_max: row.get("target_rep_max"),
                target_rir: target_rir.and_then(|d| d.to_f64()),
                notes: row.get("rx_notes"),
            });
        }

        let days = day_rows
            .into_iter()
            .map(|row| {
                let id: Uuid = row.get("id");
                PlanDay {
                    id,
                    plan_id: row.get("plan_id"),
                    name: row.get("name"),
                    day_order: row.get("day_order"),
                    focus_subtitle: row.get("focus_subtitle"),
                    notes: row.get("notes"),
                    exercises: by_day.remove(&id).unwrap_or_default(),
                }
            })
            .collect();

        Ok(days)
    }

    async fn load_single_day_tx(
        tx: &mut Transaction<'_, Postgres>,
        plan_day_id: Uuid,
    ) -> AppResult<PlanDay> {
        let day_row = sqlx::query(
            r#"
            select id, plan_id, name, day_order, focus_subtitle, notes
            from public.plan_days
            where id = $1
            "#,
        )
        .bind(plan_day_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Plan day {plan_day_id} not found")))?;

        let rx_rows = sqlx::query(
            r#"
            select
              pde.id,
              pde.sort_order,
              pde.target_sets,
              pde.target_rep_min,
              pde.target_rep_max,
              pde.target_rir,
              pde.notes as rx_notes,
              e.id as ex_id,
              e.owner_user_id,
              e.name as ex_name,
              e.muscle_group,
              e.equipment,
              e.default_unit,
              e.notes as ex_notes
            from public.plan_day_exercises pde
            join public.exercises e on e.id = pde.exercise_id
            where pde.plan_day_id = $1
            order by pde.sort_order asc
            "#,
        )
        .bind(plan_day_id)
        .fetch_all(&mut **tx)
        .await?;

        let exercises = rx_rows
            .into_iter()
            .map(|row| {
                let exercise = Exercise {
                    id: row.get("ex_id"),
                    owner_user_id: row.get("owner_user_id"),
                    name: row.get("ex_name"),
                    muscle_group: row.get("muscle_group"),
                    equipment: row.get("equipment"),
                    default_unit: WeightUnit::parse(row.get::<String, _>("default_unit").as_str())
                        .unwrap_or(WeightUnit::Lb),
                    notes: row.get("ex_notes"),
                };
                let target_rir: Option<Decimal> = row.get("target_rir");
                PrescribedExercise {
                    id: row.get("id"),
                    exercise,
                    sort_order: row.get("sort_order"),
                    target_sets: row.get("target_sets"),
                    target_rep_min: row.get("target_rep_min"),
                    target_rep_max: row.get("target_rep_max"),
                    target_rir: target_rir.and_then(|d| d.to_f64()),
                    notes: row.get("rx_notes"),
                }
            })
            .collect();

        Ok(PlanDay {
            id: day_row.get("id"),
            plan_id: day_row.get("plan_id"),
            name: day_row.get("name"),
            day_order: day_row.get("day_order"),
            focus_subtitle: day_row.get("focus_subtitle"),
            notes: day_row.get("notes"),
            exercises,
        })
    }
}

#[async_trait]
impl GymRepository for PostgresRepo {
    async fn ping(&self) -> AppResult<()> {
        sqlx::query("select 1").execute(&self.pool).await?;
        Ok(())
    }

    async fn get_user(&self, user_id: Uuid) -> AppResult<Option<User>> {
        let row = sqlx::query(
            r#"
            select id, display_name, email, created_at, updated_at
            from public.users
            where id = $1
            "#,
        )
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.map(|r| User {
            id: r.get("id"),
            display_name: r.get("display_name"),
            email: r.get("email"),
            created_at: r.get("created_at"),
            updated_at: r.get("updated_at"),
        }))
    }

    async fn delete_user(&self, user_id: Uuid) -> AppResult<bool> {
        let mut tx = self.pool.begin().await?;

        // Delete sessions and plans first so `set_entries`/`plan_day_exercises` rows referencing
        // user-owned `exercises` (ON DELETE RESTRICT) are removed before cascading `exercises`.
        sqlx::query("delete from public.workout_sessions where user_id = $1")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;

        sqlx::query("delete from public.workout_plans where user_id = $1")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;

        let result = sqlx::query("delete from public.users where id = $1")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;

        tx.commit().await?;
        self.token_cache.invalidate_by_user(user_id);
        Ok(result.rows_affected() > 0)
    }

    async fn verify_api_token(&self, token_hash: &str) -> AppResult<Option<ApiTokenMetadata>> {
        let now = Utc::now();
        if let Some(cached) = self.token_cache.get(token_hash, now) {
            return Ok(Some(cached));
        }

        let row = sqlx::query(
            r#"
            select id, user_id, name, scopes, last_used_at, expires_at, revoked_at, created_at
            from public.api_tokens
            where token_hash = $1
              and revoked_at is null
              and (expires_at is null or expires_at > now())
            "#,
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await?;

        let Some(mut token) = row.map(|r| row_to_token(&r)) else {
            return Ok(None);
        };

        let stale_cutoff = now - chrono::Duration::minutes(LAST_USED_STALE_MINUTES);
        let is_stale = token
            .last_used_at
            .is_none_or(|last_used| last_used < stale_cutoff);

        if is_stale {
            let _ = sqlx::query(
                r#"
                update public.api_tokens
                set last_used_at = now()
                where id = $1
                  and (last_used_at is null or last_used_at < now() - interval '5 minutes')
                "#,
            )
            .bind(token.id)
            .execute(&self.pool)
            .await;
            token.last_used_at = Some(now);
        }

        self.token_cache
            .insert(token_hash.to_string(), token.clone());
        Ok(Some(token))
    }

    async fn upsert_named_token(
        &self,
        user_id: Uuid,
        name: &str,
        token_hash: &str,
        scopes: &[String],
    ) -> AppResult<ApiTokenMetadata> {
        let row = sqlx::query(
            r#"
            insert into public.api_tokens (user_id, name, token_hash, scopes)
            values ($1, $2, $3, $4)
            on conflict (user_id, name)
            do update set
              token_hash = excluded.token_hash,
              scopes = excluded.scopes,
              revoked_at = null
            returning id, user_id, name, scopes, last_used_at, expires_at, revoked_at, created_at
            "#,
        )
        .bind(user_id)
        .bind(name)
        .bind(token_hash)
        .bind(scopes)
        .fetch_one(&self.pool)
        .await?;

        let token = row_to_token(&row);
        self.token_cache.invalidate_by_name(user_id, name);
        self.token_cache.invalidate_by_id(token.id);
        Ok(token)
    }

    async fn create_expiring_token(
        &self,
        user_id: Uuid,
        name: &str,
        token_hash: &str,
        scopes: &[String],
        expires_at: DateTime<Utc>,
    ) -> AppResult<ApiTokenMetadata> {
        let row = sqlx::query(
            r#"
            insert into public.api_tokens (user_id, name, token_hash, scopes, expires_at)
            values ($1, $2, $3, $4, $5)
            on conflict (user_id, name)
            do update set
              token_hash = excluded.token_hash,
              scopes = excluded.scopes,
              expires_at = excluded.expires_at,
              revoked_at = null
            returning id, user_id, name, scopes, last_used_at, expires_at, revoked_at, created_at
            "#,
        )
        .bind(user_id)
        .bind(name)
        .bind(token_hash)
        .bind(scopes)
        .bind(expires_at)
        .fetch_one(&self.pool)
        .await?;

        let token = row_to_token(&row);
        self.token_cache.invalidate_by_name(user_id, name);
        self.token_cache.invalidate_by_id(token.id);
        Ok(token)
    }

    async fn create_oauth_client(&self, client: &OAuthClient) -> AppResult<OAuthClient> {
        let row = sqlx::query(
            r#"
            insert into public.oauth_clients (
              client_id,
              client_secret_hash,
              client_name,
              redirect_uris,
              grant_types,
              response_types,
              token_endpoint_auth_method,
              scope
            )
            values ($1, $2, $3, $4, $5, $6, $7, $8)
            returning
              client_id,
              client_secret_hash,
              client_name,
              redirect_uris,
              grant_types,
              response_types,
              token_endpoint_auth_method,
              scope,
              created_at
            "#,
        )
        .bind(&client.client_id)
        .bind(&client.client_secret_hash)
        .bind(&client.client_name)
        .bind(&client.redirect_uris)
        .bind(&client.grant_types)
        .bind(&client.response_types)
        .bind(&client.token_endpoint_auth_method)
        .bind(&client.scope)
        .fetch_one(&self.pool)
        .await?;

        Ok(row_to_oauth_client(&row))
    }

    async fn get_oauth_client(&self, client_id: &str) -> AppResult<Option<OAuthClient>> {
        let row = sqlx::query(
            r#"
            select
              client_id,
              client_secret_hash,
              client_name,
              redirect_uris,
              grant_types,
              response_types,
              token_endpoint_auth_method,
              scope,
              created_at
            from public.oauth_clients
            where client_id = $1
            "#,
        )
        .bind(client_id)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.as_ref().map(row_to_oauth_client))
    }

    async fn create_oauth_auth_code(&self, code: &OAuthAuthorizationCode) -> AppResult<()> {
        sqlx::query(
            r#"
            insert into public.oauth_authorization_codes (
              code_hash,
              client_id,
              user_id,
              redirect_uri,
              code_challenge,
              code_challenge_method,
              scope,
              resource,
              expires_at
            )
            values ($1, $2, $3, $4, $5, $6, $7, $8, $9)
            "#,
        )
        .bind(&code.code_hash)
        .bind(&code.client_id)
        .bind(code.user_id)
        .bind(&code.redirect_uri)
        .bind(&code.code_challenge)
        .bind(&code.code_challenge_method)
        .bind(&code.scope)
        .bind(&code.resource)
        .bind(code.expires_at)
        .execute(&self.pool)
        .await?;

        Ok(())
    }

    async fn consume_oauth_auth_code(
        &self,
        code_hash: &str,
    ) -> AppResult<Option<OAuthAuthorizationCode>> {
        let row = sqlx::query(
            r#"
            update public.oauth_authorization_codes
            set used_at = now()
            where code_hash = $1
              and used_at is null
              and expires_at > now()
            returning
              code_hash,
              client_id,
              user_id,
              redirect_uri,
              code_challenge,
              code_challenge_method,
              scope,
              resource,
              expires_at,
              used_at,
              created_at
            "#,
        )
        .bind(code_hash)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.map(|r| OAuthAuthorizationCode {
            code_hash: r.get("code_hash"),
            client_id: r.get("client_id"),
            user_id: r.get("user_id"),
            redirect_uri: r.get("redirect_uri"),
            code_challenge: r.get("code_challenge"),
            code_challenge_method: r.get("code_challenge_method"),
            scope: r.get("scope"),
            resource: r.get("resource"),
            expires_at: r.get("expires_at"),
            used_at: r.get("used_at"),
            created_at: r.get("created_at"),
        }))
    }

    async fn create_oauth_refresh_token(&self, token: &OAuthRefreshToken) -> AppResult<()> {
        sqlx::query(
            r#"
            insert into public.oauth_refresh_tokens (
              token_hash,
              client_id,
              user_id,
              scope,
              expires_at
            )
            values ($1, $2, $3, $4, $5)
            "#,
        )
        .bind(&token.token_hash)
        .bind(&token.client_id)
        .bind(token.user_id)
        .bind(&token.scope)
        .bind(token.expires_at)
        .execute(&self.pool)
        .await?;

        Ok(())
    }

    async fn consume_oauth_refresh_token(
        &self,
        token_hash: &str,
    ) -> AppResult<Option<OAuthRefreshToken>> {
        let row = sqlx::query(
            r#"
            update public.oauth_refresh_tokens
            set revoked_at = now()
            where token_hash = $1
              and revoked_at is null
              and expires_at > now()
            returning
              token_hash,
              client_id,
              user_id,
              scope,
              expires_at,
              revoked_at,
              created_at
            "#,
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.map(|r| OAuthRefreshToken {
            token_hash: r.get("token_hash"),
            client_id: r.get("client_id"),
            user_id: r.get("user_id"),
            scope: r.get("scope"),
            expires_at: r.get("expires_at"),
            revoked_at: r.get("revoked_at"),
            created_at: r.get("created_at"),
        }))
    }

    async fn prune_expired_oauth_records(&self) -> AppResult<u64> {
        let deleted_codes = sqlx::query(
            r#"
            delete from public.oauth_authorization_codes
            where expires_at < now() - interval '1 hour'
               or (used_at is not null and used_at < now() - interval '1 hour')
            "#,
        )
        .execute(&self.pool)
        .await?
        .rows_affected();

        let deleted_refresh = sqlx::query(
            r#"
            delete from public.oauth_refresh_tokens
            where expires_at < now() - interval '1 day'
               or (revoked_at is not null and revoked_at < now() - interval '1 day')
            "#,
        )
        .execute(&self.pool)
        .await?
        .rows_affected();

        let deleted_tokens = sqlx::query(
            r#"
            delete from public.api_tokens
            where expires_at is not null
              and expires_at < now() - interval '1 day'
            "#,
        )
        .execute(&self.pool)
        .await?
        .rows_affected();

        let deleted_states = sqlx::query(
            r#"
            delete from public.oidc_login_states
            where expires_at < now() - interval '1 hour'
               or (used_at is not null and used_at < now() - interval '1 hour')
            "#,
        )
        .execute(&self.pool)
        .await?
        .rows_affected();

        Ok(deleted_codes + deleted_refresh + deleted_tokens + deleted_states)
    }

    async fn resolve_or_create_oidc_user(&self, input: &OidcIdentityInput) -> AppResult<User> {
        let mut tx = self.pool.begin().await?;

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

        // 1. Existing external identity link
        if let Some(row) = sqlx::query(
            r#"
            select u.id, u.display_name, u.email, u.created_at, u.updated_at
            from public.user_identities ui
            join public.users u on u.id = ui.user_id
            where ui.provider = $1 and ui.subject = $2
            "#,
        )
        .bind(&input.provider)
        .bind(&input.subject)
        .fetch_optional(&mut *tx)
        .await?
        {
            tx.commit().await?;
            return Ok(User {
                id: row.get("id"),
                display_name: row.get("display_name"),
                email: row.get("email"),
                created_at: row.get("created_at"),
                updated_at: row.get("updated_at"),
            });
        }

        // 2. Optional owner-email auto-link to existing personal user, or match by verified email
        let mut target_user_id: Option<Uuid> = None;
        if input.email_verified
            && let Some(ref email) = clean_email
        {
            if let Some(ref owner_email) = input.owner_email
                && owner_email.eq_ignore_ascii_case(email)
            {
                let exists: Option<Uuid> =
                    sqlx::query_scalar("select id from public.users where id = $1")
                        .bind(input.owner_user_id)
                        .fetch_optional(&mut *tx)
                        .await?;
                target_user_id = exists;
            }

            if target_user_id.is_none() {
                target_user_id = sqlx::query_scalar(
                    "select id from public.users where lower(email) = lower($1) limit 1",
                )
                .bind(email)
                .fetch_optional(&mut *tx)
                .await?;
            }
        }

        let user_row = if let Some(user_id) = target_user_id {
            sqlx::query(
                r#"
                update public.users
                set
                  email = coalesce(email, $2),
                  display_name = case
                    when display_name = 'Personal' and $3 is not null then $3
                    else display_name
                  end,
                  updated_at = now()
                where id = $1
                returning id, display_name, email, created_at, updated_at
                "#,
            )
            .bind(user_id)
            .bind(if input.email_verified {
                clean_email.as_deref()
            } else {
                None
            })
            .bind(clean_name.as_deref())
            .fetch_one(&mut *tx)
            .await?
        } else {
            let display_name = clean_name
                .or_else(|| {
                    clean_email
                        .as_deref()
                        .and_then(|e| e.split('@').next())
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string)
                })
                .unwrap_or_else(|| "PlainSets User".to_string());

            sqlx::query(
                r#"
                insert into public.users (display_name, email)
                values ($1, $2)
                returning id, display_name, email, created_at, updated_at
                "#,
            )
            .bind(&display_name)
            .bind(if input.email_verified {
                clean_email.as_deref()
            } else {
                None
            })
            .fetch_one(&mut *tx)
            .await?
        };

        let user_id: Uuid = user_row.get("id");
        sqlx::query(
            r#"
            insert into public.user_identities (provider, subject, user_id, email)
            values ($1, $2, $3, $4)
            on conflict (provider, subject) do nothing
            "#,
        )
        .bind(&input.provider)
        .bind(&input.subject)
        .bind(user_id)
        .bind(clean_email.as_deref())
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(User {
            id: user_id,
            display_name: user_row.get("display_name"),
            email: user_row.get("email"),
            created_at: user_row.get("created_at"),
            updated_at: user_row.get("updated_at"),
        })
    }

    async fn create_oidc_login_state(&self, state: &OidcLoginState) -> AppResult<()> {
        sqlx::query(
            r#"
            insert into public.oidc_login_states (
              state_hash,
              provider,
              nonce,
              flow,
              payload_json,
              expires_at
            )
            values ($1, $2, $3, $4, $5, $6)
            "#,
        )
        .bind(&state.state_hash)
        .bind(&state.provider)
        .bind(&state.nonce)
        .bind(&state.flow)
        .bind(&state.payload_json)
        .bind(state.expires_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn consume_oidc_login_state(
        &self,
        state_hash: &str,
    ) -> AppResult<Option<OidcLoginState>> {
        let row = sqlx::query(
            r#"
            update public.oidc_login_states
            set used_at = now()
            where state_hash = $1
              and used_at is null
              and expires_at > now()
            returning state_hash, provider, nonce, flow, payload_json, expires_at, used_at, created_at
            "#,
        )
        .bind(state_hash)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.map(|r| OidcLoginState {
            state_hash: r.get("state_hash"),
            provider: r.get("provider"),
            nonce: r.get("nonce"),
            flow: r.get("flow"),
            payload_json: r.get("payload_json"),
            expires_at: r.get("expires_at"),
            used_at: r.get("used_at"),
            created_at: r.get("created_at"),
        }))
    }

    async fn list_api_tokens(&self, user_id: Uuid) -> AppResult<Vec<ApiTokenMetadata>> {
        let rows = sqlx::query(
            r#"
            select id, user_id, name, scopes, last_used_at, expires_at, revoked_at, created_at
            from public.api_tokens
            where user_id = $1
            order by created_at asc
            "#,
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await?;

        Ok(rows.iter().map(row_to_token).collect())
    }

    async fn revoke_api_token(&self, user_id: Uuid, token_id: Uuid) -> AppResult<bool> {
        let result = sqlx::query(
            r#"
            update public.api_tokens
            set revoked_at = now()
            where id = $1 and user_id = $2 and revoked_at is null
            "#,
        )
        .bind(token_id)
        .bind(user_id)
        .execute(&self.pool)
        .await?;

        self.token_cache.invalidate_by_id(token_id);
        Ok(result.rows_affected() > 0)
    }

    async fn get_active_plan(&self, user_id: Uuid) -> AppResult<Option<WorkoutPlan>> {
        let mut tx = self.pool.begin().await?;
        let Some(plan_row) = sqlx::query(
            r#"
            select id, user_id, name, description, is_active
            from public.workout_plans
            where user_id = $1 and is_active = true
            order by updated_at desc
            limit 1
            "#,
        )
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Ok(None);
        };

        let plan_id: Uuid = plan_row.get("id");
        let days = Self::load_plan_days_tx(&mut tx, plan_id).await?;
        tx.commit().await?;

        Ok(Some(WorkoutPlan {
            id: plan_id,
            user_id: plan_row.get("user_id"),
            name: plan_row.get("name"),
            description: plan_row.get("description"),
            is_active: plan_row.get("is_active"),
            days,
        }))
    }

    async fn list_plans(&self, user_id: Uuid) -> AppResult<Vec<WorkoutPlan>> {
        let mut tx = self.pool.begin().await?;
        let rows = sqlx::query(
            r#"
            select id, user_id, name, description, is_active
            from public.workout_plans
            where user_id = $1
            order by is_active desc, created_at desc
            "#,
        )
        .bind(user_id)
        .fetch_all(&mut *tx)
        .await?;

        let mut plans = Vec::with_capacity(rows.len());
        for row in rows {
            let plan_id: Uuid = row.get("id");
            let days = Self::load_plan_days_tx(&mut tx, plan_id).await?;
            plans.push(WorkoutPlan {
                id: plan_id,
                user_id: row.get("user_id"),
                name: row.get("name"),
                description: row.get("description"),
                is_active: row.get("is_active"),
                days,
            });
        }
        tx.commit().await?;
        Ok(plans)
    }

    async fn activate_plan(&self, user_id: Uuid, plan_id: Uuid) -> AppResult<Option<WorkoutPlan>> {
        let mut tx = self.pool.begin().await?;
        let exists: Option<Uuid> = sqlx::query_scalar(
            "select id from public.workout_plans where id = $1 and user_id = $2",
        )
        .bind(plan_id)
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?;

        if exists.is_none() {
            return Ok(None);
        }

        sqlx::query("update public.workout_plans set is_active = false where user_id = $1")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;

        let row = sqlx::query(
            r#"
            update public.workout_plans
            set is_active = true, updated_at = now()
            where id = $1 and user_id = $2
            returning id, user_id, name, description, is_active
            "#,
        )
        .bind(plan_id)
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await?;

        let days = Self::load_plan_days_tx(&mut tx, plan_id).await?;
        tx.commit().await?;

        Ok(Some(WorkoutPlan {
            id: plan_id,
            user_id: row.get("user_id"),
            name: row.get("name"),
            description: row.get("description"),
            is_active: row.get("is_active"),
            days,
        }))
    }

    async fn delete_plan(&self, user_id: Uuid, plan_id: Uuid) -> AppResult<bool> {
        let result = sqlx::query("delete from public.workout_plans where id = $1 and user_id = $2")
            .bind(plan_id)
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }

    async fn import_plan(&self, user_id: Uuid, parsed: &ParsedPlan) -> AppResult<WorkoutPlan> {
        let mut tx = self.pool.begin().await?;

        sqlx::query(
            "update public.workout_plans set is_active = false where user_id = $1 and is_active = true",
        )
        .bind(user_id)
        .execute(&mut *tx)
        .await?;

        let description = format!("{}-day split", parsed.days.len());
        let plan_row = sqlx::query(
            r#"
            insert into public.workout_plans (user_id, name, description, is_active)
            values ($1, $2, $3, true)
            returning id, user_id, name, description, is_active
            "#,
        )
        .bind(user_id)
        .bind(&parsed.plan_name)
        .bind(&description)
        .fetch_one(&mut *tx)
        .await?;

        let plan_id: Uuid = plan_row.get("id");

        for (day_idx, day) in parsed.days.iter().enumerate() {
            let subtitle = day
                .exercises
                .iter()
                .take(3)
                .map(|e| e.name.as_str())
                .collect::<Vec<_>>()
                .join(" · ");

            let day_id: Uuid = sqlx::query_scalar(
                r#"
                insert into public.plan_days (plan_id, name, day_order, focus_subtitle)
                values ($1, $2, $3, $4)
                returning id
                "#,
            )
            .bind(plan_id)
            .bind(&day.name)
            .bind((day_idx + 1) as i32)
            .bind(&subtitle)
            .fetch_one(&mut *tx)
            .await?;

            for (ex_idx, ex) in day.exercises.iter().enumerate() {
                let resolved =
                    Self::resolve_or_create_exercise_tx(&mut tx, user_id, &ex.name).await?;
                sqlx::query(
                    r#"
                    insert into public.plan_day_exercises
                      (plan_day_id, exercise_id, sort_order, target_sets, target_rep_min, target_rep_max)
                    values ($1, $2, $3, $4, $5, $6)
                    "#,
                )
                .bind(day_id)
                .bind(resolved.id)
                .bind((ex_idx + 1) as i32)
                .bind(ex.target_sets)
                .bind(ex.rep_min)
                .bind(ex.rep_max)
                .execute(&mut *tx)
                .await?;
            }
        }

        let days = Self::load_plan_days_tx(&mut tx, plan_id).await?;
        tx.commit().await?;

        Ok(WorkoutPlan {
            id: plan_id,
            user_id: plan_row.get("user_id"),
            name: plan_row.get("name"),
            description: plan_row.get("description"),
            is_active: plan_row.get("is_active"),
            days,
        })
    }

    async fn add_exercise_to_plan_day(
        &self,
        user_id: Uuid,
        plan_day_id: Uuid,
        input: UpsertPlanDayExerciseInput,
    ) -> AppResult<PlanDay> {
        let mut tx = self.pool.begin().await?;

        let owns_day: Option<Uuid> = sqlx::query_scalar(
            r#"
            select pd.id
            from public.plan_days pd
            join public.workout_plans wp on wp.id = pd.plan_id
            where pd.id = $1 and wp.user_id = $2
            "#,
        )
        .bind(plan_day_id)
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?;

        if owns_day.is_none() {
            return Err(AppError::NotFound(format!(
                "Plan day {plan_day_id} not found"
            )));
        }

        let resolved =
            Self::resolve_or_create_exercise_tx(&mut tx, user_id, &input.exercise_name).await?;

        let next_order: i32 = sqlx::query_scalar(
            "select coalesce(max(sort_order), 0) + 1 from public.plan_day_exercises where plan_day_id = $1",
        )
        .bind(plan_day_id)
        .fetch_one(&mut *tx)
        .await?;

        sqlx::query(
            r#"
            insert into public.plan_day_exercises
              (plan_day_id, exercise_id, sort_order, target_sets, target_rep_min, target_rep_max, target_rir, notes)
            values ($1, $2, $3, $4, $5, $6, $7, $8)
            "#,
        )
        .bind(plan_day_id)
        .bind(resolved.id)
        .bind(next_order)
        .bind(input.target_sets)
        .bind(input.target_rep_min)
        .bind(input.target_rep_max)
        .bind(input.target_rir.and_then(f64_to_decimal))
        .bind(&input.notes)
        .execute(&mut *tx)
        .await?;

        let day = Self::load_single_day_tx(&mut tx, plan_day_id).await?;
        tx.commit().await?;
        Ok(day)
    }

    async fn upsert_plan_day(
        &self,
        user_id: Uuid,
        day_name: &str,
        exercises: Vec<UpsertPlanDayExerciseInput>,
        focus_subtitle: Option<String>,
    ) -> AppResult<PlanDay> {
        let day_name = day_name.trim();
        if day_name.is_empty() {
            return Err(AppError::BadRequest("day_name cannot be empty".to_string()));
        }

        let mut tx = self.pool.begin().await?;

        let plan_id: Uuid = match sqlx::query_scalar(
            "select id from public.workout_plans where user_id = $1 and is_active = true order by updated_at desc limit 1",
        )
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?
        {
            Some(id) => id,
            None => {
                sqlx::query_scalar(
                    "insert into public.workout_plans (user_id, name, is_active) values ($1, 'My Split', true) returning id",
                )
                .bind(user_id)
                .fetch_one(&mut *tx)
                .await?
            }
        };

        let subtitle = focus_subtitle.or_else(|| {
            Some(
                exercises
                    .iter()
                    .take(3)
                    .map(|e| e.exercise_name.trim())
                    .collect::<Vec<_>>()
                    .join(" · "),
            )
        });

        let day_id: Uuid = match sqlx::query_scalar(
            "select id from public.plan_days where plan_id = $1 and lower(name) = lower($2) limit 1",
        )
        .bind(plan_id)
        .bind(day_name)
        .fetch_optional(&mut *tx)
        .await?
        {
            Some(existing_id) => {
                sqlx::query("update public.plan_days set focus_subtitle = $2 where id = $1")
                    .bind(existing_id)
                    .bind(&subtitle)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query("delete from public.plan_day_exercises where plan_day_id = $1")
                    .bind(existing_id)
                    .execute(&mut *tx)
                    .await?;
                existing_id
            }
            None => {
                let next_order: i32 = sqlx::query_scalar(
                    "select coalesce(max(day_order), 0) + 1 from public.plan_days where plan_id = $1",
                )
                .bind(plan_id)
                .fetch_one(&mut *tx)
                .await?;

                sqlx::query_scalar(
                    r#"
                    insert into public.plan_days (plan_id, name, day_order, focus_subtitle)
                    values ($1, $2, $3, $4)
                    returning id
                    "#,
                )
                .bind(plan_id)
                .bind(day_name)
                .bind(next_order)
                .bind(&subtitle)
                .fetch_one(&mut *tx)
                .await?
            }
        };

        for (idx, item) in exercises.into_iter().enumerate() {
            let resolved =
                Self::resolve_or_create_exercise_tx(&mut tx, user_id, &item.exercise_name).await?;
            sqlx::query(
                r#"
                insert into public.plan_day_exercises
                  (plan_day_id, exercise_id, sort_order, target_sets, target_rep_min, target_rep_max, target_rir, notes)
                values ($1, $2, $3, $4, $5, $6, $7, $8)
                "#,
            )
            .bind(day_id)
            .bind(resolved.id)
            .bind((idx + 1) as i32)
            .bind(item.target_sets)
            .bind(item.target_rep_min)
            .bind(item.target_rep_max)
            .bind(item.target_rir.and_then(f64_to_decimal))
            .bind(&item.notes)
            .execute(&mut *tx)
            .await?;
        }

        let day = Self::load_single_day_tx(&mut tx, day_id).await?;
        tx.commit().await?;
        Ok(day)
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

        let mut tx = self.pool.begin().await?;
        let owns_day: Option<Uuid> = sqlx::query_scalar(
            r#"
            select pd.id
            from public.plan_days pd
            join public.workout_plans wp on wp.id = pd.plan_id
            where pd.id = $1 and wp.user_id = $2
            "#,
        )
        .bind(plan_day_id)
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?;

        if owns_day.is_none() {
            return Err(AppError::NotFound(format!(
                "Plan day {plan_day_id} not found"
            )));
        }

        let resolved = Self::resolve_or_create_exercise_tx(&mut tx, user_id, trimmed).await?;
        let result = sqlx::query(
            r#"
            update public.plan_day_exercises
            set exercise_id = $1
            where id = $2 and plan_day_id = $3
            "#,
        )
        .bind(resolved.id)
        .bind(prescribed_id)
        .bind(plan_day_id)
        .execute(&mut *tx)
        .await?;

        if result.rows_affected() == 0 {
            return Err(AppError::NotFound(format!(
                "Prescribed exercise {prescribed_id} not found"
            )));
        }

        let day = Self::load_single_day_tx(&mut tx, plan_day_id).await?;
        tx.commit().await?;
        Ok(day)
    }

    async fn delete_plan_day(&self, user_id: Uuid, plan_day_id: Uuid) -> AppResult<bool> {
        let mut tx = self.pool.begin().await?;
        let plan_id: Option<Uuid> = sqlx::query_scalar(
            r#"
            delete from public.plan_days pd
            using public.workout_plans wp
            where pd.plan_id = wp.id
              and pd.id = $1
              and wp.user_id = $2
            returning pd.plan_id
            "#,
        )
        .bind(plan_day_id)
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?;

        let Some(plan_id) = plan_id else {
            return Ok(false);
        };

        // Re-normalize day_order cleanly (1..N)
        sqlx::query(
            r#"
            with ordered as (
              select id, row_number() over (order by day_order asc, id asc) as rn
              from public.plan_days
              where plan_id = $1
            )
            update public.plan_days pd
            set day_order = ordered.rn
            from ordered
            where pd.id = ordered.id
            "#,
        )
        .bind(plan_id)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(true)
    }

    async fn delete_plan_day_by_name(&self, user_id: Uuid, day_name: &str) -> AppResult<bool> {
        let trimmed = day_name.trim();
        if trimmed.is_empty() {
            return Ok(false);
        }

        let day_id: Option<Uuid> = sqlx::query_scalar(
            r#"
            select pd.id
            from public.plan_days pd
            join public.workout_plans wp on wp.id = pd.plan_id
            where wp.user_id = $1
              and wp.is_active = true
              and lower(pd.name) = lower($2)
            limit 1
            "#,
        )
        .bind(user_id)
        .bind(trimmed)
        .fetch_optional(&self.pool)
        .await?;

        let Some(day_id) = day_id else {
            return Ok(false);
        };
        self.delete_plan_day(user_id, day_id).await
    }

    async fn list_exercises(&self, user_id: Uuid) -> AppResult<Vec<Exercise>> {
        let rows = sqlx::query(
            r#"
            select id, owner_user_id, name, muscle_group, equipment, default_unit, notes
            from public.exercises
            where owner_user_id is null or owner_user_id = $1
            order by lower(name) asc
            "#,
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await?;

        Ok(rows.iter().map(row_to_exercise).collect())
    }

    async fn resolve_or_create_exercise(&self, user_id: Uuid, name: &str) -> AppResult<Exercise> {
        let mut tx = self.pool.begin().await?;
        let ex = Self::resolve_or_create_exercise_tx(&mut tx, user_id, name).await?;
        tx.commit().await?;
        Ok(ex)
    }

    async fn list_sessions(
        &self,
        user_id: Uuid,
        limit: i64,
        before: Option<DateTime<Utc>>,
    ) -> AppResult<Vec<WorkoutSession>> {
        let limit = limit.clamp(1, 200);
        let session_rows = sqlx::query(
            r#"
            select id, user_id, plan_day_id, title, started_at, completed_at, bodyweight, bodyweight_unit, notes
            from public.workout_sessions
            where user_id = $1
              and ($2::timestamptz is null or started_at < $2)
            order by started_at desc
            limit $3
            "#,
        )
        .bind(user_id)
        .bind(before)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;

        if session_rows.is_empty() {
            return Ok(Vec::new());
        }

        let session_ids: Vec<Uuid> = session_rows.iter().map(|r| r.get("id")).collect();

        let set_rows = sqlx::query(
            r#"
            select
              se.id,
              se.session_id,
              se.exercise_id,
              e.name as exercise_name,
              se.plan_day_exercise_id,
              se.set_number,
              se.weight,
              se.unit,
              se.reps,
              se.rir,
              se.is_warmup,
              se.notes,
              se.logged_at
            from public.set_entries se
            join public.exercises e on e.id = se.exercise_id
            where se.session_id = any($1)
            order by se.logged_at asc, se.set_number asc
            "#,
        )
        .bind(&session_ids)
        .fetch_all(&self.pool)
        .await?;

        let mut sets_by_session: HashMap<Uuid, Vec<SetEntry>> = HashMap::new();
        for row in set_rows {
            let sid: Uuid = row.get("session_id");
            let weight: Decimal = row.get("weight");
            let rir: Option<Decimal> = row.get("rir");
            sets_by_session.entry(sid).or_default().push(SetEntry {
                id: row.get("id"),
                session_id: sid,
                exercise_id: row.get("exercise_id"),
                exercise_name: row.get("exercise_name"),
                plan_day_exercise_id: row.get("plan_day_exercise_id"),
                set_number: row.get("set_number"),
                weight: weight.to_f64().unwrap_or(0.0),
                unit: WeightUnit::parse(row.get::<String, _>("unit").as_str())
                    .unwrap_or(WeightUnit::Lb),
                reps: row.get("reps"),
                rir: rir.and_then(|d| d.to_f64()),
                is_warmup: row.get("is_warmup"),
                notes: row.get("notes"),
                logged_at: row.get("logged_at"),
            });
        }

        let sessions = session_rows
            .into_iter()
            .map(|row| {
                let id: Uuid = row.get("id");
                let bodyweight: Option<Decimal> = row.get("bodyweight");
                WorkoutSession {
                    id,
                    user_id: row.get("user_id"),
                    plan_day_id: row.get("plan_day_id"),
                    title: row.get("title"),
                    started_at: row.get("started_at"),
                    completed_at: row.get("completed_at"),
                    bodyweight: bodyweight.and_then(|d| d.to_f64()),
                    bodyweight_unit: WeightUnit::parse(
                        row.get::<String, _>("bodyweight_unit").as_str(),
                    )
                    .unwrap_or(WeightUnit::Lb),
                    notes: row.get("notes"),
                    sets: sets_by_session.remove(&id).unwrap_or_default(),
                }
            })
            .collect();

        Ok(sessions)
    }

    async fn sync_sessions(
        &self,
        user_id: Uuid,
        sessions: Vec<SyncSessionInput>,
    ) -> AppResult<SyncSessionsResult> {
        let mut tx = self.pool.begin().await?;
        let mut synced_session_ids = Vec::with_capacity(sessions.len());
        let mut exercise_id_map = HashMap::new();
        let mut synced_set_count = 0usize;

        for session in sessions {
            // Protect against overwriting another user's session UUID
            if let Some(existing_owner) = sqlx::query_scalar::<_, Uuid>(
                "select user_id from public.workout_sessions where id = $1",
            )
            .bind(session.id)
            .fetch_optional(&mut *tx)
            .await?
                && existing_owner != user_id
            {
                return Err(AppError::Forbidden(format!(
                    "Session {} belongs to another user",
                    session.id
                )));
            }

            // Validate optional plan_day_id exists (avoid FK failure if plan was deleted/replaced)
            let valid_plan_day_id: Option<Uuid> = match session.plan_day_id {
                Some(day_id) => {
                    sqlx::query_scalar(
                        r#"
                    select pd.id
                    from public.plan_days pd
                    join public.workout_plans wp on wp.id = pd.plan_id
                    where pd.id = $1 and wp.user_id = $2
                    "#,
                    )
                    .bind(day_id)
                    .bind(user_id)
                    .fetch_optional(&mut *tx)
                    .await?
                }
                None => None,
            };

            sqlx::query(
                r#"
                insert into public.workout_sessions
                  (id, user_id, plan_day_id, title, started_at, completed_at, bodyweight, bodyweight_unit, notes)
                values ($1, $2, $3, $4, $5, $6, $7, $8, $9)
                on conflict (id) do update set
                  plan_day_id = excluded.plan_day_id,
                  title = excluded.title,
                  started_at = excluded.started_at,
                  completed_at = excluded.completed_at,
                  bodyweight = excluded.bodyweight,
                  bodyweight_unit = excluded.bodyweight_unit,
                  notes = excluded.notes
                "#,
            )
            .bind(session.id)
            .bind(user_id)
            .bind(valid_plan_day_id)
            .bind(&session.title)
            .bind(session.started_at)
            .bind(session.completed_at)
            .bind(session.bodyweight.and_then(f64_to_decimal))
            .bind(session.bodyweight_unit.as_str())
            .bind(&session.notes)
            .execute(&mut *tx)
            .await?;

            // Replace sets for this session inside the transaction so edits/deletions made offline converge cleanly.
            sqlx::query("delete from public.set_entries where session_id = $1")
                .bind(session.id)
                .execute(&mut *tx)
                .await?;

            for set_in in session.sets {
                let canonical =
                    Self::resolve_or_create_exercise_tx(&mut tx, user_id, &set_in.exercise_name)
                        .await?;

                if let Some(client_ex_id) = set_in.exercise_id
                    && client_ex_id != canonical.id
                {
                    exercise_id_map.insert(client_ex_id, canonical.id);
                }

                let valid_pde_id: Option<Uuid> = match set_in.plan_day_exercise_id {
                    Some(pde_id) => {
                        sqlx::query_scalar("select id from public.plan_day_exercises where id = $1")
                            .bind(pde_id)
                            .fetch_optional(&mut *tx)
                            .await?
                    }
                    None => None,
                };

                sqlx::query(
                    r#"
                    insert into public.set_entries
                      (id, session_id, exercise_id, plan_day_exercise_id, set_number, weight, unit, reps, rir, is_warmup, notes, logged_at)
                    values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
                    on conflict (id) do update set
                      exercise_id = excluded.exercise_id,
                      plan_day_exercise_id = excluded.plan_day_exercise_id,
                      set_number = excluded.set_number,
                      weight = excluded.weight,
                      unit = excluded.unit,
                      reps = excluded.reps,
                      rir = excluded.rir,
                      is_warmup = excluded.is_warmup,
                      notes = excluded.notes,
                      logged_at = excluded.logged_at
                    "#,
                )
                .bind(set_in.id)
                .bind(session.id)
                .bind(canonical.id)
                .bind(valid_pde_id)
                .bind(set_in.set_number)
                .bind(f64_to_decimal(set_in.weight).unwrap_or(Decimal::ZERO))
                .bind(set_in.unit.as_str())
                .bind(set_in.reps)
                .bind(set_in.rir.and_then(f64_to_decimal))
                .bind(set_in.is_warmup)
                .bind(&set_in.notes)
                .bind(set_in.logged_at)
                .execute(&mut *tx)
                .await?;

                synced_set_count += 1;
            }

            synced_session_ids.push(session.id);
        }

        tx.commit().await?;

        Ok(SyncSessionsResult {
            synced_session_ids,
            exercise_id_map,
            synced_set_count,
        })
    }

    async fn delete_session(&self, user_id: Uuid, session_id: Uuid) -> AppResult<bool> {
        let result = sqlx::query(
            r#"
            delete from public.workout_sessions
            where id = $1 and user_id = $2
            "#,
        )
        .bind(session_id)
        .bind(user_id)
        .execute(&self.pool)
        .await?;

        Ok(result.rows_affected() > 0)
    }
}

fn row_to_exercise(row: &sqlx::postgres::PgRow) -> Exercise {
    Exercise {
        id: row.get("id"),
        owner_user_id: row.get("owner_user_id"),
        name: row.get("name"),
        muscle_group: row.get("muscle_group"),
        equipment: row.get("equipment"),
        default_unit: WeightUnit::parse(row.get::<String, _>("default_unit").as_str())
            .unwrap_or(WeightUnit::Lb),
        notes: row.get("notes"),
    }
}

fn row_to_token(row: &sqlx::postgres::PgRow) -> ApiTokenMetadata {
    ApiTokenMetadata {
        id: row.get("id"),
        user_id: row.get("user_id"),
        name: row.get("name"),
        scopes: row.get("scopes"),
        last_used_at: row.get("last_used_at"),
        expires_at: row.get("expires_at"),
        revoked_at: row.get("revoked_at"),
        created_at: row.get("created_at"),
    }
}

fn row_to_oauth_client(row: &sqlx::postgres::PgRow) -> OAuthClient {
    OAuthClient {
        client_id: row.get("client_id"),
        client_secret_hash: row.get("client_secret_hash"),
        client_name: row.get("client_name"),
        redirect_uris: row.get("redirect_uris"),
        grant_types: row.get("grant_types"),
        response_types: row.get("response_types"),
        token_endpoint_auth_method: row.get("token_endpoint_auth_method"),
        scope: row.get("scope"),
        created_at: row.get("created_at"),
    }
}

fn f64_to_decimal(value: f64) -> Option<Decimal> {
    if !value.is_finite() {
        return None;
    }
    Decimal::from_f64_retain(value).map(|d| d.round_dp(2))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_token(
        user_id: Uuid,
        name: &str,
        expires_at: Option<DateTime<Utc>>,
    ) -> ApiTokenMetadata {
        ApiTokenMetadata {
            id: Uuid::new_v4(),
            user_id,
            name: name.to_string(),
            scopes: vec!["api".to_string()],
            last_used_at: Some(Utc::now()),
            expires_at,
            revoked_at: None,
            created_at: Utc::now(),
        }
    }

    #[test]
    fn token_cache_returns_active_and_skips_expired() {
        let cache = TokenCache::default();
        let now = Utc::now();
        let user_id = Uuid::new_v4();

        let active = sample_token(user_id, "iphone", Some(now + chrono::Duration::minutes(10)));
        cache.insert("hash-active".to_string(), active.clone());
        assert_eq!(cache.get("hash-active", now).map(|t| t.id), Some(active.id));

        let expired = sample_token(
            user_id,
            "old-oauth",
            Some(now - chrono::Duration::seconds(1)),
        );
        cache.insert("hash-expired".to_string(), expired);
        assert!(cache.get("hash-expired", now).is_none());
    }

    #[test]
    fn token_cache_invalidates_by_id_and_name() {
        let cache = TokenCache::default();
        let now = Utc::now();
        let user_id = Uuid::new_v4();

        let t1 = sample_token(user_id, "bootstrap-ios", None);
        let t2 = sample_token(user_id, "iphone-15-pro-max", None);
        cache.insert("hash-1".to_string(), t1.clone());
        cache.insert("hash-2".to_string(), t2.clone());

        cache.invalidate_by_name(user_id, "bootstrap-ios");
        assert!(cache.get("hash-1", now).is_none());
        assert_eq!(cache.get("hash-2", now).map(|t| t.id), Some(t2.id));

        cache.invalidate_by_id(t2.id);
        assert!(cache.get("hash-2", now).is_none());
    }
}
