# Gym Tracker

A minimal, distraction-free personal workout tracker for iOS backed by a portable PostgreSQL schema and a planned Rust REST + MCP server (for querying training progress from the Gemini iOS app).

## Screenshots

| Plan | Active Workout | History |
| :---: | :---: | :---: |
| <img src="docs/screenshots/plan.png" width="250" alt="Plan tab" /> | <img src="docs/screenshots/workout.png" width="250" alt="Workout tab" /> | <img src="docs/screenshots/history.png" width="250" alt="History tab" /> |

## Current Status

- **iOS App (`ios/GymTracker/`):** SwiftUI + offline-first local cache + Keychain Bearer auth wired directly to the live Rust REST API (`URLSession` + `Codable`).
  - **Plan:** Hero **Up Next** card for split days, pull-to-refresh sync, freeform exercise entry, plain-text plan import (`POST /api/v1/plans/import`), and a **Settings (`⚙`)** sheet for API connection & 1-tap Gemini MCP copy.
  - **Workout:** Flat typographic 3-column set logger (`SET | LB | REPS` with `−` / `+` rep controls), live elapsed timer, mid-workout crash recovery, and automatic idempotent sync on Finish (`POST /api/v1/sessions/sync`).
  - **History:** Monthly workout log with pending-sync indicators, horizontal set chips, pull-to-refresh, and per-exercise estimated 1RM trend charts (`Charts`).
- **Backend (`backend/`):** Rust (`axum` + `rmcp` + `sqlx`) REST API (`/api/v1/*`) + stateless Streamable HTTP MCP server (`/mcp`) with scoped SHA-256 Bearer PAT auth, SQLx migrations (`backend/migrations/`), and full unit/API/MCP/Postgres tests. See [backend/README.md](./backend/README.md).
- **Database & Infrastructure:** Portable multi-user PostgreSQL migrations ([backend/migrations/](./backend/migrations/)), Azure Container Apps + PostgreSQL Flexible Server Bicep templates ([infra/subscription.bicep](./infra/subscription.bicep)), bootstrap guide ([infra/README.md](./infra/README.md)), and GitHub Actions CI/CD workflows (`.github/workflows/`). See [PLAN.md](./PLAN.md) for the overall roadmap.

## Running the Backend Locally

See [backend/README.md](./backend/README.md) (`docker compose up -d db && cargo run -- serve`).

## Running the iOS App Locally

1. Open `ios/GymTracker/GymTracker.xcodeproj` in Xcode.
2. Select your Apple Development team under **GymTracker → Signing & Capabilities** (or choose an iOS Simulator).
3. Press **`⌘R`** to build and run.
4. Tap the **gear (`⚙`)** icon on the **Plan** tab, paste your iOS API Bearer token (`api` scope — see [infra/README.md](./infra/README.md#4-authentication--managing-tokens-in-production)), and tap **Save & Connect**.
