# PlainSets: Gym Log + MCP — Productionization Roadmap & Ledger

Prioritized checklist of remaining items across **iOS**, **Rust API / MCP**, and **Azure infrastructure**.

> **Already live & verified on `main`:**
> - Rust REST API + stateless MCP + OAuth 2.1 (RFC 9728 / 8414 / 7591 DCR + PKCE `S256` + rotating refresh tokens) on Azure Container Apps
> - Azure PostgreSQL Flexible Server (`Standard_B1ms`) with automated SQLx migrations
> - GitHub Actions CI/CD (`backend-ci.yml`, `backend-deploy.yml`, `ios-ci.yml`)
> - iOS app (**PlainSets**) with Keychain token auth, offline-first cache + sync queue, 1-tap double-progression weight-bump cues, and Gemini MCP OAuth 2.1 connection

---

## P1 · Core Gym UX & Missing CRUD *(Completed)*

| Status | Area | Item | Details | Primary Files |
|---|---|---|---|---|
| [x] | MCP / API | **Add `delete_plan_day`, `delete_session`, and exercise swap** | Added REST `DELETE /api/v1/plans/days/{day_id}`, `PATCH /api/v1/plans/days/{day_id}/exercises/{prescribed_id}`, `DELETE /api/v1/sessions/{session_id}` plus MCP `delete_plan_day` and `delete_session` tools. | `backend/src/mcp/server.rs`, `backend/src/api/routes.rs`, `backend/src/repo/` |
| [x] | iOS | **Edit & delete past workouts and plan days** | Added inline set editing (weight/reps + delete set) and workout deletion in History (with offline delete queue) plus split day deletion in Plan day details. | `ios/GymTracker/GymTracker/Views/HistoryView.swift`, `ios/GymTracker/GymTracker/Views/PlanHomeView.swift` |
| [x] | iOS | **In-workout "Swap Exercise" flow** | Replace a busy machine in-place on an active exercise card (sets `exercise_id` to the substitute while preserving `plan_day_exercise_id` and swap notes), with **"Just today"** vs **"Update plan permanently"** toggle. | `ios/GymTracker/GymTracker/Views/ActiveWorkoutView.swift`, `ios/GymTracker/GymTracker/Models/GymStore.swift` |
| [x] | iOS | **Built-in rest timer** | Compact 1-tap `60s / 90s / 2m / 3m` countdown (`-15s` / `+30s` / cancel) with haptic notification in `LiveWorkoutSummaryCard`. | `ios/GymTracker/GymTracker/Views/ActiveWorkoutView.swift` |
| [x] | iOS | **Auto-sync on network reconnect** | Added `NWPathMonitor` alongside `scenePhase` foreground sync so offline edits, sessions, and deletes flush automatically when connectivity returns. | `ios/GymTracker/GymTracker/Models/GymStore.swift`, `ios/GymTracker/GymTracker/GymTrackerApp.swift` |
| [x] | iOS | **App Icon & Sync status polish** | Added custom Signal Orange barbell `AppIcon` (`1024×1024`) and inline syncing/offline/pending status indicator on the Plan tab. | `ios/GymTracker/GymTracker/Assets.xcassets/`, `ios/GymTracker/GymTracker/Views/PlanHomeView.swift` |
| [ ] | Data | **Adjust baseline workout dates** *(optional)* | Imported baseline DAY A & DAY B sessions used placeholder dates (`Dec 3` & `Dec 5, 2026`); adjust if exact historical dates are desired. | Azure Postgres (`workout_sessions`) |

---

## P0 · Personal Production & Security Hardening *(Completed except TestFlight)*

