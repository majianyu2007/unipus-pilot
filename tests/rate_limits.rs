use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde_json::json;
use std::sync::Arc;
use unipus_pilot::ai::{AiConfig, complete};
use unipus_pilot::http::{Http, HttpConfig};
use unipus_pilot::{Config, Engine};

type Reply = (&'static str, &'static str, &'static str);
const OK: Reply = (
    "200 OK",
    "",
    r#"{"choices":[{"message":{"content":"A sample response."}}]}"#,
);

fn serve(
    replies: impl IntoIterator<Item = Reply> + Send + 'static,
) -> (String, Receiver<(String, Vec<u8>)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (send, recv) = mpsc::channel();
    listener.set_nonblocking(true).unwrap();
    std::thread::spawn(move || {
        for (status, extra_headers, body) in replies {
            let start = Instant::now();
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && start.elapsed() < Duration::from_secs(3) =>
                    {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(e) => panic!("fixture did not receive request: {e}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut head).unwrap(), 0);
            }
            let len = head
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                })
                .unwrap_or_default();
            let mut request = vec![0; len];
            reader.read_exact(&mut request).unwrap();
            send.send((head, request)).unwrap();
            write!(
                stream,
                "HTTP/1.1 {status}\r\n{extra_headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ).unwrap();
        }
    });
    (url, recv)
}

#[tokio::test]
async fn custom_provider_retries_same_model_without_school_login() {
    let (url, seen) = serve([("429 Too Many Requests", "Retry-After: 0\r\n", "{}"), OK]);
    let engine = Arc::new(Engine::new(Config {
        ai: AiConfig {
            base_url: format!("{url}/v1"),
            model: "custom/private-model".into(),
            fallback_models: vec!["not-for-429".into()],
            api_key: "provider-test-key".into(),
            ..AiConfig::default()
        },
        ..Config::default()
    }));
    let value = engine
        .dispatch("ai_complete", json!({"prompt": "Example question"}))
        .await
        .unwrap();
    assert_eq!(value["text"], "A sample response.");
    for _ in 0..2 {
        let (head, body) = seen.recv().unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(head.starts_with("POST /v1/chat/completions "));
        assert!(
            head.to_ascii_lowercase()
                .contains("authorization: bearer provider-test-key\r\n")
        );
        assert_eq!(body["model"], "custom/private-model");
        assert_eq!(body["messages"][1]["content"], "Example question");
    }
    let config = engine.dispatch("config_get", json!({})).await.unwrap();
    assert_eq!(config["ai"]["api_key"], "***");
}

#[tokio::test]
async fn long_provider_delay_defers_next_client_without_requiring_credentials() {
    let (url, seen) = serve([("429 Too Many Requests", "Retry-After: 3600\r\n", "{}")]);
    let cfg = AiConfig {
        base_url: url,
        model: "local-model".into(),
        ..AiConfig::default()
    };
    for _ in 0..2 {
        let http = Http::new(&HttpConfig::default(), None, &Default::default()).unwrap();
        let err = complete(&http, &cfg, "system", "prompt").await.unwrap_err();
        assert!(err.to_string().contains("3600 秒"));
    }
    assert!(
        !seen
            .recv()
            .unwrap()
            .0
            .to_ascii_lowercase()
            .contains("authorization:")
    );
}

#[tokio::test]
async fn read_recovers_but_ambiguous_write_is_not_replayed() {
    let (url, seen) = serve([
        ("429 Too Many Requests", "Retry-After: 0\r\n", "{}"),
        ("200 OK", "", r#"{"ready":true}"#),
        ("503 Service Unavailable", "", "{}"),
    ]);
    let http = Http::new(&HttpConfig::default(), None, &Default::default()).unwrap();
    assert_eq!(http.get_json(&url).await.unwrap(), json!({"ready": true}));
    let error = http
        .post_json(&url, &json!({"submission": 1}))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("503"));
    for method in ["GET ", "GET ", "POST "] {
        assert!(seen.recv().unwrap().0.starts_with(method));
    }
}

#[tokio::test]
async fn platform_cooldown_blocks_other_write_entry_points() {
    let (url, seen) = serve([("429 Too Many Requests", "Retry-After: 600\r\n", "{}")]);
    let http = Http::new(&HttpConfig::default(), None, &Default::default()).unwrap();
    let body = json!({});
    let first = http.post_bbs(&url, &body, "test-token").await.unwrap_err();
    let second = http
        .post_raw_json(&url, &body, "test-token")
        .await
        .unwrap_err();
    for err in [first, second] {
        assert!(err.to_string().contains("600 秒"));
    }
    assert!(seen.recv().unwrap().0.starts_with("POST "));
}

#[tokio::test]
async fn course_v3_routes_reject_before_login() {
    let engine = Arc::new(Engine::new(Config::default()));
    for route in [
        "plan_course",
        "get_task",
        "course_overview",
        "fetch_answer",
        "run_course",
        "prepare_submission",
        "submit_task",
        "get_study_time",
        "add_study_time",
    ] {
        for dry_run in [false, true] {
            let error = engine
                .dispatch(
                    route,
                    json!({
                        "course_instance_id": "course-v3:example",
                        "task_id": "example",
                        "seconds": 1,
                        "dry_run": dry_run
                    }),
                )
                .await
                .unwrap_err();
            assert_eq!(error.code, "unsupported_course", "{route}: {error}");
        }
    }
}

#[tokio::test]
async fn multipart_transport_keeps_each_file_and_key_separate() {
    let (url, seen) = serve([
        ("200 OK", "", r#"{"key":"draft-a"}"#),
        ("200 OK", "", r#"{"key":"draft-b"}"#),
    ]);
    let http = Http::new(&HttpConfig::default(), None, &Default::default()).unwrap();
    for (name, key, contents) in [
        ("first.txt", "draft-a", "First draft."),
        ("second.txt", "draft-b", "Second draft."),
    ] {
        let response = http
            .post_multipart_bytes(
                &url,
                vec![("key".into(), key.into())],
                "file",
                name,
                "text/plain",
                contents.as_bytes().to_vec(),
            )
            .await
            .unwrap();
        assert_eq!(response["key"], key);
        let (head, payload) = seen.recv().unwrap();
        assert!(head.starts_with("POST "));
        assert!(head.contains("multipart/form-data; boundary="));
        let payload = String::from_utf8(payload).unwrap();
        assert!(payload.contains(&format!("name=\"key\"\r\n\r\n{key}\r\n")));
        assert!(payload.contains(&format!("name=\"file\"; filename=\"{name}\"")));
        assert!(payload.contains(&format!("\r\n\r\n{contents}\r\n")));
    }
}
