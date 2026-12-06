//! Authenticated loopback HTTP adapter for the Rust engine.

use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use axum::Router;
use axum::extract::{DefaultBodyLimit, Json, Request, State, rejection::JsonRejection};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;

use crate::engine::Engine;

pub const MAX_HTTP_BODY_BYTES: usize = 16 * 1024 * 1024;

#[derive(Deserialize)]
struct Call {
    tool: String,
    #[serde(default)]
    params: Map<String, Value>,
}

pub async fn serve(listener: TcpListener, engine: Arc<Engine>, token: &str) -> Result<()> {
    let address = listener.local_addr()?;
    ensure!(address.ip().is_loopback(), "HTTP API 只允许绑定回环地址");
    ensure!(
        token.len() >= 32 && token.bytes().all(|b| b.is_ascii_graphic()),
        "UNIPUS_HTTP_TOKEN 必须包含至少 32 个可见 ASCII 字符"
    );
    let mut expected = HeaderValue::from_str(token)?;
    expected.set_sensitive(true);
    let app = Router::new()
        .route("/api", post(call))
        .route("/api/tools", get(tools))
        .layer(DefaultBodyLimit::max(MAX_HTTP_BODY_BYTES))
        .route_layer(middleware::from_fn_with_state(expected, authorize))
        .with_state(engine);
    eprintln!("HTTP API listening on http://{address}");
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .context("serve HTTP API")
}

async fn authorize(State(expected): State<HeaderValue>, request: Request, next: Next) -> Response {
    let authorized = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .is_some_and(|(scheme, token)| {
            scheme.eq_ignore_ascii_case("bearer")
                && bool::from(token.as_bytes().ct_eq(expected.as_bytes()))
        });
    let mut response = if authorized {
        next.run(request).await
    } else {
        let mut rejected = failure(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "需要有效的 Bearer token",
        );
        rejected
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        rejected
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn tools() -> Json<Value> {
    Json(json!({"ok": true, "result": {"tools": Engine::tools()}}))
}

async fn call(
    State(engine): State<Arc<Engine>>,
    call: Result<Json<Call>, JsonRejection>,
) -> Response {
    let Json(call) = match call {
        Ok(call) => call,
        Err(error) => {
            let message = format!(
                "请求体非法: {error}; 需要 JSON 对象，包含 tool 字符串和可选的 params 对象（上限 16 MiB）"
            );
            return failure(error.status(), "invalid_request", &message);
        }
    };
    match engine
        .dispatch(&call.tool, Value::Object(call.params))
        .await
    {
        Ok(result) => Json(json!({"ok": true, "result": result})).into_response(),
        Err(error) => match error.code.as_str() {
            "bad_params" => failure(StatusCode::BAD_REQUEST, &error.code, &error.message),
            "unauthorized" => failure(StatusCode::UNAUTHORIZED, &error.code, &error.message),
            "not_found" | "unknown_tool" => {
                failure(StatusCode::NOT_FOUND, &error.code, &error.message)
            }
            "rate_limited" => failure(StatusCode::TOO_MANY_REQUESTS, &error.code, &error.message),
            _ => failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                &error.code,
                &error.message,
            ),
        },
    }
}

fn failure(status: StatusCode, code: &str, message: &str) -> Response {
    (
        status,
        Json(json!({"ok": false, "error": {"code": code, "message": message}})),
    )
        .into_response()
}
