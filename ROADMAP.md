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

## P0 · Personal Production & Security Hardening

| Status | Area | Item | Details | Primary Files |
|---|---|---|---|---|
| [ ] | Security | **Rotate bootstrap tokens & mint per-device iOS token** | Mint a dedicated token for the iPhone (`POST /api/v1/tokens`) and rotate `bootstrap-ios-token` & `bootstrap-mcp-token` in Azure Container Apps. | `infra/main.bicep`, `infra/README.md` |
| [ ] | Security | **Rate-limit OAuth 2.1 endpoints** | Add IP rate limiting on `POST /oauth/register`, `POST /oauth/authorize`, and `POST /oauth/token` to prevent spam DCR registrations and brute-force guessing. | `backend/src/oauth/mod.rs` |
| [ ] | Security | **Pin `PUBLIC_BASE_URL` and `ALLOWED_HOSTS`** | Replace `ALLOWED_HOSTS=*` and pin `PUBLIC_BASE_URL` to the exact FQDN (or custom domain) to prevent `Host`/`X-Forwarded-Host` spoofing in OAuth discovery metadata and redirects. | `infra/main.bicep`, `backend/src/oauth/mod.rs` |
| [ ] | Hygiene | **Prune expired OAuth rows** | Clean up expired `oauth_authorization_codes`, rotated `oauth_refresh_tokens`, and expired OAuth rows in `public.api_tokens` (opportunistic cleanup or scheduled sweep). | `backend/src/repo/postgres.rs`, `backend/migrations/0004_oauth.sql` |
| [ ] | iOS | **Ship via TestFlight** | Replace 7-day Xcode sideloads with 90-day TestFlight builds (and optional automated GitHub Actions upload). | `ios/GymTracker/GymTracker.xcodeproj` |
| [ ] | Reliability | **Cold-start tolerance (`minReplicas: 0`)** | Ensure `GymAPIClient` uses a ~30s timeout + automatic retry during ~10–15s Azure scale-from-zero wakeups, or set `minReplicas: 1` for instant responses. | `infra/main.bicep`, `ios/GymTracker/GymTracker/Services/GymAPIClient.swift` |

---

## P2 · Scaling & Performance *(Current Ceiling: ~5k–15k MAU / ~100–300 Concurrent)*

| Status | Area | Item | Details | Primary Files |
|---|---|---|---|---|
| [ ] | Backend | **Reduce `verify_api_token` write amplification** | Only update `api_tokens.last_used_at` when stale (`> 5m`) or cache verified token hashes in memory for 60s for a ~3–5× throughput boost on `Standard_B1ms`. | `backend/src/repo/postgres.rs` |
| [ ] | Infra | **Tune Container App replicas & DB pool** | Bump `minReplicas` (1+), `maxReplicas` (> 2), and `DB_MAX_CONNECTIONS` (> 5) as concurrency grows. | `infra/main.bicep`, `backend/src/config.rs` |
| [ ] | Infra | **Enable PgBouncer & upgrade Postgres SKU** | Move off burstable `Standard_B1ms` (20% baseline CPU, ~50 connections) to `B2s` / `D2ds_v4` + built-in PgBouncer when scaling toward 50k+ MAU. | `infra/postgres.bicep` |

---

## P3 · Multi-User & Public App Store

| Status | Area | Item | Details | Primary Files |
|---|---|---|---|---|
| [ ] | Auth | **Sign in with Apple (iOS) + OIDC login on `/oauth/authorize`** | Replace single-user `DEFAULT_USER_ID` and `bootstrap-mcp-token` approval with real per-user accounts and login sessions. | `backend/src/auth/mod.rs`, `backend/src/oauth/mod.rs`, `ios/GymTracker/GymTracker/Views/SettingsSheet.swift` |
| [ ] | Testing | **Multi-user data isolation tests** | Verify User A can never read, sync, mutate, or query User B's plans, sessions, or tokens across `/api/v1/*` and `/mcp`. | `backend/tests/api_and_mcp.rs` |
| [ ] | Ops | **Alerts, backups, custom domain & staging env** | Log Analytics alerts on `5xx`/DB errors, longer/geo-redundant Postgres backups (currently 7 days local), custom HTTPS domain (`api.<domain>`), and a staging environment. | `infra/main.bicep`, `infra/postgres.bicep` |
| [ ] | App Store | **App Store compliance & release bundle ID** | Privacy policy, in-app account & data deletion flow (required by Apple for Sign in with Apple), production bundle ID (e.g. `app.plainsets.ios`), custom domain (`api.plainsets.app`), and App Store Connect metadata (`PlainSets: Gym Log + MCP`). | `ios/`, `docs/` |