| Status | Area | Item | Details | Primary Files |
|---|---|---|---|---|
| [x] | Security | **Rotate bootstrap tokens & mint per-device iOS token** | Minted dedicated revocable `iphone-15-pro-max` (`api` scope) token and silently rotated `bootstrap-ios-token` & `bootstrap-mcp-token` in Azure Container Apps. | `infra/main.bicep`, `infra/README.md` |
| [x] | Security | **Rate-limit OAuth 2.1 endpoints** | Added per-IP sliding-window rate limiting on `POST /oauth/register` (10/15m), `POST /oauth/authorize` (15/5m), and `POST /oauth/token` (30/5m) returning `429` + `Retry-After`. | `backend/src/oauth/mod.rs` |
| [x] | Security | **Pin `PUBLIC_BASE_URL` and `ALLOWED_HOSTS`** | Replaced `ALLOWED_HOSTS=*` and pinned `PUBLIC_BASE_URL` + `ALLOWED_HOSTS` to the exact Azure Container App FQDN in `infra/main.bicep` and on live Azure; verified spoofed `X-Forwarded-Host` is ignored. | `infra/main.bicep`, `backend/src/oauth/mod.rs` |
| [x] | Hygiene | **Prune expired OAuth rows** | Added `prune_expired_oauth_records` running on startup and opportunistically (at most once per 10m) on token issuance to clean expired/used auth codes, refresh tokens, and expiring OAuth access tokens. | `backend/src/repo/postgres.rs`, `backend/src/main.rs`, `backend/src/oauth/mod.rs` |
| [ ] | iOS | **Ship via TestFlight** | Replace 7-day Xcode sideloads with 90-day TestFlight builds (and optional automated GitHub Actions upload). | `ios/GymTracker/GymTracker.xcodeproj` |
| [x] | Reliability | **Cold-start tolerance (`minReplicas: 0`)** | Added automatic single retry after 1.5s in `GymAPIClient` on `502`/`503`/`504` and transient timeout/connection errors for idempotent reads and `/api/v1/sessions/sync`. | `infra/main.bicep`, `ios/GymTracker/GymTracker/Services/GymAPIClient.swift` |

---

## P2 · Scaling & Performance *(Current Ceiling: ~5k–15k MAU / ~100–300 Concurrent)*

| Status | Area | Item | Details | Primary Files |
|---|---|---|---|---|
| [x] | Backend | **Reduce `verify_api_token` write amplification** | Switched `PostgresRepo::verify_api_token` to a 60s bounded in-memory cache (invalidated immediately on revoke/upsert) + read-only `SELECT` that only updates `api_tokens.last_used_at` when stale (> 5m). | `backend/src/repo/postgres.rs` |
| [ ] | Infra | **Tune Container App replicas & DB pool** | Bump `minReplicas` (1+), `maxReplicas` (> 2), and `DB_MAX_CONNECTIONS` (> 5) as concurrency grows. | `infra/main.bicep`, `backend/src/config.rs` |
| [ ] | Infra | **Enable PgBouncer & upgrade Postgres SKU** | Move off burstable `Standard_B1ms` (20% baseline CPU, ~50 connections) to `B2s` / `D2ds_v4` + built-in PgBouncer when scaling toward 50k+ MAU. | `infra/postgres.bicep` |

---

## P3 · Multi-User & Public App Store

| Status | Area | Item | Details | Primary Files |
|---|---|---|---|---|
| [x] | Auth | **Sign in with Apple (iOS) + OIDC login on `/oauth/authorize`** | Added `0005_identities.sql`, JWKS-verified Google & Apple OIDC login on `/oauth/authorize`, native iOS Google (`ASWebAuthenticationSession`) & Sign in with Apple (`AuthenticationServices`) sign-in + sign-out, `OWNER_EMAIL` account linking, and personal-token fallback. | `backend/src/auth/oidc.rs`, `backend/src/oauth/mod.rs`, `ios/GymTracker/GymTracker/Services/AuthSessionService.swift`, `ios/GymTracker/GymTracker/Views/SettingsSheet.swift` |
| [x] | Testing | **Multi-user data isolation tests** | Added `multi_user_data_isolation_across_rest_mcp_and_account_deletion` (REST + MCP cross-user denial) and Postgres cascade deletion test in `postgres_integration.rs`. | `backend/tests/api_and_mcp.rs`, `backend/tests/postgres_integration.rs` |
| [ ] | Ops | **Alerts, backups, custom domain & staging env** | Log Analytics alerts on `5xx`/DB errors, longer/geo-redundant Postgres backups (currently 7 days local), custom HTTPS domain (`api.<domain>`), and a staging environment. | `infra/main.bicep`, `infra/postgres.bicep` |
| [ ] | App Store | **App Store compliance & release bundle ID** | Added `DELETE /api/v1/account` + in-app Delete Account flow, `ITSAppUsesNonExemptEncryption=NO`, and `site/` landing/privacy/support pages. Remaining after Apple Developer enrollment & domain purchase: production bundle ID (`app.plainsets.ios`), custom domain (`api.plainsets.app`), Sign in with Apple entitlement, and App Store Connect submission. | `ios/`, `site/`, `backend/src/api/routes.rs` |
