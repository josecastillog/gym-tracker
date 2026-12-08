# PlainSets — App Store Connect Submission Pack

## Screenshots (6.9" iPhone — `1320 × 2868` RGB PNG, no alpha)

Upload in order under **6.9" Display**:
1. `screenshots/01_active_workout.png` — *Log sets in one tap.*
2. `screenshots/02_ai_connector.png` — *Coach with your own AI.*
3. `screenshots/03_double_progression.png` — *Know when to add weight.*
4. `screenshots/04_strength_progress.png` — *Watch your strength climb.*
5. `screenshots/05_split_home.png` — *Your split, ready to lift.*

## Listing Fields

- **App Name (27/30):** `PlainSets: AI-Ready Gym Log`
- **Subtitle (26/30):** `Workout Tracker & MCP Sync`
- **Primary Category:** `Health & Fitness`
- **Age Rating:** `4+`
- **Price:** `Free`
- **Copyright:** `2026 José Castillo`
- **Support URL:** `https://plainsets.com/support`
- **Marketing URL:** `https://plainsets.com`
- **Privacy Policy URL:** `https://plainsets.com/privacy`

### Promotional Text (135/170)
```text
Log sets in one tap, get automatic double-progression weight cues, and connect Claude, ChatGPT, or Gemini directly to your workout log.
```

### Keywords (100/100 — zero duplicates, singular stemmed by Apple, no third-party trademarks)
```text
strength,lifting,weight,assistant,coach,hypertrophy,progression,overload,split,routine,set,rep,timer
```

*(Note: `ai` is already indexed from the App Name at #1 weight and `mcp` from the Subtitle at #2 weight; keep third-party trademarks like `claude`/`chatgpt`/`gemini` out of the hidden Keywords field to avoid Guideline 2.3.7 rejection.)*

### Optional US Discoverability Boost (`Spanish (Mexico)` Secondary Locale)
- **es-MX Subtitle (25/30):** `Diario de Gym, Pesas y AI`
- **es-MX Keywords (95/100):** `gimnasio,entrenamiento,fuerza,series,repeticiones,rest,barbell,1rm,bodybuilding,fitness,plan,pr`

### Description
```text
PlainSets is a fast, distraction-free gym log built for progressive overload—with your own AI assistant plugged straight into your training history.

• One-tap logging: Last working weights pre-loaded, automatic floating rest timer, and instant machine swaps when equipment is busy.
• Coach with your own AI: Securely connect Claude, ChatGPT, Gemini, Grok, or Muse to analyze plateaus, review trends, or import a new split in seconds.
• Smart double progression: Automatic cues tell you the exact lift to bump weight—plus estimated 1RM curves for every exercise.
• Instant split setup: Paste any routine in plain text and start lifting immediately.
• Offline-first & private: Works without reception in basement gyms, syncs automatically, and includes zero ads or tracking.
```

### App Review Notes
```text
Thank you for reviewing PlainSets!

Sign-In & Core Flow:
- PlainSets works offline right out of the box with a sample workout split, or you can sign in via Settings (gear icon, top-left) using Sign in with Apple or Google for cloud sync.
- To test core logging: tap "Start" on a split day, tap any set row to complete a set (which starts the automatic rest timer), and tap "Finish" to save the session to History.
- Tap any exercise inside a split day to view its estimated 1RM progression chart and session history.

Optional AI Assistant Connector:
- Under Settings -> Connect an Assistant, users who choose to connect an external AI assistant (such as Claude, ChatGPT, or Gemini) receive step-by-step instructions and authorize access explicitly via OAuth 2.1 at https://plainsets.com/oauth/authorize. No external AI account is required to use PlainSets.

Account Deletion:
- Signed-in users can permanently delete their account and all associated workout data at any time via Settings -> Delete Account.
```

## App Privacy ("Nutrition Label") Answers

In **App Store Connect → App Privacy**, select **Yes, we collect data from this app**:

| Data Type | Collected? | Linked to User? | Used for Tracking? | Purpose |
| :--- | :---: | :---: | :---: | :--- |
| **Contact Info → Email Address** | Yes *(optional, if signed in)* | Yes | **No** | App Functionality (account auth & sync) |
| **Contact Info → Name** | Yes *(optional, if signed in)* | Yes | **No** | App Functionality (account profile display) |
| **Identifiers → User ID** | Yes *(optional, if signed in)* | Yes | **No** | App Functionality (account & cloud sync isolation) |
| **Health & Fitness → Fitness** | Yes | Yes | **No** | App Functionality (plans, logged sets, analytics) |

Confirm **No** for all advertising, analytics SDKs, and cross-app tracking prompts.

## Launch-Day Checklist (Once Paid Apple Developer Account Activates)

1. Rename Bundle ID from `com.personal.BonsaiGymTracker` → `com.plainsets.app` (and update `CFBundleURLName` in `Info.plist`).
2. Enable **Sign in with Apple** capability in Xcode + optional Apple Services ID for `plainsets.com` web sign-in.
3. Update Azure env vars with `APPLE_CLIENT_IDS=com.plainsets.app` (and Apple Web OIDC vars if enabled).
4. Switch Google Cloud OAuth Consent Screen from **Testing → Production** and upload `AppIcon.png` (`1024×1024`, 760 KB).
5. Archive → Upload to App Store Connect → 2-minute TestFlight check → Submit for Review.
