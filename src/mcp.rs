//! Minimal MCP server over stdio (newline-delimited JSON-RPC 2.0).
//!
//! Framing: one JSON object per line. `Content-Length:` headers are also
//! accepted for clients that send LSP-style framing.

use std::io::{BufRead, Write};

use serde_json::{Value, json};

use std::sync::Arc;

use crate::engine::{Engine, EngineError};

const PROTOCOL_VERSION: &str = "2024-11-05";

pub async fn run_stdio(engine: Arc<Engine>) -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let mut reader = std::io::BufReader::new(stdin.lock());
    let stdout = std::io::stdout();
    let mut out = stdout.lock();

    loop {
        let Some(req) = read_message(&mut reader)? else {
            break;
        };
        let reply = handle(&engine, req).await;
        if let Some(reply) = reply {
            let line = serde_json::to_vec(&reply).expect("serialize");
            out.write_all(&line)?;
            out.write_all(b"\n")?;
            out.flush()?;
        }
    }
    Ok(())
}

fn read_message<R: BufRead>(reader: &mut R) -> std::io::Result<Option<Value>> {
    let mut first = String::new();
    loop {
        first.clear();
        if reader.read_line(&mut first)? == 0 {
            return Ok(None);
        }
        if !first.trim().is_empty() {
            break;
        }
    }

    if first.to_ascii_lowercase().starts_with("content-length:") {
        let len: usize = first
            .split(':')
            .nth(1)
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(0);
        // consume remaining headers
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h)? == 0 {
                return Ok(None);
            }
            if h.trim().is_empty() {
                break;
            }
        }
        let mut body = vec![0u8; len];
        std::io::Read::read_exact(reader, &mut body)?;
        return Ok(Some(serde_json::from_slice(&body).unwrap_or(Value::Null)));
    }

    Ok(Some(
        serde_json::from_str(first.trim()).unwrap_or(Value::Null),
    ))
}

async fn handle(engine: &Arc<Engine>, req: Value) -> Option<Value> {
    let id = req.get("id").cloned();
    let method = req.get("method")?.as_str()?.to_string();
    let params = req.get("params").cloned().unwrap_or(json!({}));

    // Notifications arrive without id and take no response.
    if method == "notifications/initialized" || method == "initialized" {
        return None;
    }

    let result: Result<Value, (i64, String)> = match method.as_str() {
        "initialize" => Ok(json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {"tools": {"listChanged": false}},
            "serverInfo": {"name": "unipus-pilot", "version": env!("CARGO_PKG_VERSION")},
            "instructions": "用 list_courses 查看教程、course_overview 查看全景、plan_course 查看计划。会话工具可传 session_id 隔离账号。run_course 默认直接执行，dry_run 仅预演。"
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": Engine::tools()})),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            match engine.dispatch(name, args).await {
                Ok(v) => Ok(tool_content(&v, false)),
                Err(e) => Ok(tool_content(&engine_error(&e), true)),
            }
        }
        other => Err((-32601, format!("Method not found: {other}"))),
    };

    let id = id?;
    Some(match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err((code, message)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": code, "message": message}
        }),
    })
}

fn tool_content(value: &Value, is_error: bool) -> Value {
    json!({
        "content": [{"type": "text", "text": value.to_string()}],
        "isError": is_error
    })
}

fn engine_error(e: &EngineError) -> Value {
    json!({"code": e.code, "message": e.message})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_newline_frame() {
        let mut input = std::io::Cursor::new(b"{\"jsonrpc\":\"2.0\",\"id\":1}\n");
        let v = read_message(&mut input).unwrap().unwrap();
        assert_eq!(v["id"], 1);
    }

    #[test]
    fn parses_content_length_frame() {
        let body = "{\"jsonrpc\":\"2.0\",\"id\":2}";
        let raw = format!("Content-Length: {}\r\n\r\n{}", body.len(), body);
        let mut input = std::io::Cursor::new(raw.into_bytes());
        let v = read_message(&mut input).unwrap().unwrap();
        assert_eq!(v["id"], 2);
    }
}
