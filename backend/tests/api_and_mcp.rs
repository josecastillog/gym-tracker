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
    oauth::pkce_s256,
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
    assert_eq!(tools.len(), 8);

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

#[tokio::test]
async fn mcp_oauth21_discovery_dcr_pkce_and_refresh_flow() {
    let (app, _, mcp_token) = setup_test_app().await;

    // 1. Unauthenticated /mcp returns 401 with RFC 9728 WWW-Authenticate header
    let challenge_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .header(header::HOST, "gym.example.com")
                .header("x-forwarded-proto", "https")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(challenge_res.status(), StatusCode::UNAUTHORIZED);
    let www_auth = challenge_res
        .headers()
        .get(header::WWW_AUTHENTICATE)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(
        www_auth.contains(
            "resource_metadata=\"https://gym.example.com/.well-known/oauth-protected-resource\""
        ),
        "unexpected WWW-Authenticate: {www_auth}"
    );

    // 2. Protected resource & authorization server discovery metadata
    let prm_res = app
        .clone()
        .oneshot(
            Request::get("/.well-known/oauth-protected-resource")
                .header(header::HOST, "gym.example.com")
                .header("x-forwarded-proto", "https")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(prm_res.status(), StatusCode::OK);
    let prm = read_json(prm_res).await;
    assert_eq!(prm["resource"], "https://gym.example.com/mcp");
    assert_eq!(prm["authorization_servers"][0], "https://gym.example.com");

    let asm_res = app
        .clone()
        .oneshot(
            Request::get("/.well-known/oauth-authorization-server")
                .header(header::HOST, "gym.example.com")
                .header("x-forwarded-proto", "https")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(asm_res.status(), StatusCode::OK);
    let asm = read_json(asm_res).await;
    assert_eq!(asm["issuer"], "https://gym.example.com");
    assert_eq!(
        asm["authorization_endpoint"],
        "https://gym.example.com/oauth/authorize"
    );
    assert_eq!(asm["token_endpoint"], "https://gym.example.com/oauth/token");
    assert_eq!(
        asm["registration_endpoint"],
        "https://gym.example.com/oauth/register"
    );
    assert_eq!(asm["code_challenge_methods_supported"][0], "S256");

    // 3. Dynamic Client Registration (RFC 7591)
    let redirect_uri = "https://gemini.google.com/oauth/callback";
    let reg_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/oauth/register")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "client_name": "Gemini",
                        "redirect_uris": [redirect_uri],
                        "token_endpoint_auth_method": "none"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reg_res.status(), StatusCode::CREATED);
    let reg = read_json(reg_res).await;
    let client_id = reg["client_id"].as_str().unwrap().to_string();
    assert!(client_id.starts_with("gt_client_"));

    // 4. GET /oauth/authorize renders HTML consent page
    let code_verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk_extra_entropy";
    let code_challenge = pkce_s256(code_verifier);
    let auth_get = app
        .clone()
        .oneshot(
            Request::get(format!(
                "/oauth/authorize?response_type=code&client_id={client_id}&redirect_uri=https%3A%2F%2Fgemini.google.com%2Foauth%2Fcallback&code_challenge={code_challenge}&code_challenge_method=S256&state=state123&scope=mcp"
            ))
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(auth_get.status(), StatusCode::OK);
    let csp = auth_get
        .headers()
        .get(header::CONTENT_SECURITY_POLICY)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(!csp.contains("form-action"));
    let html_bytes = auth_get.into_body().collect().await.unwrap().to_bytes();
    let html = String::from_utf8_lossy(&html_bytes);
    assert!(html.contains("Authorize Gemini"));

    // 5. POST /oauth/authorize rejects wrong key and approves valid MCP key
    let bad_auth = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/oauth/authorize")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "response_type=code&client_id={client_id}&redirect_uri=https%3A%2F%2Fgemini.google.com%2Foauth%2Fcallback&code_challenge={code_challenge}&code_challenge_method=S256&state=state123&scope=mcp&action=approve&access_key=wrong"
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_auth.status(), StatusCode::UNAUTHORIZED);

    let approve_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/oauth/authorize")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "response_type=code&client_id={client_id}&redirect_uri=https%3A%2F%2Fgemini.google.com%2Foauth%2Fcallback&code_challenge={code_challenge}&code_challenge_method=S256&state=state123&scope=mcp&action=approve&access_key={mcp_token}"
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(approve_res.status(), StatusCode::FOUND);
    let location = approve_res
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(location.starts_with("https://gemini.google.com/oauth/callback?"));
    assert!(location.contains("state=state123"));
    let code = location
        .split('?')
        .nth(1)
        .unwrap()
        .split('&')
        .find_map(|pair| pair.strip_prefix("code="))
        .unwrap()
        .to_string();
    assert!(code.starts_with("gt_code_"));

    // 6. Exchange authorization code with valid PKCE code_verifier
    let token_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/oauth/token")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "grant_type=authorization_code&code={code}&redirect_uri=https%3A%2F%2Fgemini.google.com%2Foauth%2Fcallback&client_id={client_id}&code_verifier={code_verifier}"
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(token_res.status(), StatusCode::OK);
    let token_body = read_json(token_res).await;
    assert_eq!(token_body["token_type"], "Bearer");
    assert_eq!(token_body["scope"], "mcp");
    let oauth_access_token = token_body["access_token"].as_str().unwrap().to_string();
    let refresh_token = token_body["refresh_token"].as_str().unwrap().to_string();

    // Replaying the same authorization code must fail
    let replay_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/oauth/token")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "grant_type=authorization_code&code={code}&redirect_uri=https%3A%2F%2Fgemini.google.com%2Foauth%2Fcallback&client_id={client_id}&code_verifier={code_verifier}"
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(replay_res.status(), StatusCode::BAD_REQUEST);

    // 7. OAuth access token is isolated from /api/v1/* (403) and works on /mcp (200)
    let api_denied = app
        .clone()
        .oneshot(
            Request::get("/api/v1/plan")
                .header(
                    header::AUTHORIZATION,
                    format!("Bearer {oauth_access_token}"),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(api_denied.status(), StatusCode::FORBIDDEN);

    let call_plan = json!({
        "jsonrpc": "2.0",
        "id": 9,
        "method": "tools/call",
        "params": {
            "name": "list_plan",
            "arguments": {},
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientInfo": { "name": "gemini", "version": "1.0" },
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    });
    let mcp_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .header(header::HOST, "gym.example.com")
                .header(
                    header::AUTHORIZATION,
                    format!("Bearer {oauth_access_token}"),
                )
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
    assert_eq!(mcp_ok.status(), StatusCode::OK);
    let mcp_body = read_json(mcp_ok).await;
    assert!(
        mcp_body["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Full Body Split")
    );

    // 8. Refresh token rotates cleanly and invalidates the previous refresh token
    let refresh_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/oauth/token")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "grant_type=refresh_token&refresh_token={refresh_token}&client_id={client_id}"
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(refresh_res.status(), StatusCode::OK);
    let refreshed = read_json(refresh_res).await;
    let new_access_token = refreshed["access_token"].as_str().unwrap().to_string();
    assert_ne!(new_access_token, oauth_access_token);

    let reused_refresh = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/oauth/token")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "grant_type=refresh_token&refresh_token={refresh_token}&client_id={client_id}"
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reused_refresh.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn rest_and_mcp_delete_and_swap_crud_flow() {
    let (app, ios_token, mcp_token) = setup_test_app().await;

    // Import a 2-day plan
    let plan_text = "Split\n\nDAY A\nBarbell Squat (4x6-10)\n\nDAY B\nLeg Press (3x10-15)";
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
    let plan_body = read_json(res).await;
    let day_b_id = plan_body["plan"]["days"][1]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let leg_press_rx_id = plan_body["plan"]["days"][1]["exercises"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Swap Leg Press -> Hack Squat Machine on DAY B via PATCH
    let swap_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!(
                    "/api/v1/plans/days/{day_b_id}/exercises/{leg_press_rx_id}"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {ios_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "exerciseName": "Hack Squat Machine" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(swap_res.status(), StatusCode::OK);
    let swapped = read_json(swap_res).await;
    assert_eq!(
        swapped["day"]["exercises"][0]["exercise"]["name"],
        "Hack Squat Machine"
    );

    // Delete DAY B via MCP delete_plan_day tool
    let call_del_day = json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "tools/call",
        "params": {
            "name": "delete_plan_day",
            "arguments": { "day_name": "DAY B" },
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1.0" },
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    });
    let mcp_del_day = app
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
                .header("Mcp-Method", "tools/call")
                .header("Mcp-Name", "delete_plan_day")
                .body(Body::from(call_del_day.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(mcp_del_day.status(), StatusCode::OK);

    // Sync a session then delete it via REST DELETE /api/v1/sessions/{id}
    let session_id = Uuid::new_v4();
    let sync_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/sessions/sync")
                .header(header::AUTHORIZATION, format!("Bearer {ios_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "sessions": [{
                            "id": session_id,
                            "title": "DAY A",
                            "startedAt": Utc::now(),
                            "completedAt": Utc::now(),
                            "sets": [{
                                "id": Uuid::new_v4(),
                                "exerciseName": "Barbell Squat",
                                "setNumber": 1,
                                "weight": 225.0,
                                "unit": "lb",
                                "reps": 8
                            }]
                        }]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sync_res.status(), StatusCode::OK);

    let del_sess = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/sessions/{session_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {ios_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del_sess.status(), StatusCode::NO_CONTENT);

    // Second delete returns 404
    let del_again = app
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/sessions/{session_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {ios_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del_again.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn oauth_register_is_rate_limited_per_ip() {
    let (app, _, _) = setup_test_app().await;

    for i in 0..10 {
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/oauth/register")
                    .header("x-forwarded-for", "203.0.113.42")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "client_name": format!("Bot {i}"),
                            "redirect_uris": ["https://example.com/cb"]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::CREATED);
    }

    let blocked = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/oauth/register")
                .header("x-forwarded-for", "203.0.113.42")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "client_name": "Bot 11",
                        "redirect_uris": ["https://example.com/cb"]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(blocked.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(blocked.headers().get(header::RETRY_AFTER).is_some());
}

#[tokio::test]
async fn oidc_multi_user_identity_mobile_exchange_logout_and_authorize_buttons() {
    use chrono::{Duration, Utc};
    use gym_tracker_api::{
        api::build_router_with_oidc,
        config::OidcConfig,
        domain::models::{OidcIdentityInput, OidcLoginState},
        oauth::pkce_s256,
    };

    let repo = Arc::new(InMemoryRepo::seeded());
    let oidc_cfg = OidcConfig {
        default_user_id: DEFAULT_PERSONAL_USER_ID,
        owner_email: Some("owner@example.com".to_string()),
        google_client_id: Some("google-client-123.apps.googleusercontent.com".to_string()),
        google_client_secret: Some("google-secret-xyz".to_string()),
        apple_client_ids: vec!["com.personal.BonsaiGymTracker".to_string()],
        apple_web_client_id: Some("app.plainsets.web".to_string()),
        apple_native_enabled: true,
    };

    let app = build_router_with_oidc(
        repo.clone(),
        AllowedHostsConfig::Any,
        oidc_cfg,
        CancellationToken::new(),
    );

    // 1. GET /auth/providers advertises configured providers
    let providers_res = app
        .clone()
        .oneshot(Request::get("/auth/providers").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(providers_res.status(), StatusCode::OK);
    let providers = read_json(providers_res).await;
    assert_eq!(providers["googleEnabled"], true);
    assert_eq!(providers["appleNativeEnabled"], true);
    assert_eq!(providers["appleWebEnabled"], true);

    // 2. Owner email links to existing DEFAULT_PERSONAL_USER_ID
    let owner = repo
        .resolve_or_create_oidc_user(&OidcIdentityInput {
            provider: "google".to_string(),
            subject: "g-sub-owner".to_string(),
            email: Some("Owner@Example.com".to_string()),
            email_verified: true,
            display_name: Some("Jose".to_string()),
            owner_email: Some("owner@example.com".to_string()),
            owner_user_id: DEFAULT_PERSONAL_USER_ID,
        })
        .await
        .unwrap();
    assert_eq!(owner.id, DEFAULT_PERSONAL_USER_ID);
    assert_eq!(owner.display_name, "Jose");

    // 3. Another user gets a distinct user ID, and Apple login with same verified email links to it
    let user_b_google = repo
        .resolve_or_create_oidc_user(&OidcIdentityInput {
            provider: "google".to_string(),
            subject: "g-sub-alice".to_string(),
            email: Some("alice@example.com".to_string()),
            email_verified: true,
            display_name: Some("Alice".to_string()),
            owner_email: Some("owner@example.com".to_string()),
            owner_user_id: DEFAULT_PERSONAL_USER_ID,
        })
        .await
        .unwrap();
    assert_ne!(user_b_google.id, DEFAULT_PERSONAL_USER_ID);

    let user_b_apple = repo
        .resolve_or_create_oidc_user(&OidcIdentityInput {
            provider: "apple".to_string(),
            subject: "a-sub-alice".to_string(),
            email: Some("alice@example.com".to_string()),
            email_verified: true,
            display_name: None,
            owner_email: Some("owner@example.com".to_string()),
            owner_user_id: DEFAULT_PERSONAL_USER_ID,
        })
        .await
        .unwrap();
    assert_eq!(user_b_apple.id, user_b_google.id);

    // 4. One-time mobile code exchange mints api token for Alice, blocks replay, and logout revokes it
    let raw_exchange = "gt_exch_test_one_time_code";
    repo.create_oidc_login_state(&OidcLoginState {
        state_hash: hash_token(raw_exchange),
        provider: "google".to_string(),
        nonce: String::new(),
        flow: "ios_exchange".to_string(),
        payload_json: json!({
            "user_id": user_b_google.id,
            "provider": "google",
            "device_name": "Alice iPhone"
        }),
        expires_at: Utc::now() + Duration::minutes(2),
        used_at: None,
        created_at: Utc::now(),
    })
    .await
    .unwrap();

    let exch_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/auth/exchange")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "code": raw_exchange, "deviceName": "Alice iPhone" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(exch_res.status(), StatusCode::OK);
    let exch_body = read_json(exch_res).await;
    let alice_token = exch_body["token"].as_str().unwrap().to_string();
    assert!(alice_token.starts_with("gt_live_"));
    assert_eq!(exch_body["user"]["displayName"], "Alice");

    // Replaying exchange code fails with 401
    let replay_exch = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/auth/exchange")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "code": raw_exchange }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(replay_exch.status(), StatusCode::UNAUTHORIZED);

    // Token authenticates /api/v1/me as Alice
    let me_res = app
        .clone()
        .oneshot(
            Request::get("/api/v1/me")
                .header(header::AUTHORIZATION, format!("Bearer {alice_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(me_res.status(), StatusCode::OK);
    let me_body = read_json(me_res).await;
    assert_eq!(me_body["displayName"], "Alice");

    // Logout immediately revokes token
    let logout_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/auth/logout")
                .header(header::AUTHORIZATION, format!("Bearer {alice_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(logout_res.status(), StatusCode::NO_CONTENT);

    let after_logout = app
        .clone()
        .oneshot(
            Request::get("/api/v1/me")
                .header(header::AUTHORIZATION, format!("Bearer {alice_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(after_logout.status(), StatusCode::UNAUTHORIZED);

    // 5. /oauth/authorize renders Google & Apple OIDC buttons and redirects to Google on action=google
    let reg_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/oauth/register")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "client_name": "Gemini",
                        "redirect_uris": ["https://gemini.google.com/oauth/callback"]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let client_id = read_json(reg_res).await["client_id"]
        .as_str()
        .unwrap()
        .to_string();
    let challenge = pkce_s256("test_verifier_012345678901234567890123456789012345");

    let page_res = app
        .clone()
        .oneshot(
            Request::get(format!(
                "/oauth/authorize?response_type=code&client_id={client_id}&redirect_uri=https%3A%2F%2Fgemini.google.com%2Foauth%2Fcallback&code_challenge={challenge}&code_challenge_method=S256&state=s1"
            ))
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(page_res.status(), StatusCode::OK);
    let html = String::from_utf8(
        page_res
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(html.contains("Continue with Google"));
    assert!(html.contains("Continue with Apple"));

    let redirect_res = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/oauth/authorize")
                .header(header::HOST, "api.plainsets.app")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "response_type=code&client_id={client_id}&redirect_uri=https%3A%2F%2Fgemini.google.com%2Foauth%2Fcallback&code_challenge={challenge}&code_challenge_method=S256&state=s1&action=google"
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(redirect_res.status(), StatusCode::FOUND);
    let location = redirect_res
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(location.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"));
    assert!(location.contains("client_id=google-client-123.apps.googleusercontent.com"));
}
