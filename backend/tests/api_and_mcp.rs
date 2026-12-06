use std::sync::Arc;

use axum::{
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use chrono::Utc;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;
use uuid::Uuid;

use gym_tracker_api::{
    api::build_router,
    auth::{SCOPE_API, SCOPE_MCP, hash_token},
    config::{AllowedHostsConfig, DEFAULT_PERSONAL_USER_ID},
    repo::{GymRepository, memory::InMemoryRepo},
};

async fn setup_test_app() -> (axum::Router, String, String) {
    let repo: Arc<dyn GymRepository> = Arc::new(InMemoryRepo::seeded());
    let ios_token = "gt_live_test_ios_token".to_string();
    let mcp_token = "gt_live_test_mcp_token".to_string();

    repo.upsert_named_token(
        DEFAULT_PERSONAL_USER_ID,
        "test-ios",
        &hash_token(&ios_token),
        &[SCOPE_API.to_string()],
    )
    .await
    .unwrap();
    repo.upsert_named_token(
        DEFAULT_PERSONAL_USER_ID,
        "test-mcp",
        &hash_token(&mcp_token),
        &[SCOPE_MCP.to_string()],
    )
    .await
    .unwrap();

    let app = build_router(repo, AllowedHostsConfig::Any, CancellationToken::new());
    (app, ios_token, mcp_token)
}

async fn read_json(resp: axum::response::Response) -> Value {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn health_and_readiness_are_public() {
    let (app, _, _) = setup_test_app().await;

    let res = app
        .clone()
        .oneshot(Request::get("/healthz").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = read_json(res).await;
    assert_eq!(body["status"], "ok");

    let res = app
        .oneshot(Request::get("/readyz").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = read_json(res).await;
    assert_eq!(body["status"], "ready");
}

#[tokio::test]
async fn bearer_auth_enforces_scopes_and_revocation() {
    let (app, ios_token, mcp_token) = setup_test_app().await;

    // Missing header -> 401
    let res = app
        .clone()
        .oneshot(Request::get("/api/v1/plan").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // MCP-only token on REST API -> 403
    let res = app
        .clone()
        .oneshot(
            Request::get("/api/v1/plan")
                .header(header::AUTHORIZATION, format!("Bearer {mcp_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // iOS token on REST API -> 200
    let res = app
        .clone()
        .oneshot(
            Request::get("/api/v1/me")
                .header(header::AUTHORIZATION, format!("Bearer {ios_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let me = read_json(res).await;
    assert_eq!(me["displayName"], "Personal");

    // Create a new token, verify it works, then revoke it
    let create_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/tokens")
                .header(header::AUTHORIZATION, format!("Bearer {ios_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "name": "ipad", "scopes": ["api"] }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(create_res.status(), StatusCode::CREATED);
    let created = read_json(create_res).await;
    let new_token = created["token"].as_str().unwrap().to_string();
    let new_id = created["metadata"]["id"].as_str().unwrap().to_string();

    let ok_res = app
        .clone()
        .oneshot(
            Request::get("/api/v1/me")
                .header(header::AUTHORIZATION, format!("Bearer {new_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_res.status(), StatusCode::OK);

    let revoke_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/tokens/{new_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {ios_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(revoke_res.status(), StatusCode::NO_CONTENT);

    let denied_res = app
        .oneshot(
            Request::get("/api/v1/me")
                .header(header::AUTHORIZATION, format!("Bearer {new_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied_res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn plan_import_and_idempotent_session_sync_flow() {
    let (app, ios_token, _) = setup_test_app().await;

    // Import a new 2-day plan
    let plan_text = "Upper Lower\n\nDAY A\nBarbell Squat (4x6-10)\nIncline Chest Press Machine (4x8-12)\n\nDAY B\nRomanian Deadlift (3x6-10)";
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/plans/import")
                .header(header::AUTHORIZATION, format!("Bearer {ios_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "text": plan_text }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::CREATED);
    let body = read_json(res).await;
    assert_eq!(body["plan"]["name"], "Upper Lower");
    assert_eq!(body["plan"]["days"].as_array().unwrap().len(), 2);

    let day_a_id = body["plan"]["days"][0]["id"].as_str().unwrap().to_string();

    // Sync an offline session with a client-generated exercise UUID matching an existing name
    let session_id = Uuid::new_v4();
    let local_client_ex_id = Uuid::new_v4();
    let sync_payload = json!({
        "sessions": [{
            "id": session_id,
            "planDayId": day_a_id,
            "title": "DAY A",
            "startedAt": Utc::now(),
            "completedAt": Utc::now(),
            "sets": [
                {
                    "id": Uuid::new_v4(),
                    "exerciseId": local_client_ex_id,
                    "exerciseName": "incline chest press machine",
                    "setNumber": 1,
                    "weight": 100.0,
                    "unit": "lb",
                    "reps": 12
                },
                {
                    "id": Uuid::new_v4(),
                    "exerciseName": "Cable Lateral Raise",
                    "setNumber": 1,
                    "weight": 20.0,
                    "unit": "lb",
                    "reps": 15
                }
            ]
        }]
    });

    let sync_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/sessions/sync")
                .header(header::AUTHORIZATION, format!("Bearer {ios_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(sync_payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sync_res.status(), StatusCode::OK);
    let sync_body = read_json(sync_res).await;
    assert_eq!(sync_body["syncedSetCount"], 2);
    // Client-generated exercise ID should be remapped to the canonical built-in exercise ID
    assert!(
        sync_body["exerciseIdMap"]
            .get(local_client_ex_id.to_string())
            .is_some()
    );

    // Fetch sessions back
    let list_res = app
        .oneshot(
            Request::get("/api/v1/sessions?limit=5")
                .header(header::AUTHORIZATION, format!("Bearer {ios_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_res.status(), StatusCode::OK);
    let sessions = read_json(list_res).await;
    assert_eq!(sessions["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(sessions["sessions"][0]["sets"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn mcp_stateless_endpoint_enforces_scope_and_executes_tools() {
    let (app, ios_token, mcp_token) = setup_test_app().await;

    let list_tools_body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/list",
        "params": {
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1.0" },
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    });

    // iOS-only token on /mcp -> 403
    let denied = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .header(header::AUTHORIZATION, format!("Bearer {ios_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream")
                .body(Body::from(list_tools_body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);

    // MCP token lists all 6 tools
    let ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .header(header::HOST, "localhost:8080")
                .header(header::AUTHORIZATION, format!("Bearer {mcp_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream")
                .header("MCP-Protocol-Version", "2026-07-28")
                .header("Mcp-Method", "tools/list")
                .body(Body::from(list_tools_body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = ok.status();
    let bytes = ok.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(
        status,
        StatusCode::OK,
        "unexpected /mcp status {status}: {}",
        String::from_utf8_lossy(&bytes)
    );
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    let tools = body["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 6);

    // Call list_plan tool statelessly
    let call_plan = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "list_plan",
            "arguments": {},
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1.0" },
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    });

    let call_res = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .header(header::HOST, "localhost:8080")
                .header(header::AUTHORIZATION, format!("Bearer {mcp_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream")
                .header("MCP-Protocol-Version", "2026-07-28")
                .header("Mcp-Method", "tools/call")
                .header("Mcp-Name", "list_plan")
                .body(Body::from(call_plan.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(call_res.status(), StatusCode::OK);
    let call_body = read_json(call_res).await;
    let text = call_body["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("Full Body Split"));
    assert!(text.contains("DAY A"));
}
