//! The person's own name: collected after passwordless sign-up, kept across
//! sign-ins, and never replaced by what the identity provider reports later.

mod common;

use axum::http::{Method, StatusCode};
use axum::Router;
use common::*;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

/// Native sign-in where WorkOS reports `first`/`last` (None for passwordless).
async fn sign_in(
    app: &Router,
    mock: &MockWorkos,
    workos_user_id: &str,
    email: &str,
    names: Option<(&str, &str)>,
) -> String {
    let sent = send_code_native(app, email).await;
    let mut session = provider_session(
        workos_user_id,
        email,
        email,
        &format!("r_{}", Uuid::new_v4()),
    );
    session.user.first_name = names.map(|(first, _)| first.to_string());
    session.user.last_name = names.map(|(_, last)| last.to_string());
    mock.register_magic_code(email, LOGIN_CODE, session);
    let ok = verify_code_native(
        app,
        sent["state"].as_str().unwrap(),
        email,
        LOGIN_CODE,
        sent["exchangeSecret"].as_str().unwrap(),
    )
    .await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.text());
    ok.json()["session"]["token"].as_str().unwrap().to_string()
}

async fn me(app: &Router, token: &str) -> Value {
    let res = call(
        app,
        Method::GET,
        "/v1/me",
        None,
        &bearer_headers(token),
        None,
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    res.json()["user"].clone()
}

async fn set_name(app: &Router, token: &str, body: Value) -> TestResponse {
    call(
        app,
        Method::PATCH,
        "/v1/me",
        None,
        &bearer_headers(token),
        Some(body),
    )
    .await
}

#[tokio::test]
async fn passwordless_sign_up_collects_a_name_that_survives_sign_in() {
    ensure_migrated().await;
    let pool = app_pool().await;
    let mock = Arc::new(MockWorkos::new());
    let app = build_app(pool, mock.clone(), KEY_K1_JSON);
    let user = unique_workos_id("name");
    let email = format!("{user}@example.test");

    // WorkOS knows only the email: no name yet, so the app must ask for one.
    let token = sign_in(&app, &mock, &user, &email, None).await;
    let before = me(&app, &token).await;
    assert_eq!(before["firstName"], Value::Null);
    assert_eq!(before["lastName"], Value::Null);

    let saved = set_name(
        &app,
        &token,
        json!({ "firstName": "  Ada ", "lastName": "King  Lovelace" }),
    )
    .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text());
    let saved = saved.json()["user"].clone();
    assert_eq!(saved["firstName"], "Ada");
    assert_eq!(saved["lastName"], "King Lovelace");
    assert_eq!(saved["name"], "Ada King Lovelace");
    assert_eq!(saved["greetingName"], "ada");

    // Signing in again, or WorkOS later reporting other names, keeps hers.
    sign_in(&app, &mock, &user, &email, None).await;
    let token = sign_in(&app, &mock, &user, &email, Some(("Grace", "Hopper"))).await;
    let after = me(&app, &token).await;
    assert_eq!(after["name"], "Ada King Lovelace");

    let dashboard = call(
        &app,
        Method::GET,
        "/v1/dashboard",
        None,
        &bearer_headers(&token),
        None,
    )
    .await;
    assert_eq!(dashboard.status, StatusCode::OK, "{}", dashboard.text());
    assert_eq!(dashboard.json()["user"]["greetingName"], "ada");

    // Blank, too long, or malformed names are refused and change nothing.
    for body in [
        json!({ "firstName": "Ada", "lastName": "   " }),
        json!({ "firstName": "A".repeat(101), "lastName": "Lovelace" }),
        json!({ "firstName": "Ada\u{0007}", "lastName": "Lovelace" }),
    ] {
        let res = set_name(&app, &token, body).await;
        assert_eq!(
            res.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{}",
            res.text()
        );
        assert_eq!(res.problem_code().as_deref(), Some("PROFILE_NAME_INVALID"));
    }
    let extra = set_name(
        &app,
        &token,
        json!({ "firstName": "Ada", "lastName": "Lovelace", "admin": true }),
    )
    .await;
    assert!(extra.status.is_client_error(), "{}", extra.text());
    assert_eq!(me(&app, &token).await["name"], "Ada King Lovelace");
}

#[tokio::test]
async fn provider_names_fill_an_empty_profile() {
    ensure_migrated().await;
    let pool = app_pool().await;
    let mock = Arc::new(MockWorkos::new());
    let app = build_app(pool, mock.clone(), KEY_K1_JSON);
    let user = unique_workos_id("sso");
    let email = format!("{user}@example.test");

    let token = sign_in(&app, &mock, &user, &email, Some(("Grace", "Hopper"))).await;
    let profile = me(&app, &token).await;
    assert_eq!(profile["firstName"], "Grace");
    assert_eq!(profile["lastName"], "Hopper");
    assert_eq!(profile["greetingName"], "grace");
}

#[tokio::test]
async fn web_name_change_requires_csrf() {
    ensure_migrated().await;
    let pool = app_pool().await;
    let mock = Arc::new(MockWorkos::new());
    let app = build_app(pool, mock.clone(), KEY_K1_JSON);
    let mut jar = CookieJar::new();
    login_web(&app, &mock, &mut jar, &unique_workos_id("webname")).await;
    let body = json!({ "firstName": "Ada", "lastName": "Lovelace" });

    let missing = call(
        &app,
        Method::PATCH,
        "/v1/me",
        Some(&mut jar),
        &[],
        Some(body.clone()),
    )
    .await;
    assert_eq!(missing.status, StatusCode::FORBIDDEN, "{}", missing.text());

    let csrf = fetch_csrf(&app, &mut jar).await;
    let ok = call(
        &app,
        Method::PATCH,
        "/v1/me",
        Some(&mut jar),
        &web_mutation_headers(&csrf),
        Some(body),
    )
    .await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.text());
    assert_eq!(ok.json()["user"]["name"], "Ada Lovelace");
}
