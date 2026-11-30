//! Two native contexts / exchange-proof binding.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::json;
use std::sync::Arc;

#[tokio::test]
async fn two_native_context_exchange_proof_binding() {
    ensure_migrated().await;
    let pool = app_pool().await;
    let mock = Arc::new(MockWorkos::new());
    let app = build_app(pool.clone(), mock.clone(), KEY_K1_JSON);

    let user1 = unique_workos_id("native_u1");
    let user2 = unique_workos_id("native_u2");
    let email1 = register_login(&mock, &user1, "Native One");
    let email2 = register_login(&mock, &user2, "Native Two");

    let sent1 = send_code_native(&app, &email1).await;
    let sent2 = send_code_native(&app, &email2).await;
    let state1 = sent1["state"].as_str().unwrap().to_string();
    let secret1 = sent1["exchangeSecret"].as_str().unwrap().to_string();
    let state2 = sent2["state"].as_str().unwrap().to_string();
    let secret2 = sent2["exchangeSecret"].as_str().unwrap().to_string();
    assert_ne!(state1, state2);
    assert_ne!(secret1, secret2);

    // Wrong exchangeSecret for flow 1 → 403.
    let mismatch = verify_code_native(&app, &state1, &email1, LOGIN_CODE, &secret2).await;
    assert_eq!(
        mismatch.status,
        StatusCode::FORBIDDEN,
        "{}",
        mismatch.text()
    );

    // Correct binding → 200 + bearer T1.
    let ok = verify_code_native(&app, &state1, &email1, LOGIN_CODE, &secret1).await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.text());
    let body1 = ok.json();
    assert_eq!(body1["session"]["kind"], "bearer");
    let t1 = body1["session"]["token"].as_str().unwrap().to_string();
    let user1_id = body1["user"]["id"].as_str().unwrap().to_string();
    assert_session_hash_only(&pool, &t1).await;

    // Bearer token is irrelevant to the exchange proof: T1 cannot consume
    // flow 2 by presenting itself with flow 1's secret.
    let steal = call(
        &app,
        Method::POST,
        "/v1/auth/verify-code",
        None,
        &bearer_headers(&t1),
        Some(json!({
            "client": "native",
            "state": state2,
            "email": email2,
            "code": LOGIN_CODE,
            "exchangeSecret": secret1
        })),
    )
    .await;
    assert_eq!(steal.status, StatusCode::FORBIDDEN, "{}", steal.text());

    let ok2 = verify_code_native(&app, &state2, &email2, LOGIN_CODE, &secret2).await;
    assert_eq!(ok2.status, StatusCode::OK, "{}", ok2.text());
    let body2 = ok2.json();
    let t2 = body2["session"]["token"].as_str().unwrap().to_string();
    let user2_id = body2["user"]["id"].as_str().unwrap().to_string();
    assert_ne!(user1_id, user2_id);
    assert_ne!(t1, t2);

    // Tenant isolation: each bearer sees only its own profile.
    let me1 = call(
        &app,
        Method::GET,
        "/v1/me",
        None,
        &bearer_headers(&t1),
        None,
    )
    .await;
    let me2 = call(
        &app,
        Method::GET,
        "/v1/me",
        None,
        &bearer_headers(&t2),
        None,
    )
    .await;
    assert_eq!(me1.status, StatusCode::OK);
    assert_eq!(me2.status, StatusCode::OK);
    assert_eq!(me1.json()["user"]["id"], user1_id);
    assert_eq!(me2.json()["user"]["id"], user2_id);
    assert_ne!(me1.json()["user"]["email"], me2.json()["user"]["email"]);
}
