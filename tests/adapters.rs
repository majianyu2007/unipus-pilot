use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Duration;

use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use unipus_pilot::{Config, Engine, local_api};

const TEST_TOKEN: &str = "fixture-test-token-only-not-used-in-production";

#[tokio::test]
async fn http_requires_token_and_exposes_all_engine_tools() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = format!("http://{}", listener.local_addr().unwrap());
    let endpoint = format!("{root}/api");
    let tools_url = format!("{root}/api/tools");
    let files = tempfile::tempdir().unwrap();
    let cache = files.path().join("cookies.json");
    let invalid_export = files.path().join("invalid-export.json");
    std::fs::write(&cache, "[]\n").unwrap();
    std::fs::write(&invalid_export, "[]").unwrap();
    let server = tokio::spawn(local_api::serve(
        listener,
        std::sync::Arc::new(Engine::new(Config {
            cookie_file: Some(cache.to_str().unwrap().into()),
            ..Config::default()
        })),
        TEST_TOKEN,
    ));
    let client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();

    let response = client.get(&tools_url).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(response.headers()["www-authenticate"], "Bearer");
    let response = client
        .post(&endpoint)
        .bearer_auth("wrong-token")
        .body("not JSON")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let response = client
        .get(tools_url)
        .bearer_auth(TEST_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let tools: Value = response.error_for_status().unwrap().json().await.unwrap();
    let expected_tools = Engine::tools();
    assert_eq!(tools["result"]["tools"], expected_tools);

    let names: Vec<_> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["name"].as_str().unwrap())
        .collect();
    for name in [
        "plan_course",
        "ai_complete",
        "login",
        "import_cookies",
        "config_get",
        "config_set",
        "session_status",
        "run_status",
        "run_stop",
        "prepare_submission",
        "submit_task",
        "run_course",
        "fetch_answer",
    ] {
        assert!(names.contains(&name), "missing {name}");
    }

    // Previously restricted tools are now callable over HTTP and validate parameters directly.
    for name in [
        "prepare_submission",
        "submit_task",
        "run_course",
        "fetch_answer",
    ] {
        let response = client
            .post(&endpoint)
            .bearer_auth(TEST_TOKEN)
            .json(&json!({"tool": name}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{name}");
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["error"]["code"], "bad_params", "{name}");
    }

    let response = client
        .post(&endpoint)
        .header("Authorization", format!("bearer {TEST_TOKEN}"))
        .json(&json!({"tool": "ping", "params": {"large_ok": "x".repeat(128 * 1024)}}))
        .send()
        .await
        .unwrap();
    let body: Value = response.error_for_status().unwrap().json().await.unwrap();
    assert_eq!(body["result"]["pong"], true);

    let response = client
        .post(&endpoint)
        .bearer_auth(TEST_TOKEN)
        .json(&json!({"tool":"ai_complete"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["error"]["code"], "bad_params");

    let call = |tool, params| {
        client
            .post(&endpoint)
            .bearer_auth(TEST_TOKEN)
            .json(&json!({ "tool": tool, "params": params }))
    };
    let response = call("login", json!({})).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let response = call(
        "login",
        json!({"username":"fixture", "password":"fixture", "save_cookie":"no"}),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let response = call("import_cookies", json!({"path": invalid_export}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = response.json().await.unwrap();
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("没有可导入")
    );
    assert_eq!(std::fs::read_to_string(&cache).unwrap(), "[]\n");

    let updated = call(
        "config_set",
        json!({"patch": {
            "scope": {"include_optional": true},
            "account": {"password": "fixture-ss0-password"},
            "ai": {"api_key": "fixture-provider-key"}
        }}),
    )
    .send()
    .await
    .unwrap()
    .error_for_status()
    .unwrap();
    let updated: Value = updated.json().await.unwrap();
    let readback: Value = call("config_get", json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(updated, readback);
    assert_eq!(readback["result"]["scope"]["include_optional"], true);
    assert_eq!(readback["result"]["account"]["password"], "***");
    assert_eq!(readback["result"]["ai"]["api_key"], "***");

    for tool in ["run_stop", "run_status"] {
        let result: Value = call(tool, json!({}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(result["result"]["state"], "idle");
    }

    let response = client
        .post(&endpoint)
        .bearer_auth(TEST_TOKEN)
        .json(&json!({"tool":"ping", "params":{"oversize": "x".repeat(local_api::MAX_HTTP_BODY_BYTES + 1024)}}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    server.abort();
}

#[test]
fn mcp_and_jsonl_call_the_same_engine() {
    let stream = |adapter: &str, frames: &[Value]| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_unipus-pilot"))
            .arg(adapter)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        for frame in frames {
            writeln!(input, "{frame}").unwrap();
        }
        drop(input);
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>()
    };
    let mcp = stream(
        "mcp",
        &[
            json!({"jsonrpc":"2.0", "id":1, "method":"initialize", "params":{"protocolVersion":"2024-11-05", "clientInfo":{"name":"adapter-test","version":"1"},"capabilities":{}}}),
            json!({"jsonrpc":"2.0", "method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0", "id":2, "method":"tools/list"}),
            json!({"jsonrpc":"2.0", "id":3, "method":"tools/call", "params":{"name":"list_task_types", "arguments":{}}}),
        ],
    );
    assert_eq!(mcp.len(), 3);
    assert_eq!(mcp[0]["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(mcp[1]["result"]["tools"], Engine::tools());
    assert_eq!(mcp[2]["id"], 3);
    assert_eq!(mcp[2]["result"]["isError"], false);
    let mcp_result: Value =
        serde_json::from_str(mcp[2]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let jsonl = stream("api", &[json!({"tool":"list_task_types"})]);
    assert_eq!(jsonl, [json!({"ok":true, "result":mcp_result})]);
}

#[tokio::test]
async fn sessions_isolate_cookies_headers_and_state() {
    use axum::extract::Json as AxumJson;
    use axum::http::HeaderMap;
    use axum::routing::{get, post};
    use std::sync::Arc;
    use unipus_pilot::http::Hosts;

    let mock = axum::Router::new()
        .route(
            "/sso/0.1/sso/login",
            post(|AxumJson(body): AxumJson<Value>| async move {
                let user = body["username"].as_str().unwrap_or("anon").to_string();
                let open_id = format!("open-{user}");
                (
                    [(axum::http::header::SET_COOKIE, format!("who={user}; Path=/"))],
                    axum::Json(json!({"code": "0", "rs": {"openid": open_id, "jwt": "header.payload.sig"}})),
                )
            }),
        )
        .route(
            "/api/account/user/info",
            get(|headers: HeaderMap| async move {
                let who = headers
                    .get("cookie")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.split(';').find_map(|p| p.trim().strip_prefix("who=")))
                    .unwrap_or("anon")
                    .to_string();
                axum::Json(json!({"value": {"userInfo": {
                    "appUserId": format!("app-{who}"),
                    "ssoId": format!("sso-{who}"),
                    "name": who,
                    "schName": "Mock School"
                }}}))
            }),
        )
        .route(
            "/api/cmgt/course/getCourseListByStudent",
            get(|| async {
                axum::Json(json!({"value": {"courseList": [
                    {"id": 1, "name": "Mixed course", "courseResourceList": [
                        {"id": 11, "instanceId": "course-v2:fixture", "resourceId": "course-v2:fixture", "name": "V2"},
                        {"id": 12, "instanceId": "course-v3:fixture", "resourceId": "course-v3:fixture", "name": "V3"}
                    ]},
                    {"id": 2, "name": "V3 only", "courseResourceList": [
                        {"id": 21, "instanceId": "course-v3:other", "resourceId": "course-v3:other", "name": "V3"}
                    ]}
                ]}}))
            }),
        )
        .route(
            "/course/api/course/{id}/default",
            get(|| async { axum::Json(json!({"course": "{\"units\":[]}"})) }),
        );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(axum::serve(listener, mock).into_future());

    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cookies.json");
    let hosts = Hosts {
        sso: base.clone(),
        main: base.clone(),
        content: base.clone(),
        bbs: base.clone(),
        qiniu: base.clone(),
    };
    let engine = Arc::new(Engine::new(Config {
        hosts,
        cookie_file: Some(cache.to_str().unwrap().into()),
        ..Config::default()
    }));

    let login = |sid: &'static str, user: &'static str| {
        let engine = engine.clone();
        async move {
            engine
                .dispatch(
                    "login",
                    json!({"session_id": sid, "username": user, "password": "pw"}),
                )
                .await
                .unwrap()
        }
    };
    let (a, b) = tokio::join!(login("s1", "alice"), login("s2", "bob"));
    assert_eq!(a["open_id"], "open-alice");
    assert_eq!(b["open_id"], "open-bob");

    let status = |sid: &'static str| {
        let engine = engine.clone();
        async move {
            engine
                .dispatch("session_status", json!({"session_id": sid}))
                .await
                .unwrap()
        }
    };
    let (sa, sb) = tokio::join!(status("s1"), status("s2"));
    assert_eq!(sa["name"], "alice");
    assert_eq!(sb["name"], "bob");
    assert_eq!(sa["open_id"], "open-alice");
    assert_eq!(sb["open_id"], "open-bob");
    assert_ne!(sa["user_agent"], sb["user_agent"]);

    // Each session has its own cookie cache and HTTP jar.
    assert!(dir.path().join("cookies-s1.json").exists());
    assert!(dir.path().join("cookies-s2.json").exists());
    let c1 = engine.app("s1").await.unwrap();
    let c2 = engine.app("s2").await.unwrap();
    assert_eq!(c1.open_id().await, "open-alice");
    assert_eq!(c2.open_id().await, "open-bob");
    assert!(Arc::ptr_eq(&c1.http, &c2.http) == false);

    // A listing call through one session still hits the mock with that session's cookie.
    let result = engine
        .dispatch("list_courses", json!({"session_id": "s2"}))
        .await
        .unwrap();
    let courses = result["courses"].as_array().unwrap();
    assert_eq!(courses.len(), 1);
    assert_eq!(courses[0]["resources"].as_array().unwrap().len(), 1);
    assert_eq!(
        courses[0]["resources"][0]["instance_id"],
        "course-v2:fixture"
    );

    let prepared = unipus_pilot::fill::Prepared {
        task_id: "cached-v3".into(),
        course_id: "course-v3:fixture".into(),
        open_id: "open-bob".into(),
        submit_type: 1,
        questions: vec![],
        blanks: 0,
        needs: 0,
        body: json!({}),
    };
    assert!(
        unipus_pilot::submit::submit(&c2.http, &prepared)
            .await
            .unwrap_err()
            .to_string()
            .contains("仅支持 course-v2")
    );
    for dry_run in [false, true] {
        c2.store_prepared(prepared.clone()).await;
        let error = engine
            .dispatch(
                "submit_task",
                json!({"session_id": "s2", "task_id": "cached-v3", "dry_run": dry_run}),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, "unsupported_course");
    }

    // Run state is per session too.
    engine
        .dispatch("run_stop", json!({"session_id": "s1"}))
        .await
        .unwrap();
    let st = engine
        .dispatch("run_status", json!({"session_id": "s1"}))
        .await
        .unwrap();
    assert_eq!(st["session_id"], "s1");
    let st2 = engine
        .dispatch("run_status", json!({"session_id": "s2"}))
        .await
        .unwrap();
    assert_eq!(st2["session_id"], "s2");

    server.abort();
}
