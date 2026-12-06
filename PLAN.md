# Personal Gym Tracker — Final Architecture & Implementation Plan

## 1. Philosophy & Architectural Decisions
- **Minimalist by design:** Avoid bloated gym-app clutter (no social feeds, heavy multi-step split builders, or 800-exercise dropdown catalogs). The iOS app does three things fast: **view today's split → log sets → review history**.
- **Relational hierarchy:** `users → workout_plans → plan_days (DAY A, DAY B…) → plan_day_exercises → exercises` paired with `workout_sessions → set_entries`.
- **Freeform exercise names:** Users type whatever name they call a movement (`Incline Chest Press Machine`). Lookups match case-insensitively against existing exercises for that user/global scope (with lightweight autocomplete from past exercises) and auto-create new rows on the fly—no external exercise API needed.
- **MCP-first plan management + lightweight Plan Import:** Creating or adjusting plans primarily happens conversationally via Gemini (`@GymTracker`), backed by a simple text-based **Import Plan** format (`Plan Name` / `DAY A` / `Exercise (4x8-12)`) usable in both iOS and MCP.
- **DB-agnostic & portable:** All database access sits behind the Rust backend (`GymRepository` trait + `PostgresRepo`). Moving between **Neon Free Tier**, **Supabase Free Tier**, and **Azure Database for PostgreSQL** requires only `pg_dump` / `pg_restore` and updating `DATABASE_URL`—zero iOS or Rust code changes.
- **Multi-user ready from day 1:** Every plan and session is scoped by `user_id` (`exercises.owner_user_id` is `NULL` for shared built-in exercises, non-null for user-created exercises). Phase 1 maps your personal Bearer token to a single `DEFAULT_USER_ID`; Phase 2 swaps the auth middleware to Sign in with Apple / JWT without touching the schema or core logic.

```mermaid
flowchart LR
    iOS["iOS App (SwiftUI + SwiftData)"] -- "HTTPS JSON (/api/v1/*)\nBearer Auth" --> Rust["Rust API + MCP Server\n(axum + rmcp + sqlx)\nAzure Container Apps"]
    Gemini["Gemini iOS (@GymTracker)"] -- "Streamable HTTP (POST /mcp)\nBearer Auth" --> Rust
    Rust -- "GymRepository trait\nPostgres TLS (sqlx)" --> DB["PostgreSQL\n(Neon / Supabase Free Tier\n-> Azure Postgres later)"]
```

---

## 2. Database Design (`schema.sql`)
See [schema.sql](./schema.sql).

### Key Design Choices
- **Units (`lb` / `kg`):** `set_entries` stores `(weight, unit)` and `exercises` stores `default_unit`, so both `lb` and `kg` inputs work cleanly without lossy conversion.
- **Skipped exercises:** Any `plan_day_exercises` item with zero `set_entries` in a `workout_session` linked to that `plan_day_id` is inferred as skipped/unlogged—keeping analytics clean without an extra join table.
- **Freeform exercises:** Partial unique indexes (`uq_exercises_global_name`, `uq_exercises_user_name`) enforce case-insensitive uniqueness per scope so freeform names resolve cleanly to canonical `exercise_id`s.
- **Seed data:** Pre-seeds a `Personal` user (`00000000-0000-0000-0000-000000000001`), the 8 exercises from `DAY A`, and `Full Body Split → DAY A` (`4x6-10`, `4x8-12`, `3x10-15`, `4x12-20`, `2x15-20`).

---

## 3. Basic Plan Import Format
Used by both the MCP `import_plan` tool and the lightweight iOS **Import Plan** sheet:

```text
Full Body Split

DAY A
Barbell Squat (4x6-10)
Incline Chest Press Machine (4x8-12)
Lat Pulldown (4x8-12)
Seated Leg Curl (3x10-15)

DAY B
Romanian Deadlift (3x6-10)
Seated Cable Row (4x8-12)
```

---

## 4. Rust Backend (`backend/` — `axum` + `rmcp` + `sqlx`)

### Module Structure (Clean Ports & Adapters for Learning Rust)
```text
backend/
├── Cargo.toml
├── Dockerfile
└── src/
    ├── main.rs            # Config, PgPool/Repo wiring, Axum router (/healthz, /api/v1/*, /mcp)
    ├── auth.rs            # AuthContext { user_id } middleware (Phase 1: Bearer -> DEFAULT_USER_ID)
    ├── domain/
    │   ├── models.rs      # Domain structs (Plan, PlanDay, Session, SetEntry)
    │   ├── plan_parser.rs # Minimal plan-text parser + unit tests
    │   └── analytics.rs   # Epley e1RM, volume, double-progression evaluator + unit tests
    ├── repo/
    │   ├── mod.rs         # `GymRepository` trait
    │   ├── postgres.rs    # `PostgresRepo` using `sqlx::PgPool` (statement_cache_capacity(0))
    │   └── memory.rs      # `InMemoryRepo` for fast unit/integration tests without a DB
    ├── api/
    │   └── routes.rs      # JSON REST endpoints for iOS sync
    └── mcp/
        └── server.rs      # `rmcp` `#[tool_router]` + `#[tool_handler]` (stateless Streamable HTTP)
