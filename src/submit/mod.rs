//! Submit prepared payloads and interpret results.

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use serde_json::Value;

use crate::api;
use crate::fill::Prepared;
use crate::http::Http;
use crate::model::Engine;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubmitResult {
    pub code: i64,
    pub message: String,
    pub score_pct: f64,
    pub score_avg: f64,
    pub version: String,
    pub engine: Engine,
}

pub fn ensure_writable_course(course_id: &str) -> Result<()> {
    if crate::model::engine_of(course_id).0 == Engine::CourseV3 {
        bail!("v0.1 仅支持 course-v2；course-v3 尚未适配");
    }
    Ok(())
}

pub async fn submit(http: &Http, prepared: &Prepared) -> Result<SubmitResult> {
    ensure_writable_course(&prepared.course_id)?;
    let engine = crate::model::engine_of(&prepared.course_id).0;
    let v = http.post_json(&api::submit(http), &prepared.body()).await?;
    eprintln!(
        "SUBMIT_RAW {}",
        serde_json::to_string(&v).unwrap_or_default()
    );
    interpret(v, engine)
}

fn interpret(v: Value, engine: Engine) -> Result<SubmitResult> {
    let code = v.get("code").and_then(Value::as_i64).unwrap_or(-1);
    let message = v
        .get("message")
        .or_else(|| v.get("msg"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if matches!(code, 600001 | 600002 | 429) {
        return Err(crate::http::rate_limited_error(message));
    }
    if code != 0 {
        bail!("提交失败 code={code} {message}");
    }
    let state = v.pointer("/data/state").cloned().unwrap_or(Value::Null);
    Ok(SubmitResult {
        code,
        message,
        score_pct: state
            .get("score_pct")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        score_avg: state
            .get("score_avg")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        version: v
            .pointer("/data/version")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        engine,
    })
}

pub fn zero_and_counted(result: &SubmitResult, counted: bool) -> bool {
    counted && result.score_avg == 0.0
}
