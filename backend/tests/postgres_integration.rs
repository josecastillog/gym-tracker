use chrono::{Duration, Utc};
use uuid::Uuid;

use gym_tracker_api::{
    auth::{SCOPE_API, SCOPE_MCP, hash_token},
    config::DEFAULT_PERSONAL_USER_ID,
    domain::{
        models::{
            OAuthAuthorizationCode, OAuthClient, OAuthRefreshToken, SyncSessionInput, SyncSetInput,
            WeightUnit,
        },
        plan_parser::parse_plan_text,
    },
    repo::{GymRepository, postgres::PostgresRepo},
};

/// Real PostgreSQL integration test.
/// Runs automatically when `TEST_DATABASE_URL` is set (e.g. local docker-compose or GitHub Actions CI).
#[tokio::test]
async fn postgres_migrations_and_roundtrip_sync() {
    let Ok(db_url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!("Skipping Postgres integration test (TEST_DATABASE_URL not set)");
        return;
    };

    let repo = PostgresRepo::connect(&db_url, 4)
        .await
        .expect("connect to test postgres");
    repo.run_migrations().await.expect("run migrations");
    repo.ping().await.expect("ping db");

    // Verify seeded user and active plan
    let user = repo
        .get_user(DEFAULT_PERSONAL_USER_ID)
        .await
        .unwrap()
        .expect("seeded personal user");
    assert_eq!(user.display_name, "Personal");

    let active_plan = repo
        .get_active_plan(DEFAULT_PERSONAL_USER_ID)
        .await
        .unwrap()
        .expect("seeded plan");
    assert!(!active_plan.days.is_empty());

    // Token lifecycle (create -> verify -> revoke)
    let raw = format!("gt_live_pg_test_{}", Uuid::new_v4());
    let hash = hash_token(&raw);
    let meta = repo
        .upsert_named_token(
            DEFAULT_PERSONAL_USER_ID,
            "pg-test-token",
            &hash,
            &[SCOPE_API.to_string()],
        )
        .await
        .unwrap();
    let verified = repo
        .verify_api_token(&hash)
        .await
        .unwrap()
        .expect("valid token");
    assert_eq!(verified.id, meta.id);
    assert!(
        repo.revoke_api_token(DEFAULT_PERSONAL_USER_ID, meta.id)
            .await
            .unwrap()
    );
    assert!(repo.verify_api_token(&hash).await.unwrap().is_none());

    // Import plan + idempotent session sync with freeform exercise resolution
    let parsed = parse_plan_text(
        "CI Split\n\nDAY A\nBarbell Squat (4x6-10)\nIncline Chest Press Machine (4x8-12)",
    )
    .unwrap();
    let imported = repo
        .import_plan(DEFAULT_PERSONAL_USER_ID, &parsed)
        .await
        .unwrap();
    assert_eq!(imported.name, "CI Split");

    let session_id = Uuid::new_v4();
    let local_ex_id = Uuid::new_v4();
    let set_id = Uuid::new_v4();
    let sync_res = repo
        .sync_sessions(
            DEFAULT_PERSONAL_USER_ID,
            vec![SyncSessionInput {
                id: session_id,
                plan_day_id: Some(imported.days[0].id),
                title: "DAY A".to_string(),
                started_at: Utc::now(),
                completed_at: Some(Utc::now()),
                bodyweight: Some(175.5),
                bodyweight_unit: WeightUnit::Lb,
                notes: Some("CI sync test".to_string()),
                sets: vec![
                    SyncSetInput {
                        id: set_id,
                        exercise_id: Some(local_ex_id),
                        exercise_name: "barbell squat".to_string(),
                        plan_day_exercise_id: Some(imported.days[0].exercises[0].id),
                        set_number: 1,
                        weight: 225.0,
                        unit: WeightUnit::Lb,
                        reps: 8,
                        rir: Some(2.0),
                        is_warmup: false,
                        notes: None,
                        logged_at: Utc::now(),
                    },
                    SyncSetInput {
                        id: Uuid::new_v4(),
                        exercise_id: None,
                        exercise_name: "Custom Cable Fly".to_string(),
                        plan_day_exercise_id: None,
                        set_number: 1,
                        weight: 40.0,
                        unit: WeightUnit::Lb,
                        reps: 15,
                        rir: None,
                        is_warmup: false,
                        notes: None,
                        logged_at: Utc::now(),
                    },
                ],
            }],
        )
        .await
        .unwrap();

    assert_eq!(sync_res.synced_set_count, 2);
    assert!(sync_res.exercise_id_map.contains_key(&local_ex_id));

    let sessions = repo
        .list_sessions(DEFAULT_PERSONAL_USER_ID, 5, None)
        .await
        .unwrap();
    let synced = sessions
        .iter()
        .find(|s| s.id == session_id)
        .expect("synced session");
    assert_eq!(synced.sets.len(), 2);

    // OAuth 2.1 Postgres persistence roundtrip (client, auth code one-time consume, refresh rotate)
    let client_id = format!("gt_client_pg_{}", Uuid::new_v4().simple());
    let now = Utc::now();
    let client = OAuthClient {
        client_id: client_id.clone(),
        client_secret_hash: None,
        client_name: "Gemini CI".to_string(),
        redirect_uris: vec!["https://gemini.google.com/oauth/callback".to_string()],
        grant_types: vec![
            "authorization_code".to_string(),
            "refresh_token".to_string(),
        ],
        response_types: vec!["code".to_string()],
        token_endpoint_auth_method: "none".to_string(),
        scope: SCOPE_MCP.to_string(),
        created_at: now,
    };
    repo.create_oauth_client(&client).await.unwrap();
    let loaded_client = repo.get_oauth_client(&client_id).await.unwrap().unwrap();
    assert_eq!(loaded_client.client_name, "Gemini CI");

    let code_hash = hash_token(&format!("gt_code_{}", Uuid::new_v4()));
    repo.create_oauth_auth_code(&OAuthAuthorizationCode {
        code_hash: code_hash.clone(),
        client_id: client_id.clone(),
        user_id: DEFAULT_PERSONAL_USER_ID,
        redirect_uri: "https://gemini.google.com/oauth/callback".to_string(),
        code_challenge: "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM".to_string(),
        code_challenge_method: "S256".to_string(),
        scope: SCOPE_MCP.to_string(),
        resource: None,
        expires_at: now + Duration::minutes(5),
        used_at: None,
        created_at: now,
    })
    .await
    .unwrap();
    assert!(
        repo.consume_oauth_auth_code(&code_hash)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        repo.consume_oauth_auth_code(&code_hash)
            .await
            .unwrap()
            .is_none()
    );

    let ref_hash = hash_token(&format!("gt_ref_{}", Uuid::new_v4()));
    repo.create_oauth_refresh_token(&OAuthRefreshToken {
        token_hash: ref_hash.clone(),
        client_id,
        user_id: DEFAULT_PERSONAL_USER_ID,
        scope: SCOPE_MCP.to_string(),
        expires_at: now + Duration::days(30),
        revoked_at: None,
        created_at: now,
    })
    .await
    .unwrap();
    assert!(
        repo.consume_oauth_refresh_token(&ref_hash)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        repo.consume_oauth_refresh_token(&ref_hash)
            .await
            .unwrap()
            .is_none()
    );

    // Multi-user OIDC creation + custom exercise + account deletion cascade on real Postgres
    let temp_user = repo
        .resolve_or_create_oidc_user(&gym_tracker_api::domain::models::OidcIdentityInput {
            provider: "apple".to_string(),
            subject: format!("pg-apple-{}", Uuid::new_v4()),
            email: Some(format!("del-{}@example.com", Uuid::new_v4().simple())),
            email_verified: true,
            display_name: Some("Temp User".to_string()),
            owner_email: None,
            owner_user_id: DEFAULT_PERSONAL_USER_ID,
        })
        .await
        .unwrap();
    let temp_plan = parse_plan_text("Temp Split\n\nDAY A\nMy Custom PG Lift (3x10-12)").unwrap();
    repo.import_plan(temp_user.id, &temp_plan).await.unwrap();
    let temp_tok_hash = hash_token(&format!("gt_live_temp_{}", Uuid::new_v4()));
    repo.upsert_named_token(
        temp_user.id,
        "temp-ios",
        &temp_tok_hash,
        &[SCOPE_API.to_string()],
    )
    .await
    .unwrap();
    assert!(
        repo.verify_api_token(&temp_tok_hash)
            .await
            .unwrap()
            .is_some()
    );
    assert!(repo.delete_user(temp_user.id).await.unwrap());
    assert!(repo.get_user(temp_user.id).await.unwrap().is_none());
    assert!(
        repo.verify_api_token(&temp_tok_hash)
            .await
            .unwrap()
            .is_none()
    );
}