```

### REST API Contract (iOS ↔ Rust)
| Method & Path | Purpose |
| :--- | :--- |
| `GET /healthz` | Unauthenticated container health probe |
| `GET /api/v1/plan` | Fetch active plan, days (`DAY A`), and prescribed exercises |
| `POST /api/v1/plans/import` | Parse & save a split plan using the basic plan format |
| `GET /api/v1/sessions?limit=20` | Fetch recent sessions + sets for history & "last session" hints |
| `POST /api/v1/sessions/sync` | Idempotent batch upsert of offline-created sessions & sets (`UUID` primary keys) |

### MCP Tools (`POST /mcp` for `@GymTracker`)
- **Plan authoring & read:**
  - `list_plan` — Active plan, split days, and target prescriptions.
  - `import_plan` — Parses the basic plan format (`Plan Name` / `DAY A` / `Exercise (4x8-12)`) and sets it active.
  - `upsert_plan_day` — Creates or updates a split day's prescribed exercises (auto-creating freeform exercise names as needed).
- **Training analytics:**
  - `get_recent_sessions` — Recent workouts with sets, weights, reps, and RIR.
  - `get_exercise_progress` — Session history, Epley e1RM trend, total volume, and progression status.
  - `get_progression_recommendations` — Evaluates every exercise in a day (`DAY A`) as `INCREASE_WEIGHT`, `ADD_REPS`, `HOLD_OR_DELOAD`, or `UNLOGGED`.

### Cloud / Stateless Details
- **Stateless `rmcp`:** Uses `NeverSessionManager` + `with_legacy_session_mode(false)` so Azure Container Apps scale-to-zero never breaks an active MCP session.
- **Host allowlisting:** Configurable via `ALLOWED_HOSTS` (disabled behind Azure Container Apps ingress `*`, restricted to `localhost` in local dev).
- **PgBouncer / Serverless Postgres safe:** Sets `statement_cache_capacity(0)` on `PgConnectOptions` so Neon, Supabase pooler, and Azure Postgres all work identically.

---

## 5. iOS App (`ios/GymTracker/` — SwiftUI + SwiftData)
- **Zero third-party SDKs:** Talks directly to the Rust `/api/v1/*` endpoints using native `URLSession` + `Codable` (no `supabase-swift` lock-in).
- **Offline-first SwiftData cache:** Every workout and set writes locally first (`needsSync = true`), so dead-zone gyms work seamlessly, and syncs idempotently by UUID when online.
- **Minimal UI (Dark-first Charcoal + Signal Orange, SF Pro Rounded):**
  - **Plan:** **Up Next** hero card for active split days (`DAY A`, `DAY B`) with one-tap Start, a simple **Import Plan** sheet, freeform exercise entry, and a quiet **Settings (`⚙`)** sheet for **Connect AI (MCP)** (1-tap copy for MCP endpoint URL & Bearer token, 3-step Gemini setup guide, and future sync/account status—keeping the bottom bar strictly to 3 tabs).
  - **Workout:** Flat typographic 3-column set logger (`SET | LB | REPS` with `−` / `+` rep controls, no RIR or checkmark clutter), previous session hint (`Last: 99 lb · 12 12 12 6`), and Set 1 weight carry-down.
  - **History:** Unified summary strip, monthly workout log with set chips, and per-exercise e1RM trend charts.

---

## 6. Hosting, Cost & GitHub Strategy
- **Compute:** **Azure Container Apps** (Consumption plan, `minReplicas: 0`) → **~$0/mo** within the permanent free grant, managed HTTPS `*.azurecontainerapps.io` (`ghcr.io` = $0).
- **Database (Phase 1):** **Neon Free Tier** (Azure Native Integration, $0/mo, sub-second wake-up, no 7-day freeze) or **Supabase Free Tier** ($0/mo).
- **Database (Phase 2 / scale-up):** Switch `DATABASE_URL` to **Azure Database for PostgreSQL Flexible Server (`B1ms`)** (~$16–18/mo out of $100/mo Azure credits) with zero code changes.
- **GitHub:** Hosted at `https://github.com/josecastillog/gym-tracker.git` on `main`.

---

## 7. Phased Implementation Roadmap
1. **Phase 1 — iOS UI Prototype (Done):** Minimal SwiftUI dummy UI for Plan, Workout, and History verified in Simulator and on physical iPhone.
2. **Phase 2 — Database Provisioning:** Provision Neon Free Tier (or Supabase) and apply `schema.sql`.
3. **Phase 3 — Rust Backend Core:** Scaffold `backend/`, implement `GymRepository`, `PostgresRepo`, `InMemoryRepo`, plan parser, progression analytics, and `cargo test`.
4. **Phase 4 — REST + MCP + Azure Deploy:** Wire `/api/v1/*` and `/mcp` (`rmcp`), containerize, deploy to Azure Container Apps, and connect `@GymTracker` in the Gemini iOS app.
5. **Phase 5 — Wire iOS to Rust API + SwiftData:** Replace dummy `GymStore` with offline SwiftData + `URLSession` sync against Azure Container Apps.
