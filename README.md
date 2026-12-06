# Gym Tracker

A minimal, distraction-free personal workout tracker for iOS backed by a portable PostgreSQL schema and a planned Rust REST + MCP server (for querying training progress from the Gemini iOS app).

## Screenshots

| Plan | Active Workout | History |
| :---: | :---: | :---: |
| <img src="docs/screenshots/plan.png" width="250" alt="Plan tab" /> | <img src="docs/screenshots/workout.png" width="250" alt="Workout tab" /> | <img src="docs/screenshots/history.png" width="250" alt="History tab" /> |

## Current Status

- **iOS App (`ios/GymTracker/`):** SwiftUI prototype running with in-memory sample data (`Plan → Workout → History`).
  - **Plan:** Hero **Up Next** card for split days, freeform exercise entry, and lightweight plain-text plan import.
  - **Workout:** Flat typographic 3-column set logger (`SET | LB | REPS` with `−` / `+` rep controls), live elapsed timer, and previous-session hints.
  - **History:** Monthly workout log, horizontal set chips, and per-exercise estimated 1RM trend charts (`Charts`).
- **Database & Architecture:** See [schema.sql](./schema.sql) and [PLAN.md](./PLAN.md) for the portable multi-user PostgreSQL schema and planned Rust (`axum` + `rmcp` + `sqlx`) backend on Azure Container Apps.

## Running the iOS App Locally

1. Open `ios/GymTracker/GymTracker.xcodeproj` in Xcode.
2. Select your Apple Development team under **GymTracker → Signing & Capabilities** (or choose an iOS Simulator).
3. Press **`⌘R`** to build and run.
