# Personal Gym Tracker — Final Architecture & Implementation Plan

## 1. Goals & Architectural Decisions
- **Relational hierarchy:** `users → workout_plans → plan_days (DAY A, DAY B…) → plan_day_exercises → exercises` paired with `workout_sessions → set_entries`.
- **DB-agnostic & portable:** All database access sits behind the Rust backend (`GymRepository` trait + `PostgresRepo`). Moving between **Neon Free Tier**, **Supabase Free Tier**, and **Azure Database for PostgreSQL** requires only `pg_dump` / `pg_restore` and updating `DATABASE_URL`—zero iOS or Rust code changes.
- **Multi-user ready from day 1:** Every plan and session is scoped by `user_id` (`exercises.owner_user_id` is `NULL` for shared built-in exercises, non-null for user-created exercises). Phase 1 maps your personal Bearer token to a single `DEFAULT_USER_ID`; Phase 2 swaps the auth middleware to Sign in with Apple / JWT without touching the schema or core logic.
- **Learning Rust:** The backend combines **REST endpoints (`axum`)** for iOS sync and **Streamable HTTP MCP (`rmcp`)** for Gemini iOS (`@GymTracker`) in one lean Rust binary.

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
- **Units (`lb` / `kg`):** `set_entries` stores `(weight, unit)` and `exercises` stores `default_unit`, so both `lb:` and `kg:` inputs work cleanly without lossy conversion.
- **Skipped exercises:** Any `plan_day_exercises` item with zero `set_entries` in a `workout_session` linked to that `plan_day_id` is inferred as skipped/unlogged—keeping analytics clean without an extra join table.
- **Partial unique indexes on `exercises`:** Global built-in exercises (`owner_user_id IS NULL`) and user-custom exercises (`owner_user_id IS NOT NULL`) are case-insensitively unique per scope.
- **Seed data:** Pre-seeds a `Personal` user (`00000000-0000-0000-0000-000000000001`), the 8 exercises from the `DAY A` log, and `Full Body Split → DAY A` with exact target sets and rep ranges (`4x6-10`, `4x8-12`, `3x10-15`, `4x12-20`, `2x15-20`).

---

## 3. Rust Backend (`backend/` — `axum` + `rmcp` + `sqlx`)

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
    │   ├── parser.rs      # Shorthand `DAY A` / `lb: 20 12 12 12 12` parser + unit tests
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
| `GET /api/v1/sessions?limit=20` | Fetch recent sessions + sets for history & "last session" hints |
| `POST /api/v1/sessions/sync` | Idempotent batch upsert of offline-created sessions & sets (`UUID` primary keys) |
| `POST /api/v1/workouts/import-note` | Parse & save a shorthand `DAY A` note via the shared Rust parser |

### MCP Tools (`POST /mcp` for `@GymTracker`)
- `list_plan` — Active plan, split days, and target prescriptions.
- `get_recent_sessions` — Recent workouts with sets, weights, reps, and RIR.
- `get_exercise_progress` — Session history, Epley e1RM trend, total volume, and progression status.
- `get_progression_recommendations` — Evaluates every exercise in a day (`DAY A`) as `INCREASE_WEIGHT`, `ADD_REPS`, `HOLD_OR_DELOAD`, or `UNLOGGED`.
- `parse_and_log_workout` — Parses shorthand notes (`DAY A` / `lb: ...`, optional `@RIR`, `dry_run` preview) and persists to Postgres.

### Cloud / Stateless Details
- **Stateless `rmcp`:** Uses `NeverSessionManager` + `with_legacy_session_mode(false)` so Azure Container Apps scale-to-zero never breaks an active MCP session.
- **Host allowlisting:** Configurable via `ALLOWED_HOSTS` (disabled when behind Azure Container Apps ingress `*`, restricted to `localhost` in local dev).
- **PgBouncer / Serverless Postgres safe:** Sets `statement_cache_capacity(0)` on `PgConnectOptions` so Neon, Supabase pooler, and Azure Postgres all work identically.

---

## 4. iOS App (`ios/GymTracker/` — SwiftUI + SwiftData)
- **Zero third-party SDKs:** Talks directly to the Rust `/api/v1/*` endpoints using native `URLSession` + `Codable` (no `supabase-swift` lock-in).
- **Offline-first SwiftData cache:** Every workout and set writes locally first (`needsSync = true`), so basement/dead-zone gyms work seamlessly, and syncs idempotently by UUID when online.
- **Fast `DAY A` logging UX:**
  - Opens `DAY A` with ordered exercises, target badge (`4x8-12`), and previous session inline (`Last: 99 lb · 12 12 12 6`).
  - Pre-fills the last working weight + target reps so logging a set takes 1–2 taps (+ optional RIR).
  - Includes a **Note Import** sheet matching the shorthand note format.

---

## 5. Hosting, Cost & GitHub Strategy
- **Compute:** **Azure Container Apps** (Consumption plan, `minReplicas: 0`) → **~$0/mo** within the permanent free grant, managed HTTPS `*.azurecontainerapps.io` (`ghcr.io` = $0).
- **Database (Phase 1):** **Neon Free Tier** (Azure Native Integration, $0/mo, sub-second wake-up, no 7-day freeze) or **Supabase Free Tier** ($0/mo).
- **Database (Phase 2 / scale-up):** Switch `DATABASE_URL` to **Azure Database for PostgreSQL Flexible Server (`B1ms`)** (~$16–18/mo out of $100/mo Azure credits) with zero code changes.
- **GitHub:** Initialized on `main` (`https://github.com/josecastillog/gym-tracker.git`), with an optional future GitHub Actions workflow to build & push the Rust Docker image to `ghcr.io` and deploy to Azure Container Apps.

---

## 6. Phased Implementation Roadmap
1. **Phase 1 — Database & GitHub:** Push initial commit (`PLAN.md` + `schema.sql`), provision Neon Free Tier (or Supabase), and apply `schema.sql`.
2. **Phase 2 — Rust Backend Core:** Scaffold `backend/`, implement `GymRepository`, `PostgresRepo`, `InMemoryRepo`, shorthand parser, progression analytics, and `cargo test`.
3. **Phase 3 — REST + MCP + Azure Deploy:** Wire `/api/v1/*` and `/mcp` (`rmcp`), containerize, deploy to Azure Container Apps, and connect `@GymTracker` in the Gemini iOS app.
4. **Phase 4 — iOS App:** Build the SwiftUI + SwiftData app once Xcode finishes installing, pointing at the Azure Container Apps URL.
